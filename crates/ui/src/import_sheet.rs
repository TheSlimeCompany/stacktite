//! The import sheet, drawn to the "Import sheet" board in Paper: it reads a
//! bank's CSV file, asks which column holds what, shows what importing it
//! into an account would change, and adds nothing until the user says so.
//!
//! The sheet rises over the window on a scrim, 860px wide with 40px of
//! window above it. Its header names the file and what was read from it.
//! It has two steps, each with the account the rows go into at the top.
//!
//! **Columns** ("Body · CSV columns" on the board) comes first, because a
//! CSV file can't be read until Stacktite knows which column is which. It
//! shows the file's formats (separator, rows to skip, date order, decimal
//! mark and how money out is written), then one row per column of the file
//! with its title, its first values and a menu of what it holds, then the
//! first rows as those choices read them, re-read on every change, with
//! the rows that can't be read marked. It opens on the columns saved for
//! the account, if it has any, and choosing another account loads that
//! one's. "Preview rows" goes on once the date, payee and an amount are
//! chosen. The rules are in [`columns`].
//!
//! **Preview** says which account the rows go into and counts them: new,
//! already here, and lines that couldn't be read, which always add up to
//! the file's rows. The list shows the lines that couldn't be read first,
//! each with a plain reason, then the new rows, newest first; the skipped
//! rows show on request. The footer's one primary adds the rows, or, with
//! nothing new, the sheet says so and offers only Close. "Columns" goes back
//! with every choice kept.
//!
//! A CSV file doesn't say which account it is from, so the sheet never
//! guesses: it starts on the account the last import went into, if there
//! was one, and the user can change it. "New account" in the same menu
//! asks for a name, kind and currency. That account is created in the same
//! write as the import, and the columns are saved for the account in that
//! write too, so cancelling at any step writes nothing.
//!
//! The board's parts that need what CSV files and this release don't have
//! are left out: recognising the bank, checking a closing balance, and the
//! category a rule would give each row. A possible duplicate is marked and
//! added with the new rows; leaving one out isn't offered yet.
//!
//! The file is read, parsed and previewed on the background executor, by
//! the rules in [`columns`] and [`model`].
//!
//! While the sheet is open it observes the app's [`LedgerWatch`] and keeps a
//! [`Freshness`]: if another process writes, it reads the accounts, their
//! saved columns and the preview again. It adds the rows through the watch,
//! so every view reloads at once, then tells its owner through
//! [`ImportSheetEvent`], and the owner closes it.

pub mod columns;
pub mod model;

use std::collections::HashMap;
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;

use gpui::{
    AnyElement, App, BoxShadow, Context, Entity, EventEmitter, FocusHandle, Focusable,
    HighlightStyle, IntoElement, KeyBinding, PathPromptOptions, Pixels, SharedString, StyledText,
    Subscription, Task, UniformListScrollHandle, Window, actions, div, point, prelude::*, px, rgba,
    uniform_list,
};
use stacktite_core::{AccountKind, CsvDelimiter, CsvMapping, Currency};
use stacktite_ledger::{AccountId, Error as LedgerError, StoredAccount};

use crate::button::Button;
use crate::icon::Icon;
use crate::input::{TextInput, TextInputEvent};
use crate::places::accounts::{error_line, form, kind_label};
use crate::places::ledger::current_year;
use crate::segmented::Segmented;
use crate::select::{Select, SelectEvent, SelectOption};
use crate::theme;
use crate::watch::{Freshness, LedgerWatch};
use crate::{FocusNext, FocusPrevious};

use columns::{Draft, Origin, Role, SampleLine};
use model::{Committed, Prepared, Row, Target, Tone};

/// The key context the sheet's own keys live in.
pub const KEY_CONTEXT: &str = "ImportSheet";

/// Space between the window's top edge and the sheet, from the board.
const ABOVE_SHEET: Pixels = px(40.);
/// Width of the line number in a row that couldn't be read, and of the
/// date in a new row: the board's date column.
const LEAD_COLUMN: Pixels = theme::CONTAINER_COLUMN_DATE;
/// Size of the close icon, from the board.
const CLOSE_ICON: Pixels = px(16.);
/// Size of the icon on the head of the lines that couldn't be read.
const HEAD_ICON: Pixels = px(12.);

/// The columns step's sizes, from the "Body · CSV columns" board.
const COLUMN_ROW: Pixels = px(40.);
/// The lane holding a column's number and title.
const COLUMN_NAME: Pixels = px(140.);
const COLUMN_NUMBER: Pixels = px(16.);
/// The menu of what a column holds.
const ROLE_MENU: Pixels = px(168.);
/// Where the lines under the columns start: under the first values.
const UNDER_VALUES: Pixels = px(188.);
const HINT_ROW: Pixels = px(36.);
const PENDING_FIELD: Pixels = px(104.);
const SKIP_FIELD: Pixels = px(88.);
const DELIMITER_MENU: Pixels = px(112.);
const DATE_ORDER_MENU: Pixels = px(156.);
const DECIMAL_MENU: Pixels = px(140.);
const MONEY_OUT_MENU: Pixels = px(148.);
/// The date in a sample row, which always shows its year.
const SAMPLE_DATE: Pixels = px(88.);

actions!(
    import_sheet,
    [
        /// Closes the sheet without importing anything.
        Cancel,
        /// Takes the sheet's next step: Preview rows on the columns step,
        /// Add on the preview.
        Proceed,
    ]
);

/// Registers the sheet's keys: esc closes it, ⌘↵ (Ctrl-↵ off macOS) takes
/// the next step. Call it once at start-up.
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys(key_bindings());
}

fn key_bindings() -> Vec<KeyBinding> {
    let context = Some(KEY_CONTEXT);
    let proceed = if cfg!(target_os = "macos") {
        "cmd-enter"
    } else {
        "ctrl-enter"
    };
    vec![
        KeyBinding::new("escape", Cancel, context),
        KeyBinding::new(proceed, Proceed, context),
    ]
}

/// The next-step key as the primary button shows it.
const PROCEED_KEY: &str = if cfg!(target_os = "macos") {
    "\u{2318}\u{21b5}"
} else {
    "Ctrl \u{21b5}"
};

/// Asks for a CSV file with the system's file picker. Resolves to `None` if
/// the user cancels, and to the sentence to show if the picker can't open.
pub fn choose_file(cx: &mut App) -> Task<Result<Option<PathBuf>, String>> {
    let chosen = cx.prompt_for_paths(PathPromptOptions {
        files: true,
        directories: false,
        multiple: false,
        prompt: Some("Import".into()),
    });
    cx.spawn(async move |_cx| match chosen.await {
        Ok(Ok(Some(mut paths))) => Ok(paths.pop()),
        // A picker dropped without an answer is a cancel.
        Ok(Ok(None)) | Err(_) => Ok(None),
        Ok(Err(error)) => Err(format!(
            "Stacktite couldn\u{2019}t open the file picker: {error}."
        )),
    })
}

/// What the sheet tells its owner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportSheetEvent {
    /// The rows were added. [`Closed`](Self::Closed) follows.
    Imported(Committed),
    /// The sheet is done, whether or not it imported anything. The owner
    /// drops it.
    Closed,
}

/// Where reading the file stands.
enum File {
    Reading,
    Read(Arc<[u8]>),
    /// The file can't be imported at all. The sentence says why.
    Broken(SharedString),
}

/// Which of the sheet's two steps shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Columns,
    Preview,
}

/// Which account the user has chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Choice {
    None,
    /// The account at this index of the loaded accounts.
    Existing(usize),
    New,
}

/// The fields for a new account, shown while "New account" is chosen.
struct NewAccount {
    name: Entity<TextInput>,
    kind: AccountKind,
    currency: Entity<TextInput>,
    errors: form::Errors,
}

/// The columns step: the user's choices and what was read with them.
struct ColumnsStep {
    draft: Draft,
    /// Where the draft came from: see [`columns::draft_for_account`].
    origin: Origin,
    /// The delimiter that splits the file best, once it is read.
    detected: CsvDelimiter,
    read: Option<columns::Read>,
    /// Why the file couldn't be read with the draft.
    failure: Option<SharedString>,
    /// Counts reads started, so only the latest one's result lands.
    readings: u64,
    skip: Entity<TextInput>,
    /// True while "Rows to skip" holds something other than a number.
    skip_invalid: bool,
    pending: Entity<TextInput>,
    delimiter: Entity<Select>,
    date_order: Entity<Select>,
    decimal: Entity<Select>,
    money_out: Entity<Select>,
    /// One menu per column, by column. Kept when the file turns out
    /// narrower, so a menu's focus survives a change of separator.
    roles: Vec<Entity<Select>>,
    preview_focus: FocusHandle,
}

/// The import sheet. Create it with `cx.new`, subscribe to its
/// [`ImportSheetEvent`]s, and draw it over the window.
pub struct ImportSheet {
    watch: Entity<LedgerWatch>,
    step: Step,
    columns: ColumnsStep,
    /// The mapping the columns step made, once the user went on with it.
    mapping: Option<Arc<CsvMapping>>,
    file_name: SharedString,
    file: File,
    /// The accounts, once read.
    accounts: Option<Vec<StoredAccount>>,
    /// Each account's saved columns, read with the accounts.
    saved: HashMap<AccountId, CsvMapping>,
    /// Why the accounts couldn't be read.
    accounts_failure: Option<SharedString>,
    /// Whether the first read of the accounts has picked the starting
    /// choice yet.
    chose_at_start: bool,
    choice: Choice,
    /// True when the choice was the account last imported into, picked for
    /// the user.
    choice_from_last_import: bool,
    new_account: NewAccount,
    prepared: Option<Box<Prepared>>,
    /// True while a preview is being worked out.
    preparing: bool,
    /// Why the preview couldn't be worked out.
    prepare_failure: Option<SharedString>,
    /// Counts previews started, so only the latest one's result lands.
    preparations: u64,
    show_skipped: bool,
    /// True while the rows are being added.
    committing: bool,
    /// Why adding failed, when it isn't about one field.
    commit_failure: Option<SharedString>,
    /// When to read the accounts again, which previews again.
    freshness: Freshness,
    this_year: u16,
    select: Entity<Select>,
    focus: FocusHandle,
    close_focus: FocusHandle,
    kind_focus: FocusHandle,
    back_focus: FocusHandle,
    cancel_focus: FocusHandle,
    add_focus: FocusHandle,
    scroll: UniformListScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<ImportSheetEvent> for ImportSheet {}

impl Focusable for ImportSheet {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl ImportSheet {
    /// A sheet importing the file at `path`, opening on its columns. It
    /// reads the file and the accounts on the background executor straight
    /// away, and takes focus.
    pub fn new(
        path: PathBuf,
        watch: Entity<LedgerWatch>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let file_name: SharedString = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.to_string_lossy().into_owned())
            .into();
        let select = cx.new(|cx| Select::new("Choose an account", window, cx));
        let name = cx.new(|cx| TextInput::new(window, cx).with_placeholder("Joint saver"));
        let currency = cx.new(|cx| TextInput::new(window, cx).with_text(form::FIRST_CURRENCY));

        let draft = Draft::new(CsvDelimiter::Comma);
        let skip =
            cx.new(|cx| TextInput::new(window, cx).with_text(&draft.header_rows.to_string()));
        let pending = cx.new(|cx| {
            TextInput::new(window, cx)
                .compact()
                .with_text(&draft.pending_value)
        });
        let format_select = |width: Pixels,
                             options: Vec<SelectOption>,
                             chosen: usize,
                             window: &mut Window,
                             cx: &mut Context<Self>| {
            cx.new(|cx| {
                let mut select = Select::new("", window, cx).with_width(width).regular();
                select.set_options(options, Some(chosen), cx);
                select
            })
        };
        let delimiter = format_select(
            DELIMITER_MENU,
            CsvDelimiter::ALL
                .iter()
                .map(|d| SelectOption::new(columns::delimiter_label(*d)))
                .collect(),
            index_of(&CsvDelimiter::ALL, draft.delimiter),
            window,
            cx,
        );
        let date_order = format_select(
            DATE_ORDER_MENU,
            columns::DATE_ORDERS
                .iter()
                .map(|order| SelectOption::new(columns::date_order_label(*order)))
                .collect(),
            index_of(&columns::DATE_ORDERS, draft.date_order),
            window,
            cx,
        );
        let decimal = format_select(
            DECIMAL_MENU,
            columns::DECIMALS
                .iter()
                .map(|(_, label, example)| SelectOption::new(*label).detail(*example))
                .collect(),
            columns::DECIMALS
                .iter()
                .position(|(value, ..)| *value == draft.decimal_separator)
                .unwrap_or(0),
            window,
            cx,
        );
        let money_out = format_select(
            MONEY_OUT_MENU,
            columns::MONEY_OUT
                .iter()
                .map(|(_, label, example)| SelectOption::new(*label).detail(*example))
                .collect(),
            columns::MONEY_OUT
                .iter()
                .position(|(value, ..)| *value == draft.money_out)
                .unwrap_or(0),
            window,
            cx,
        );

        let mut subscriptions = vec![
            cx.subscribe_in(&select, window, Self::on_select_event),
            cx.observe_in(&watch, window, |sheet: &mut Self, watch, window, cx| {
                if let Some(latest) = watch.read(cx).revision()
                    && sheet.freshness.changed(latest)
                {
                    sheet.read_accounts(window, cx);
                }
            }),
            cx.subscribe_in(
                &delimiter,
                window,
                |sheet, _, event: &SelectEvent, window, cx| {
                    let SelectEvent::Chosen(index) = *event;
                    if let Some(delimiter) = CsvDelimiter::ALL.get(index) {
                        sheet.change_draft(|draft| draft.delimiter = *delimiter, window, cx);
                    }
                },
            ),
            cx.subscribe_in(
                &date_order,
                window,
                |sheet, _, event: &SelectEvent, window, cx| {
                    let SelectEvent::Chosen(index) = *event;
                    if let Some(order) = columns::DATE_ORDERS.get(index) {
                        sheet.change_draft(|draft| draft.date_order = *order, window, cx);
                    }
                },
            ),
            cx.subscribe_in(
                &decimal,
                window,
                |sheet, _, event: &SelectEvent, window, cx| {
                    let SelectEvent::Chosen(index) = *event;
                    if let Some((decimal, ..)) = columns::DECIMALS.get(index) {
                        sheet.change_draft(|draft| draft.decimal_separator = *decimal, window, cx);
                    }
                },
            ),
            cx.subscribe_in(
                &money_out,
                window,
                |sheet, _, event: &SelectEvent, window, cx| {
                    let SelectEvent::Chosen(index) = *event;
                    if let Some((money_out, ..)) = columns::MONEY_OUT.get(index) {
                        sheet.change_draft(|draft| draft.money_out = *money_out, window, cx);
                    }
                },
            ),
        ];
        for input in [&name, &currency, &skip, &pending] {
            subscriptions.push(cx.subscribe_in(input, window, Self::on_input_event));
        }

        let focus = cx.focus_handle();
        let mut sheet = ImportSheet {
            watch,
            step: Step::Columns,
            columns: ColumnsStep {
                draft,
                origin: Origin::Fresh,
                detected: CsvDelimiter::Comma,
                read: None,
                failure: None,
                readings: 0,
                skip,
                skip_invalid: false,
                pending,
                delimiter,
                date_order,
                decimal,
                money_out,
                roles: Vec::new(),
                preview_focus: cx.focus_handle(),
            },
            mapping: None,
            file_name,
            file: File::Reading,
            accounts: None,
            saved: HashMap::new(),
            accounts_failure: None,
            chose_at_start: false,
            choice: Choice::None,
            choice_from_last_import: false,
            new_account: NewAccount {
                name,
                kind: AccountKind::Current,
                currency,
                errors: form::Errors::default(),
            },
            prepared: None,
            preparing: false,
            prepare_failure: None,
            preparations: 0,
            show_skipped: false,
            committing: false,
            commit_failure: None,
            freshness: Freshness::default(),
            this_year: current_year(),
            select,
            focus,
            close_focus: cx.focus_handle(),
            kind_focus: cx.focus_handle(),
            back_focus: cx.focus_handle(),
            cancel_focus: cx.focus_handle(),
            add_focus: cx.focus_handle(),
            scroll: UniformListScrollHandle::new(),
            _subscriptions: subscriptions,
        };
        sheet.read_file(path, window, cx);
        if sheet.freshness.start() {
            sheet.read_accounts(window, cx);
        }
        let select_focus = sheet.select.focus_handle(cx);
        window.focus(&select_focus, cx);
        sheet
    }

    /// Reads the file's bytes, checks they are text and finds the
    /// delimiter that splits them best, on the background executor.
    fn read_file(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |this, cx| {
            let read = cx
                .background_spawn(async move {
                    let bytes: Arc<[u8]> = std::fs::read(&path)
                        .map_err(|error| model::read_message(&error))?
                        .into();
                    let delimiter = model::detect_delimiter(&bytes)?;
                    Ok::<_, String>((bytes, delimiter))
                })
                .await;
            this.update_in(cx, |sheet, window, cx| {
                match read {
                    Ok((bytes, delimiter)) => {
                        sheet.file = File::Read(bytes);
                        sheet.columns.detected = delimiter;
                        if sheet.columns.origin == Origin::Fresh {
                            sheet.columns.draft.delimiter = delimiter;
                            sheet.show_draft(window, cx);
                        }
                        sheet.refresh(true, window, cx);
                    }
                    Err(message) => sheet.file = File::Broken(message.into()),
                }
                sheet.settle_focus(window, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Reads the accounts, the account last imported into and each
    /// account's saved columns, on the background executor. The first read
    /// picks the starting choice. Call it only when [`Freshness`] says to,
    /// so one read runs at a time.
    fn read_accounts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ledger = self.watch.read(cx).ledger().clone();
        cx.spawn_in(window, async move |this, cx| {
            let (before, result) = cx
                .background_spawn(async move {
                    let before = ledger.revision().ok();
                    let read = ledger.list_accounts().and_then(|(revision, accounts)| {
                        Ok((
                            revision,
                            accounts,
                            ledger.last_imported_account()?,
                            ledger.csv_mappings()?,
                        ))
                    });
                    (before, read)
                })
                .await;
            this.update_in(cx, |sheet, window, cx| {
                // A failed read is tried again once the data moves on.
                let read_at = match &result {
                    Ok((revision, ..)) => Some(*revision),
                    Err(_) => before,
                };
                let again = sheet.freshness.loaded(read_at);
                match result {
                    Ok((_, accounts, last, saved)) => {
                        sheet.saved = saved;
                        sheet.accounts_read(accounts, last, window, cx);
                    }
                    Err(error) => {
                        sheet.accounts_failure = Some(
                            format!(
                                "Stacktite couldn\u{2019}t read your accounts, so the file can\u{2019}t \
                                 be imported yet: {error}."
                            )
                            .into(),
                        );
                        cx.notify();
                    }
                }
                if again {
                    sheet.read_accounts(window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn accounts_read(
        &mut self,
        accounts: Vec<StoredAccount>,
        last: Option<AccountId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Keep the chosen account chosen when the list moves around it.
        let chosen_id = match self.choice {
            Choice::Existing(index) => self
                .accounts
                .as_ref()
                .and_then(|old| old.get(index))
                .map(|account| account.id),
            _ => None,
        };
        self.accounts_failure = None;
        let first = !self.chose_at_start;
        if first {
            self.chose_at_start = true;
            if let Some(index) = last.and_then(|id| accounts.iter().position(|a| a.id == id)) {
                self.choice = Choice::Existing(index);
                self.choice_from_last_import = true;
            } else if accounts.is_empty() {
                // A first import: the account has to be made here, starting
                // with its name.
                self.choice = Choice::New;
                let focus = self.new_account.name.focus_handle(cx);
                window.focus(&focus, cx);
            }
            // Before the file is read in it, so a first import reads the
            // amounts in this currency.
            let currency = form::newest_currency(&accounts);
            self.new_account.currency.update(cx, |input, cx| {
                input.set_text(currency.code(), window, cx);
            });
        } else if let Some(id) = chosen_id {
            self.choice = match accounts.iter().position(|a| a.id == id) {
                Some(index) => Choice::Existing(index),
                None => Choice::None,
            };
        }
        let options = accounts
            .iter()
            .map(|stored| {
                let account = &stored.account;
                SelectOption::new(account.name().to_owned()).detail(account.currency().code())
            })
            .chain([SelectOption::new("New account")])
            .collect();
        let chosen = match self.choice {
            Choice::None => None,
            Choice::Existing(index) => Some(index),
            Choice::New => Some(accounts.len()),
        };
        self.accounts = Some(accounts);
        self.select
            .update(cx, |select, cx| select.set_options(options, chosen, cx));
        // The step opens on the columns saved for the account it starts on.
        let loaded = first && self.load_saved_columns(window, cx);
        self.refresh(loaded, window, cx);
        self.settle_focus(window, cx);
        cx.notify();
    }

    /// The chosen account's id, if it is one already in the ledger.
    fn chosen_account(&self) -> Option<&StoredAccount> {
        match self.choice {
            Choice::Existing(index) => self.accounts.as_ref()?.get(index),
            _ => None,
        }
    }

    /// Changes the draft for the chosen account by the rules of
    /// [`columns::draft_for_account`]: its saved columns if it has any.
    /// Returns whether the draft changed.
    fn load_saved_columns(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let saved = self
            .chosen_account()
            .and_then(|account| self.saved.get(&account.id));
        let Some((draft, origin)) =
            columns::draft_for_account(self.columns.origin, saved, self.columns.detected)
        else {
            return false;
        };
        self.columns.draft = draft;
        self.columns.origin = origin;
        self.show_draft(window, cx);
        true
    }

    /// Sets every control of the columns step to what the draft holds,
    /// after the draft changed under them.
    fn show_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let step = &self.columns;
        let draft = &step.draft;
        let chosen = [
            (
                &step.delimiter,
                index_of(&CsvDelimiter::ALL, draft.delimiter),
            ),
            (
                &step.date_order,
                index_of(&columns::DATE_ORDERS, draft.date_order),
            ),
            (
                &step.decimal,
                columns::DECIMALS
                    .iter()
                    .position(|(value, ..)| *value == draft.decimal_separator)
                    .unwrap_or(0),
            ),
            (
                &step.money_out,
                columns::MONEY_OUT
                    .iter()
                    .position(|(value, ..)| *value == draft.money_out)
                    .unwrap_or(0),
            ),
        ];
        for (select, index) in chosen {
            select.update(cx, |select, cx| select.set_chosen(Some(index), cx));
        }
        for (column, select) in step.roles.iter().enumerate() {
            let role = draft.role(column);
            select.update(cx, |select, cx| select.set_chosen(Some(role.index()), cx));
        }
        // Each input's text is set only when it differs, so the caret stays
        // put in a field the user is typing in.
        let texts = [
            (step.skip.clone(), draft.header_rows.to_string()),
            (step.pending.clone(), draft.pending_value.clone()),
        ];
        for (input, text) in texts {
            input.update(cx, |input, cx| {
                if input.text() != text {
                    input.set_text(&text, window, cx);
                    input.set_invalid(false, cx);
                }
            });
        }
        self.columns.skip_invalid = false;
    }

    /// Changes the draft through `change` as the user asked, and reads the
    /// file with it again.
    fn change_draft(
        &mut self,
        change: impl FnOnce(&mut Draft),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        change(&mut self.columns.draft);
        self.columns.origin = Origin::Edited;
        self.read_columns(window, cx);
    }

    fn set_role(&mut self, column: usize, role: Role, window: &mut Window, cx: &mut Context<Self>) {
        self.columns.draft.set_role(column, role);
        self.columns.origin = Origin::Edited;
        // Another column may have gone back to Ignore.
        for (column, select) in self.columns.roles.iter().enumerate() {
            let role = self.columns.draft.role(column);
            select.update(cx, |select, cx| select.set_chosen(Some(role.index()), cx));
        }
        self.read_columns(window, cx);
    }

    /// Makes sure there is a menu for each of `count` columns.
    fn ensure_role_menus(&mut self, count: usize, window: &mut Window, cx: &mut Context<Self>) {
        while self.columns.roles.len() < count {
            let column = self.columns.roles.len();
            let role = self.columns.draft.role(column);
            let select = cx.new(|cx| {
                let mut select = Select::new("", window, cx).with_width(ROLE_MENU);
                let options = Role::ALL
                    .iter()
                    .map(|role| {
                        let option = SelectOption::new(role.label());
                        if *role == Role::Ignore {
                            option.faint()
                        } else {
                            option
                        }
                    })
                    .collect();
                select.set_options(options, Some(role.index()), cx);
                select
            });
            let subscription = cx.subscribe_in(
                &select,
                window,
                move |sheet, _, event: &SelectEvent, window, cx| {
                    let SelectEvent::Chosen(index) = *event;
                    if let Some(role) = Role::ALL.get(index) {
                        sheet.set_role(column, *role, window, cx);
                    }
                },
            );
            self._subscriptions.push(subscription);
            self.columns.roles.push(select);
        }
    }

    /// What the step reads the sample's amounts in: the chosen account's
    /// currency, or, before there is one, the newest account's.
    fn sample_currency(&self, cx: &App) -> Currency {
        self.target(cx).map_or_else(
            || form::newest_currency(self.accounts.as_deref().unwrap_or_default()),
            Target::currency,
        )
    }

    /// Reads the file's columns and first rows with the draft, on the
    /// background executor. What was shown stays until the new read lands.
    fn read_columns(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let File::Read(bytes) = &self.file else {
            return;
        };
        self.columns.readings += 1;
        let reading = self.columns.readings;
        let bytes = bytes.clone();
        let draft = self.columns.draft.clone();
        let currency = self.sample_currency(cx);
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_spawn(async move { columns::read(&bytes, &draft, currency) })
                .await;
            this.update_in(cx, |sheet, window, cx| {
                if reading != sheet.columns.readings {
                    return;
                }
                match result {
                    Ok(read) => {
                        sheet.ensure_role_menus(read.columns.len(), window, cx);
                        sheet.columns.read = Some(read);
                        sheet.columns.failure = None;
                    }
                    Err(message) => {
                        sheet.columns.read = None;
                        sheet.columns.failure = Some(message.into());
                    }
                }
                sheet.settle_focus(window, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Reads again what the current step shows, after the account or the
    /// file changed. With `fresh`, a preview for another account goes at
    /// once.
    fn refresh(&mut self, fresh: bool, window: &mut Window, cx: &mut Context<Self>) {
        match self.step {
            Step::Columns => self.read_columns(window, cx),
            Step::Preview => self.prepare(fresh, window, cx),
        }
    }

    /// What the chosen account means for reading the file, or `None` when
    /// there is nothing to preview yet.
    fn target(&self, cx: &App) -> Option<Target> {
        match self.choice {
            Choice::None => None,
            Choice::Existing(index) => {
                let stored = self.accounts.as_ref()?.get(index)?;
                Some(Target::Existing {
                    id: stored.id,
                    currency: stored.account.currency(),
                })
            }
            Choice::New => form::currency_of(self.new_account.currency.read(cx).text())
                .map(|currency| Target::New { currency }),
        }
    }

    /// Reads the file for the chosen account with the mapping the columns
    /// step made and previews the import, on the background executor. With
    /// `fresh`, what was shown for another account goes at once rather
    /// than when the new preview lands.
    fn prepare(&mut self, fresh: bool, window: &mut Window, cx: &mut Context<Self>) {
        let (File::Read(bytes), Some(mapping)) = (&self.file, &self.mapping) else {
            return;
        };
        let target = self.target(cx);
        if fresh || self.prepared.as_ref().map(|p| p.target) != target {
            self.prepared = None;
            self.show_skipped = false;
        }
        self.prepare_failure = None;
        self.preparations += 1;
        let Some(target) = target else {
            self.preparing = false;
            cx.notify();
            return;
        };
        let preparation = self.preparations;
        self.preparing = true;
        let ledger = self.watch.read(cx).ledger().clone();
        let bytes = bytes.clone();
        let mapping = mapping.clone();
        let this_year = self.this_year;
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    model::prepare(&ledger, &bytes, &mapping, target, this_year)
                })
                .await;
            this.update_in(cx, |sheet, window, cx| {
                if preparation != sheet.preparations {
                    return;
                }
                sheet.preparing = false;
                match result {
                    Ok(prepared) => sheet.prepared = Some(Box::new(prepared)),
                    Err(message) => {
                        sheet.prepared = None;
                        sheet.prepare_failure = Some(message.into());
                    }
                }
                // Add may have gone, with nothing new to add.
                sheet.settle_focus(window, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn on_select_event(
        &mut self,
        _select: &Entity<Select>,
        event: &SelectEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let SelectEvent::Chosen(index) = *event;
        let count = self.accounts.as_ref().map_or(0, Vec::len);
        self.choice = if index < count {
            Choice::Existing(index)
        } else {
            Choice::New
        };
        self.choice_from_last_import = false;
        self.commit_failure = None;
        if self.choice == Choice::New {
            let focus = self.new_account.name.focus_handle(cx);
            window.focus(&focus, cx);
        }
        // On the columns step another account brings its own columns, if
        // it has any. Once they are confirmed they stay.
        if self.step == Step::Columns {
            self.load_saved_columns(window, cx);
        }
        self.refresh(true, window, cx);
    }

    fn on_input_event(
        &mut self,
        input: &Entity<TextInput>,
        event: &TextInputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if *event != TextInputEvent::Changed {
            return;
        }
        if *input == self.columns.skip {
            let rows = columns::rows_to_skip(self.columns.skip.read(cx).text());
            self.columns.skip_invalid = rows.is_none();
            self.columns.skip.update(cx, |input, cx| {
                if input.is_invalid() != rows.is_none() {
                    input.set_invalid(rows.is_none(), cx);
                }
            });
            match rows {
                Some(rows) if rows != self.columns.draft.header_rows => {
                    self.change_draft(|draft| draft.header_rows = rows, window, cx);
                }
                _ => cx.notify(),
            }
            return;
        }
        if *input == self.columns.pending {
            let value = self.columns.pending.read(cx).text().to_owned();
            if value != self.columns.draft.pending_value {
                self.change_draft(|draft| draft.pending_value = value, window, cx);
            }
            return;
        }
        if *input == self.new_account.currency && self.choice == Choice::New {
            // A different currency reads the amounts differently.
            match self.step {
                Step::Columns => self.read_columns(window, cx),
                Step::Preview => {
                    if self.prepared.as_ref().map(|p| p.target) != self.target(cx)
                        || self.target(cx).is_none()
                    {
                        self.prepare(true, window, cx);
                    }
                }
            }
        }
        self.recheck(cx);
    }

    fn validate_new_account(&self, cx: &App) -> Result<stacktite_core::Account, form::Errors> {
        form::validate(form::Fields {
            name: self.new_account.name.read(cx).text(),
            kind: self.new_account.kind,
            currency: self.new_account.currency.read(cx).text(),
            amount: "",
            date: "",
        })
    }

    /// While a field of the new account shows an error, checks it again as
    /// the user types, as the Accounts form does.
    fn recheck(&mut self, cx: &mut Context<Self>) {
        if self.new_account.errors.is_empty() {
            return;
        }
        let fresh = self.validate_new_account(cx).err().unwrap_or_default();
        self.new_account.errors = self.new_account.errors.recheck(fresh);
        self.show_errors(cx);
    }

    fn show_errors(&mut self, cx: &mut Context<Self>) {
        let account = &self.new_account;
        for (input, invalid) in [
            (&account.name, account.errors.name.is_some()),
            (&account.currency, account.errors.currency.is_some()),
        ] {
            input.update(cx, |input, cx| {
                if input.is_invalid() != invalid {
                    input.set_invalid(invalid, cx);
                }
            });
        }
        cx.notify();
    }

    fn set_kind(&mut self, kind: AccountKind, cx: &mut Context<Self>) {
        self.new_account.kind = kind;
        cx.notify();
    }

    /// Why the columns step can't go on yet, or `None` when it can.
    fn columns_missing(&self) -> Option<&'static str> {
        if self.columns.skip_invalid {
            return Some("Give the rows to skip as a whole number, such as 1.");
        }
        self.columns
            .draft
            .mapping()
            .err()
            .map(columns::Missing::message)
    }

    /// Whether Preview rows would do something now.
    fn can_go_on(&self) -> bool {
        matches!(self.file, File::Read(_)) && self.columns_missing().is_none()
    }

    /// Goes on from the columns to the preview with the mapping they make.
    fn go_on(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.step != Step::Columns || !self.can_go_on() {
            return;
        }
        let Ok(mapping) = self.columns.draft.mapping() else {
            return;
        };
        self.mapping = Some(Arc::new(mapping));
        self.step = Step::Preview;
        self.commit_failure = None;
        self.prepare(true, window, cx);
        // Focus goes to the account menu, never to Add: a second ↵ on the
        // spot where "Preview rows" was must not add rows the user hasn't
        // seen. ⌘↵ still adds them from anywhere in the sheet.
        let menu = self.select.focus_handle(cx);
        window.focus(&menu, cx);
        cx.notify();
    }

    /// Goes back from the preview to the columns, every choice kept.
    fn back_to_columns(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.step != Step::Preview || self.committing {
            return;
        }
        self.step = Step::Columns;
        // Drops any preview still being worked out.
        self.preparations += 1;
        self.preparing = false;
        self.prepared = None;
        self.prepare_failure = None;
        self.show_skipped = false;
        self.commit_failure = None;
        self.read_columns(window, cx);
        self.settle_focus(window, cx);
        cx.notify();
    }

    fn proceed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.step {
            Step::Columns => self.go_on(window, cx),
            Step::Preview => self.add(window, cx),
        }
    }

    /// Whether Add would do something now.
    fn can_add(&self) -> bool {
        !self.committing
            && !self.preparing
            && self
                .prepared
                .as_ref()
                .is_some_and(|prepared| !prepared.summary.nothing_new())
    }

    /// Adds the new rows, creating the new account first if that is the
    /// choice, and saves the columns for the account, in one write through
    /// the watch. On success the sheet tells its owner and closes; on
    /// failure it says why and nothing is added.
    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.step != Step::Preview || !self.can_add() {
            return;
        }
        let Some(prepared) = self.prepared.clone() else {
            return;
        };
        let new_account = match self.choice {
            Choice::New => match self.validate_new_account(cx) {
                Ok(account) if account.currency() == prepared.target.currency() => Some(account),
                // The preview is for another currency: it is being redone.
                Ok(_) => return,
                Err(errors) => {
                    let focus = if errors.name.is_some() {
                        self.new_account.name.focus_handle(cx)
                    } else {
                        self.new_account.currency.focus_handle(cx)
                    };
                    self.new_account.errors = errors;
                    self.show_errors(cx);
                    window.focus(&focus, cx);
                    return;
                }
            },
            _ => None,
        };
        self.committing = true;
        self.commit_failure = None;
        self.select
            .update(cx, |select, cx| select.set_disabled(true, cx));
        let file_name = self.file_name.to_string();
        let write = self.watch.update(cx, |watch, cx| {
            watch.write(
                move |ledger| model::commit(ledger, &prepared, new_account.as_ref(), &file_name),
                cx,
            )
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = write.await;
            this.update_in(cx, |sheet, window, cx| sheet.committed(result, window, cx))
                .ok();
        })
        .detach();
        cx.notify();
    }

    fn committed(
        &mut self,
        result: Result<Committed, LedgerError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.committing = false;
        self.select
            .update(cx, |select, cx| select.set_disabled(false, cx));
        match result {
            Ok(committed) => {
                cx.emit(ImportSheetEvent::Imported(committed));
                cx.emit(ImportSheetEvent::Closed);
            }
            Err(error) => {
                if let Some(message) = form::duplicate_name_message(&error) {
                    self.new_account.errors.name = Some(message);
                    self.show_errors(cx);
                    let focus = self.new_account.name.focus_handle(cx);
                    window.focus(&focus, cx);
                } else if matches!(error, LedgerError::ImportPreviewOutdated) {
                    self.commit_failure = Some(
                        "The account changed while the sheet was open, so nothing was added. \
                         Check the rows again."
                            .into(),
                    );
                    self.prepare(false, window, cx);
                } else {
                    self.commit_failure = Some(
                        format!(
                            "Stacktite couldn\u{2019}t import the file, so nothing was added: \
                             {error}."
                        )
                        .into(),
                    );
                }
                self.settle_focus(window, cx);
            }
        }
        cx.notify();
    }

    /// Closes the sheet without importing, from Cancel, Close, × or esc.
    /// While the rows are being added the sheet stays, because the write
    /// can't be called back: closing would claim nothing was added.
    fn cancel(&mut self, cx: &mut Context<Self>) {
        if !self.committing {
            cx.emit(ImportSheetEvent::Closed);
        }
    }

    fn toggle_skipped(&mut self, cx: &mut Context<Self>) {
        self.show_skipped = !self.show_skipped;
        cx.notify();
    }

    /// The sheet's controls that can take focus now, in Tab order, so Tab
    /// stays inside the sheet while it covers the window and never stops on
    /// a control that isn't drawn or is disabled.
    fn focus_order(&self, cx: &App) -> Vec<FocusHandle> {
        let broken = matches!(self.file, File::Broken(_));
        let mut order = vec![self.close_focus.clone()];
        if !broken && !self.committing {
            order.push(self.select.focus_handle(cx));
        }
        if !broken && self.choice == Choice::New {
            order.push(self.new_account.name.focus_handle(cx));
            order.push(self.kind_focus.clone());
            order.push(self.new_account.currency.focus_handle(cx));
        }
        if !broken && self.step == Step::Columns {
            let step = &self.columns;
            order.push(step.delimiter.focus_handle(cx));
            order.push(step.skip.focus_handle(cx));
            order.push(step.date_order.focus_handle(cx));
            order.push(step.decimal.focus_handle(cx));
            if step.draft.asks_how_money_out_is_written() {
                order.push(step.money_out.focus_handle(cx));
            }
            let shown = step.read.as_ref().map_or(0, |read| read.columns.len());
            for (column, select) in step.roles.iter().take(shown).enumerate() {
                order.push(select.focus_handle(cx));
                if step.draft.role(column) == Role::Status {
                    order.push(step.pending.focus_handle(cx));
                }
            }
        }
        if !broken && self.step == Step::Preview && !self.committing {
            order.push(self.back_focus.clone());
        }
        if !self.committing {
            order.push(self.cancel_focus.clone());
        }
        match self.step {
            Step::Columns if self.can_go_on() => order.push(self.columns.preview_focus.clone()),
            Step::Preview if self.shows_add() && self.can_add() => {
                order.push(self.add_focus.clone())
            }
            _ => {}
        }
        order
    }

    /// Puts focus back on a control when the one that had it has gone, such
    /// as the account menu once the file turns out broken, or Add once there
    /// is nothing new. Without this, keys would reach no part of the sheet
    /// and esc would stop closing it.
    fn settle_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let order = self.focus_order(cx);
        if order.iter().any(|handle| handle.is_focused(window)) {
            return;
        }
        // Close is always there; after it comes the account, or Cancel for
        // a broken file.
        let fallback = order.get(1).unwrap_or(&self.close_focus).clone();
        window.focus(&fallback, cx);
    }

    fn move_focus(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let order = self.focus_order(cx);
        let current = order.iter().position(|handle| handle.is_focused(window));
        let next = cycle(current, order.len(), forward);
        if let Some(handle) = order.get(next) {
            window.focus(handle, cx);
        }
    }

    /// Whether the preview's footer offers Add: not for a broken file, and
    /// not when the file has nothing new.
    fn shows_add(&self) -> bool {
        match &self.file {
            File::Broken(_) => false,
            _ => !self
                .prepared
                .as_ref()
                .is_some_and(|prepared| prepared.summary.nothing_new()),
        }
    }

    fn rows(&mut self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(prepared) = &self.prepared else {
            return Vec::new();
        };
        let summary = &prepared.summary;
        let shown = |index: usize| {
            summary.rows.get(index).or_else(|| {
                self.show_skipped
                    .then(|| summary.skipped_rows.get(index - summary.rows.len()))
                    .flatten()
            })
        };
        range
            .filter_map(|index| {
                let row = shown(index)?;
                let last_problem = matches!(row, Row::Problem { .. })
                    && !matches!(shown(index + 1), Some(Row::Problem { .. }));
                Some(match row {
                    Row::NewHead { text, skipped } => {
                        let toggle = cx.listener(|sheet, _, _window, cx| sheet.toggle_skipped(cx));
                        let link = (*skipped > 0).then(|| {
                            let label = if self.show_skipped {
                                "Hide the skipped rows".to_owned()
                            } else {
                                format!("Show the {} skipped", skipped)
                            };
                            div()
                                .id("toggle-skipped")
                                .cursor_pointer()
                                .text_color(theme::COLOR_ACCENT_TEXT)
                                .hover(|style| style.text_color(theme::COLOR_INK))
                                .on_click(toggle)
                                .child(label)
                        });
                        group_head(text.clone()).children(link).into_any_element()
                    }
                    row => list_row(row, last_problem).into_any_element(),
                })
            })
            .collect()
    }
}

/// Where `value` is in `all`, or 0.
fn index_of<T: PartialEq>(all: &[T], value: T) -> usize {
    all.iter().position(|each| *each == value).unwrap_or(0)
}

/// The control Tab or Shift-Tab moves to among `len` controls, from the one
/// at `current`, wrapping round. With none focused, Tab starts at the first
/// and Shift-Tab at the last.
fn cycle(current: Option<usize>, len: usize, forward: bool) -> usize {
    if len == 0 {
        return 0;
    }
    match (current, forward) {
        (Some(index), true) => (index + 1) % len,
        (Some(index), false) => (index + len - 1) % len,
        (None, true) => 0,
        (None, false) => len - 1,
    }
}

impl Render for ImportSheet {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let subtitle: SharedString = match (&self.file, self.step, &self.prepared) {
            (File::Broken(_), ..) => "This file can\u{2019}t be imported".into(),
            (_, Step::Columns, _) => self
                .columns
                .read
                .as_ref()
                .map_or_else(|| "CSV".into(), |read| columns::subtitle(read).into()),
            (_, Step::Preview, Some(prepared)) => prepared.summary.subtitle.clone().into(),
            (_, Step::Preview, None) => "CSV".into(),
        };
        let close = cx.listener(|sheet, _: &(), _window, cx| sheet.cancel(cx));
        let header = div()
            .flex_none()
            .flex()
            .items_start()
            .justify_between()
            .gap(theme::SPACING_4)
            .pt(theme::SPACING_5)
            .pb(px(18.))
            .pl(theme::SPACING_8)
            .pr(theme::SPACING_6)
            .border_b_1()
            .border_color(theme::COLOR_HAIRLINE)
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(theme::SPACING_1)
                    .child(
                        div()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(theme::TEXT_FIGURE)
                            .line_height(theme::LEADING_FIGURE)
                            .font_weight(theme::FONT_WEIGHT_MEDIUM)
                            .child(format!("Import {}", self.file_name)),
                    )
                    .child(
                        div()
                            .text_size(theme::TEXT_LABEL)
                            .line_height(theme::LEADING_LABEL)
                            .text_color(theme::COLOR_MUTED)
                            .child(subtitle),
                    ),
            )
            .child(
                div()
                    .id("import-close")
                    .track_focus(&self.close_focus)
                    .tab_index(0)
                    .size(theme::SPACING_ICON_BUTTON)
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(theme::RADIUS_MD)
                    .cursor_pointer()
                    .hover(|style| style.bg(theme::COLOR_SURFACE_HOVER))
                    .focus_visible(|style| style.shadow(vec![focus_ring()]))
                    .on_click(move |_, window, cx| close(&(), window, cx))
                    .child(Icon::Close.render(CLOSE_ICON, theme::COLOR_MUTED)),
            );

        let body = match (&self.file, self.step) {
            (File::Broken(message), _) => broken_file(message.clone()).into_any_element(),
            (_, Step::Columns) => self.render_columns_step(cx).into_any_element(),
            (_, Step::Preview) => div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .child(self.render_summary(window, cx))
                .child(self.render_rows(cx))
                .into_any_element(),
        };
        let footer = match self.step {
            Step::Columns => self.render_columns_footer(cx).into_any_element(),
            Step::Preview => self.render_footer(cx).into_any_element(),
        };

        let sheet = div()
            .id("import-sheet")
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(|sheet, _: &Cancel, _window, cx| sheet.cancel(cx)))
            .on_action(cx.listener(|sheet, _: &Proceed, window, cx| sheet.proceed(window, cx)))
            .on_action(
                cx.listener(|sheet, _: &FocusNext, window, cx| sheet.move_focus(true, window, cx)),
            )
            .on_action(cx.listener(|sheet, _: &FocusPrevious, window, cx| {
                sheet.move_focus(false, window, cx)
            }))
            .w(theme::CONTAINER_SHEET)
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .overflow_hidden()
            .rounded_t(theme::RADIUS_WINDOW)
            .bg(theme::COLOR_SURFACE)
            .shadow(sheet_shadow())
            .text_size(theme::TEXT_META)
            .line_height(theme::LEADING_LABEL)
            .child(header)
            .child(body)
            .child(footer);

        div()
            .id("import-scrim")
            .occlude()
            .absolute()
            .inset_0()
            .flex()
            .justify_center()
            .pt(ABOVE_SHEET)
            .bg(theme::COLOR_SCRIM)
            .child(sheet)
    }
}

impl ImportSheet {
    /// "Into", the account menu and the note beside it, as both steps show
    /// them.
    fn render_into(&self) -> impl IntoElement {
        let saved_columns = self.step == Step::Columns
            && self
                .chosen_account()
                .and_then(|account| self.saved.get(&account.id))
                .is_some_and(|saved| self.columns.draft.mapping().as_ref() == Ok(saved));
        let note: Option<&'static str> = match self.choice {
            Choice::None => Some("A CSV file doesn\u{2019}t say which account it\u{2019}s from"),
            Choice::Existing(_) if saved_columns => {
                Some("Columns as you set them for this account last time")
            }
            Choice::Existing(_) if self.choice_from_last_import => Some("Where you last imported"),
            Choice::Existing(_) => None,
            Choice::New => Some("Created when you add the rows"),
        };
        div()
            .flex()
            .items_center()
            .gap(theme::SPACING_2_5)
            .child(
                div()
                    .text_size(theme::TEXT_LABEL)
                    .text_color(theme::COLOR_MUTED)
                    .child("Into"),
            )
            .child(self.select.clone())
            .children(note.map(|note| div().text_color(theme::COLOR_FAINT).child(note)))
    }

    fn render_summary(&self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let counts = self.prepared.as_ref().map(|prepared| {
            div()
                .flex()
                .flex_wrap()
                .gap(theme::SPACING_8 + theme::SPACING_2)
                .children(prepared.summary.counts.iter().map(|count| {
                    let colour = match count.tone {
                        Tone::Add => theme::COLOR_INK,
                        Tone::Plain => theme::COLOR_INK_2,
                        Tone::Broken => theme::COLOR_BROKEN,
                    };
                    div()
                        .flex()
                        .flex_col()
                        .gap(theme::SPACING_0_5)
                        .child(
                            div()
                                .text_size(theme::TEXT_KEY)
                                .line_height(theme::LEADING_KEY)
                                .text_color(colour)
                                .when(count.tone == Tone::Add, |figure| {
                                    figure.font_weight(theme::FONT_WEIGHT_MEDIUM)
                                })
                                .child(count.figure.clone()),
                        )
                        .child(div().text_color(theme::COLOR_MUTED).child(count.label))
                }))
        });

        div()
            .flex_none()
            .flex()
            .flex_col()
            .gap(theme::SPACING_5)
            .py(theme::SPACING_5)
            .px(theme::SPACING_8)
            .border_b_1()
            .border_color(theme::COLOR_HAIRLINE)
            .child(self.render_into())
            .when(self.choice == Choice::New, |summary| {
                summary.child(self.render_new_account(cx))
            })
            .children(counts)
    }

    /// The new account's name, kind and currency side by side, their errors
    /// under them.
    fn render_new_account(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let account = &self.new_account;
        let labels = AccountKind::ALL
            .iter()
            .map(|kind| SharedString::from(kind_label(*kind)))
            .collect();
        let selected = AccountKind::ALL
            .iter()
            .position(|kind| *kind == account.kind)
            .unwrap_or(0);
        let entity = cx.entity();
        let kind = Segmented::new(
            "new-account-kind",
            &self.kind_focus,
            labels,
            selected,
            move |index, _window, cx| {
                entity.update(cx, |sheet, cx| sheet.set_kind(AccountKind::ALL[index], cx));
            },
        );
        div()
            .flex()
            .flex_col()
            .gap(theme::SPACING_1_5)
            .child(
                div()
                    .flex()
                    .items_end()
                    .gap(theme::SPACING_3)
                    .child(labelled(
                        "Name",
                        div()
                            .w(theme::CONTAINER_FIELD_SHORT)
                            .child(account.name.clone()),
                    ))
                    .child(labelled("Kind", div().flex().child(kind)))
                    .child(labelled(
                        "Currency",
                        div()
                            .w(theme::CONTAINER_COLUMN_FIGURE)
                            .child(account.currency.clone()),
                    )),
            )
            .children(account.errors.name.clone().map(error_line))
            .children(account.errors.currency.clone().map(error_line))
    }

    /// The columns step's body: the account and the file's formats, then
    /// the columns and the first rows as they'll be read.
    fn render_columns_step(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let step = &self.columns;
        let format = div()
            .flex()
            .flex_wrap()
            .items_end()
            .gap(theme::SPACING_4)
            .child(labelled("Separated by", step.delimiter.clone()))
            .child(labelled(
                "Rows to skip",
                div().w(SKIP_FIELD).child(step.skip.clone()),
            ))
            .child(labelled("Dates read as", step.date_order.clone()))
            .child(labelled("Decimal mark", step.decimal.clone()))
            .when(step.draft.asks_how_money_out_is_written(), |format| {
                format.child(labelled("Money out is", step.money_out.clone()))
            });
        let settings = div()
            .flex_none()
            .flex()
            .flex_col()
            .gap(theme::SPACING_5)
            .py(theme::SPACING_5)
            .px(theme::SPACING_8)
            .border_b_1()
            .border_color(theme::COLOR_HAIRLINE)
            .child(self.render_into())
            .when(self.choice == Choice::New, |settings| {
                settings.child(self.render_new_account(cx))
            })
            .child(format)
            .children(
                step.skip_invalid
                    .then(|| error_line("Give the rows to skip as a whole number, such as 1.")),
            );

        let mut rows = div()
            .id("import-columns")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col();
        if let Some(message) = self
            .accounts_failure
            .clone()
            .or_else(|| step.failure.clone())
        {
            rows = rows.child(
                div()
                    .px(theme::SPACING_8)
                    .py(theme::SPACING_5)
                    .child(error_line(message)),
            );
        } else if let Some(read) = &step.read {
            rows = rows.child(
                div()
                    .h(theme::SPACING_ROW)
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(theme::SPACING_4)
                    .px(theme::SPACING_8)
                    .text_color(theme::COLOR_FAINT)
                    .child(div().w(COLUMN_NAME).flex_none().child("Column in the file"))
                    .child(div().flex_1().min_w_0().child("First values"))
                    .child(div().w(ROLE_MENU).flex_none().child("Holds")),
            );
            for (index, column) in read.columns.iter().enumerate() {
                let role = step.draft.role(index);
                let Some(menu) = step.roles.get(index) else {
                    continue;
                };
                rows = rows.child(column_row(index, column, role, menu.clone()));
                if role == Role::Status {
                    rows = rows.child(
                        div()
                            .h(theme::SPACING_ROW)
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(theme::SPACING_2)
                            .pl(UNDER_VALUES)
                            .pr(theme::SPACING_8)
                            .text_color(theme::COLOR_MUTED)
                            .child("Lines whose status is")
                            .child(
                                div()
                                    .w(PENDING_FIELD)
                                    .flex_none()
                                    .child(step.pending.clone()),
                            )
                            .child("are left out until they post."),
                    );
                }
            }
            if step.draft.column_of(Role::TransactionId).is_none() {
                rows = rows.child(
                    div()
                        .h(HINT_ROW)
                        .flex_none()
                        .flex()
                        .items_center()
                        .pl(UNDER_VALUES)
                        .pr(theme::SPACING_8)
                        .border_t_1()
                        .border_color(theme::COLOR_HAIRLINE_SOFT)
                        .text_color(theme::COLOR_FAINT)
                        .child(
                            "If the file has a transaction id column, choose it: it keeps \
                             identical lines from different exports apart.",
                        ),
                );
            }
            rows = rows.child(
                div()
                    .h(theme::SPACING_ROW)
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(theme::SPACING_2)
                    .px(theme::SPACING_8)
                    .border_t_1()
                    .border_color(theme::COLOR_HAIRLINE)
                    .text_color(theme::COLOR_FAINT)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child("The first rows, as they\u{2019}ll be added"),
                    )
                    .children(columns::unreadable_note(read.unreadable)),
            );
            match &read.sample {
                Some(sample) if sample.is_empty() => {
                    rows = rows.child(sample_note(
                        "The file holds no rows after the skipped ones.",
                    ));
                }
                Some(sample) => {
                    rows = rows.children(sample.iter().map(sample_row));
                }
                None => {
                    rows = rows.child(sample_note(
                        "They show here once the date, payee and amount columns are chosen.",
                    ));
                }
            }
        }

        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(settings)
            .child(rows)
    }

    fn render_columns_footer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let broken = matches!(self.file, File::Broken(_));
        let (note, colour): (SharedString, _) = if broken {
            ("Nothing was added.".into(), theme::COLOR_MUTED)
        } else if let Some(missing) = self.columns_missing() {
            (missing.into(), theme::COLOR_MUTED)
        } else {
            let account = match self.choice {
                Choice::Existing(_) => self
                    .chosen_account()
                    .map(|account| account.account.name().to_owned()),
                Choice::New => Some("the new account".to_owned()),
                Choice::None => None,
            };
            let note = match account {
                Some(account) => {
                    format!("These columns are kept for {account} once you add the rows.")
                }
                None => "These columns are kept for the account once you add the rows.".to_owned(),
            };
            (note.into(), theme::COLOR_MUTED)
        };
        let cancel = cx.listener(|sheet, _: &(), _window, cx| sheet.cancel(cx));
        let go_on = cx.listener(|sheet, _: &(), window, cx| sheet.go_on(window, cx));
        footer()
            .child(div().flex_1().min_w_0().text_color(colour).child(note))
            .child(
                Button::quiet(
                    "import-cancel",
                    if broken { "Close" } else { "Cancel" },
                    &self.cancel_focus,
                )
                .key("esc")
                .on_press(move |window, cx| cancel(&(), window, cx)),
            )
            .when(!broken, |footer| {
                footer.child(
                    Button::primary(
                        "import-preview",
                        "Preview rows",
                        &self.columns.preview_focus,
                    )
                    .large()
                    .key(PROCEED_KEY)
                    .disabled(!self.can_go_on())
                    .on_press(move |window, cx| go_on(&(), window, cx)),
                )
            })
    }

    fn render_rows(&self, cx: &mut Context<Self>) -> AnyElement {
        if let Some(message) = self
            .accounts_failure
            .clone()
            .or_else(|| self.prepare_failure.clone())
        {
            return div()
                .flex_1()
                .min_h_0()
                .px(theme::SPACING_8)
                .py(theme::SPACING_5)
                .child(error_line(message))
                .into_any_element();
        }
        let Some(prepared) = &self.prepared else {
            let hint = match (&self.file, self.choice) {
                (File::Reading, _) => None,
                (_, Choice::None) => {
                    Some("Choose the account these rows belong to, and they\u{2019}ll show here.")
                }
                (_, Choice::New) if self.target(cx).is_none() => {
                    Some("Give the new account\u{2019}s currency to see what the file adds.")
                }
                _ => None,
            };
            return div()
                .flex_1()
                .min_h_0()
                .flex()
                .items_center()
                .justify_center()
                .text_size(theme::TEXT_LABEL)
                .text_color(theme::COLOR_MUTED)
                .children(hint)
                .into_any_element();
        };
        let summary = &prepared.summary;
        let count = summary.rows.len()
            + if self.show_skipped {
                summary.skipped_rows.len()
            } else {
                0
            };
        uniform_list(
            "import-rows",
            count,
            cx.processor(|sheet, range, _window, cx| sheet.rows(range, cx)),
        )
        .track_scroll(&self.scroll)
        .flex_1()
        .min_h_0()
        .into_any_element()
    }

    fn render_footer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let nothing_new = self
            .prepared
            .as_ref()
            .is_some_and(|prepared| prepared.summary.nothing_new());
        let broken = matches!(self.file, File::Broken(_));
        let (note, note_colour): (SharedString, _) = match &self.commit_failure {
            Some(failure) => (failure.clone(), theme::COLOR_BROKEN),
            None if broken => ("Nothing was added.".into(), theme::COLOR_MUTED),
            None if nothing_new => ("Nothing new in this file".into(), theme::COLOR_MUTED),
            None if self.choice == Choice::New => (
                "Creates the account and adds its rows. Nothing is added until you press Add."
                    .into(),
                theme::COLOR_MUTED,
            ),
            None => (
                "Nothing is added until you press Add.".into(),
                theme::COLOR_MUTED,
            ),
        };
        let back = cx.listener(|sheet, _: &(), window, cx| sheet.back_to_columns(window, cx));
        let cancel = cx.listener(|sheet, _: &(), _window, cx| sheet.cancel(cx));
        let add = cx.listener(|sheet, _: &(), window, cx| sheet.add(window, cx));
        let shows_add = self.shows_add();
        let add_label = self
            .prepared
            .as_ref()
            .map_or_else(|| "Add rows".to_owned(), |p| p.summary.add_label());

        footer()
            .child(div().flex_1().min_w_0().text_color(note_colour).child(note))
            .when(!broken, |footer| {
                footer.child(
                    Button::quiet("import-back", "Columns", &self.back_focus)
                        .disabled(self.committing)
                        .on_press(move |window, cx| back(&(), window, cx)),
                )
            })
            .child(
                Button::quiet(
                    "import-cancel",
                    if shows_add { "Cancel" } else { "Close" },
                    &self.cancel_focus,
                )
                .key("esc")
                .disabled(self.committing)
                .on_press(move |window, cx| cancel(&(), window, cx)),
            )
            .when(shows_add, |footer| {
                footer.child(
                    Button::primary("import-add", add_label, &self.add_focus)
                        .large()
                        .key(PROCEED_KEY)
                        .disabled(!self.can_add())
                        .on_press(move |window, cx| add(&(), window, cx)),
                )
            })
    }
}

/// The footer both steps share: a note at the left, buttons at the right.
fn footer() -> gpui::Div {
    div()
        .flex_none()
        .h(theme::SPACING_TITLE_AREA + theme::SPACING_1)
        .flex()
        .items_center()
        .gap(theme::SPACING_4)
        .pl(theme::SPACING_8)
        .pr(theme::SPACING_6)
        .bg(theme::COLOR_SHEET_FOOTER)
        .border_t_1()
        .border_color(theme::COLOR_HAIRLINE)
}

/// A control with its label above it, 6px apart, as in the Accounts form.
fn labelled(text: &'static str, control: impl IntoElement) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .gap(theme::SPACING_1_5)
        .child(div().text_color(theme::COLOR_MUTED).child(text))
        .child(control)
}

/// One 40px row of the columns step: the column's number and title, its
/// first values in mono, and the menu of what it holds. An ignored column
/// is faint.
fn column_row(
    index: usize,
    column: &columns::Column,
    role: Role,
    menu: Entity<Select>,
) -> impl IntoElement {
    let ignored = role == Role::Ignore;
    let separator = "  \u{b7}  ";
    let text = column.values.join(separator);
    // The dots between values sit back in the pence colour, unless the
    // whole column already does.
    let mut highlights = Vec::new();
    if !ignored {
        let mut at = 0;
        for value in column
            .values
            .iter()
            .take(column.values.len().saturating_sub(1))
        {
            at += value.len();
            highlights.push((
                at..at + separator.len(),
                HighlightStyle {
                    color: Some(theme::COLOR_PENCE.into()),
                    ..HighlightStyle::default()
                },
            ));
            at += separator.len();
        }
    }
    div()
        .h(COLUMN_ROW)
        .flex_none()
        .flex()
        .items_center()
        .gap(theme::SPACING_4)
        .px(theme::SPACING_8)
        .border_t_1()
        .border_color(theme::COLOR_HAIRLINE_SOFT)
        .child(
            div()
                .w(COLUMN_NAME)
                .flex_none()
                .flex()
                .items_baseline()
                .gap(theme::SPACING_2)
                .child(
                    div()
                        .w(COLUMN_NUMBER)
                        .flex_none()
                        .text_color(theme::COLOR_FAINT)
                        .child((index + 1).to_string()),
                )
                .child(
                    div()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .text_size(theme::TEXT_LABEL)
                        .text_color(if ignored {
                            theme::COLOR_FAINT
                        } else {
                            theme::COLOR_INK
                        })
                        .child(column.title.clone()),
                ),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .font_family(theme::FONT_MONO)
                .text_size(theme::TEXT_CODE)
                .line_height(theme::LEADING_CODE)
                .text_color(if ignored {
                    theme::COLOR_FAINT
                } else {
                    theme::COLOR_INK_2
                })
                .child(StyledText::new(text).with_highlights(highlights)),
        )
        .child(div().flex_none().child(menu))
}

/// A faint line where the sample's rows would be.
fn sample_note(text: &'static str) -> impl IntoElement {
    div()
        .h(theme::SPACING_ROW)
        .flex_none()
        .flex()
        .items_center()
        .px(theme::SPACING_8)
        .border_t_1()
        .border_color(theme::COLOR_HAIRLINE_SOFT)
        .text_color(theme::COLOR_FAINT)
        .child(text)
}

/// One of the first rows as the columns step reads it, 32px tall: its line,
/// date, payee and amount, faint if it is pending, on broken-tint with the
/// reason in the payee's lane if it can't be read.
fn sample_row(line: &SampleLine) -> impl IntoElement {
    let row = div()
        .h(theme::SPACING_ROW)
        .flex_none()
        .flex()
        .items_center()
        .gap(theme::SPACING_4)
        .px(theme::SPACING_8)
        .border_t_1();
    let number = |text: &str, colour| {
        div()
            .w(LEAD_COLUMN)
            .flex_none()
            .text_color(colour)
            .child(text.to_owned())
    };
    let date = |text: &str, colour| {
        div()
            .w(SAMPLE_DATE)
            .flex_none()
            .overflow_hidden()
            .whitespace_nowrap()
            .text_size(theme::TEXT_LABEL)
            .text_color(colour)
            .child(text.to_owned())
    };
    let lane = || {
        div()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .whitespace_nowrap()
            .text_ellipsis()
    };
    let amount = || {
        div()
            .w(theme::CONTAINER_COLUMN_AMOUNT)
            .flex_none()
            .flex()
            .justify_end()
            .whitespace_nowrap()
    };
    let mono = |element: gpui::Div| {
        element
            .font_family(theme::FONT_MONO)
            .text_size(theme::TEXT_CODE)
            .line_height(theme::LEADING_CODE)
    };
    match line {
        SampleLine::Posted {
            line,
            date: day,
            payee,
            memo,
            amount: money,
        } => {
            let text = match memo {
                Some(memo) => format!("{payee} {memo}"),
                None => payee.clone(),
            };
            let faint = memo.as_ref().map(|memo| {
                (
                    text.len() - memo.len()..text.len(),
                    HighlightStyle {
                        color: Some(theme::COLOR_FAINT.into()),
                        ..HighlightStyle::default()
                    },
                )
            });
            row.border_color(theme::COLOR_HAIRLINE_SOFT)
                .child(number(line, theme::COLOR_FAINT))
                .child(date(day, theme::COLOR_MUTED))
                .child(
                    lane()
                        .text_size(theme::TEXT_LABEL)
                        .text_color(theme::COLOR_INK)
                        .child(StyledText::new(text).with_highlights(faint)),
                )
                .child(
                    mono(amount())
                        .text_color(theme::COLOR_INK)
                        .child(money.clone()),
                )
        }
        SampleLine::Pending {
            line,
            date: day,
            payee,
        } => row
            .border_color(theme::COLOR_HAIRLINE_SOFT)
            .text_color(theme::COLOR_FAINT)
            .child(number(line, theme::COLOR_FAINT))
            .child(date(day, theme::COLOR_FAINT))
            .child(lane().text_size(theme::TEXT_LABEL).child(payee.clone()))
            .child(amount().child("Pending, left out")),
        SampleLine::Unreadable {
            line,
            date: day,
            reason,
            amount: money,
        } => row
            .bg(theme::COLOR_BROKEN_TINT)
            .border_color(rgba(0x00000000))
            .child(number(line, theme::COLOR_BROKEN))
            .child(mono(
                div()
                    .w(SAMPLE_DATE)
                    .flex_none()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_color(theme::COLOR_INK_2)
                    .child(day.clone()),
            ))
            .child(lane().text_color(theme::COLOR_INK).child(reason.clone()))
            .child(
                mono(amount())
                    .text_color(theme::COLOR_INK_2)
                    .child(money.clone()),
            ),
    }
}

/// The body when the file can't be imported: the broken head, then why.
fn broken_file(message: SharedString) -> impl IntoElement {
    div()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .child(
            div()
                .h(theme::SPACING_ROW)
                .flex_none()
                .flex()
                .items_center()
                .gap(theme::SPACING_2)
                .px(theme::SPACING_8)
                .bg(theme::COLOR_BROKEN_TINT)
                .child(Icon::Error.render(HEAD_ICON, theme::COLOR_BROKEN))
                .child(
                    div()
                        .font_weight(theme::FONT_WEIGHT_MEDIUM)
                        .child("This file can\u{2019}t be imported"),
                ),
        )
        .child(
            div()
                .px(theme::SPACING_8)
                .py(theme::SPACING_4)
                .text_size(theme::TEXT_LABEL)
                .text_color(theme::COLOR_INK_2)
                .child(message),
        )
}

/// The head of a group of rows: faint text, room for a link at the right.
fn group_head(text: String) -> gpui::Div {
    div()
        .w_full()
        .h(theme::SPACING_ROW)
        .flex()
        .items_center()
        .gap(theme::SPACING_2)
        .px(theme::SPACING_8)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_color(theme::COLOR_FAINT)
                .child(text),
        )
}

/// One row of the list other than the new rows' head, 32px tall.
fn list_row(row: &Row, last_problem: bool) -> gpui::Div {
    let line = || {
        div()
            .w_full()
            .h(theme::SPACING_ROW)
            .flex()
            .items_center()
            .gap(theme::SPACING_4)
            .px(theme::SPACING_8)
            .border_b_1()
    };
    let truncated = |text: String| {
        div()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .whitespace_nowrap()
            .text_ellipsis()
            .child(text)
    };
    let amount = |text: String, colour| {
        div()
            .w(theme::CONTAINER_COLUMN_AMOUNT)
            .flex_none()
            .flex()
            .justify_end()
            .text_color(colour)
            .child(text)
    };
    let lead = |text: String| {
        div()
            .w(LEAD_COLUMN)
            .flex_none()
            .whitespace_nowrap()
            .text_color(theme::COLOR_MUTED)
            .child(text)
    };
    match row {
        Row::ProblemsHead(text) => div()
            .w_full()
            .h(theme::SPACING_ROW)
            .flex()
            .items_center()
            .gap(theme::SPACING_2)
            .px(theme::SPACING_8)
            .bg(theme::COLOR_BROKEN_TINT)
            .child(Icon::Error.render(HEAD_ICON, theme::COLOR_BROKEN))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .font_weight(theme::FONT_WEIGHT_MEDIUM)
                    .child(text.clone()),
            ),
        Row::Problem {
            line: number,
            text,
            reason,
        } => line()
            .border_color(if last_problem {
                theme::COLOR_HAIRLINE
            } else {
                theme::COLOR_HAIRLINE_SOFT
            })
            .child(lead(number.clone()))
            .child(
                truncated(text.clone())
                    .font_family(theme::FONT_MONO)
                    .text_size(theme::TEXT_CODE)
                    .line_height(theme::LEADING_CODE)
                    .text_color(theme::COLOR_INK_2),
            )
            .child(
                div()
                    .flex_none()
                    .max_w(px(320.))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_color(theme::COLOR_MUTED)
                    .child(reason.clone()),
            ),
        Row::New {
            date,
            payee,
            amount: money,
            possible_duplicate,
        } => line()
            .border_color(theme::COLOR_HAIRLINE_SOFT)
            .text_size(theme::TEXT_LABEL)
            .child(lead(date.clone()))
            .child(truncated(payee.clone()).text_color(theme::COLOR_INK))
            .when(*possible_duplicate, |row| {
                row.child(
                    div()
                        .w(theme::CONTAINER_COLUMN_CATEGORY)
                        .flex_none()
                        .text_color(theme::COLOR_ATTENTION)
                        .child("May be a duplicate"),
                )
            })
            .child(amount(money.clone(), theme::COLOR_INK)),
        Row::SkippedHead(text) => group_head(text.clone()),
        Row::Skipped {
            date,
            payee,
            amount: money,
        } => line()
            .border_color(theme::COLOR_HAIRLINE_SOFT)
            .text_size(theme::TEXT_LABEL)
            .child(lead(date.clone()))
            .child(truncated(payee.clone()).text_color(theme::COLOR_MUTED))
            .child(amount(money.clone(), theme::COLOR_MUTED)),
        Row::NewHead { text, .. } => group_head(text.clone()),
    }
}

/// The sheet's edges and the shadow it casts upwards, from the board.
fn sheet_shadow() -> Vec<BoxShadow> {
    vec![
        BoxShadow {
            color: rgba(0x0000008C).into(),
            offset: point(px(0.), px(-24.)),
            blur_radius: px(64.),
            spread_radius: px(0.),
            inset: false,
        },
        BoxShadow {
            color: theme::COLOR_HIGHLIGHT.into(),
            offset: point(px(0.), px(1.)),
            blur_radius: px(0.),
            spread_radius: px(0.),
            inset: true,
        },
        BoxShadow {
            color: theme::COLOR_HAIRLINE_STRONG.into(),
            offset: point(px(0.), px(0.)),
            blur_radius: px(0.),
            spread_radius: px(1.),
            inset: true,
        },
    ]
}

/// The 2px accent-text keyboard focus ring, inside the control, as on the
/// sidebar's items.
fn focus_ring() -> BoxShadow {
    BoxShadow {
        color: theme::COLOR_ACCENT_TEXT.into(),
        offset: point(px(0.), px(0.)),
        blur_radius: px(0.),
        spread_radius: px(2.),
        inset: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_key_binding_parses() {
        assert_eq!(key_bindings().len(), 2);
    }

    #[test]
    fn tab_wraps_round_the_sheets_controls() {
        assert_eq!(cycle(Some(0), 3, true), 1);
        assert_eq!(cycle(Some(2), 3, true), 0);
        assert_eq!(cycle(Some(0), 3, false), 2);
        assert_eq!(cycle(None, 3, true), 0);
        assert_eq!(cycle(None, 3, false), 2);
        assert_eq!(cycle(None, 0, true), 0);
    }
}
