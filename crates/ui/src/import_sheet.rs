//! The import sheet, drawn to the "Import sheet" board in Paper: it reads a
//! bank's CSV file, shows what importing it into an account would change,
//! and adds nothing until the user says so.
//!
//! The sheet rises over the window on a scrim, 860px wide with 40px of
//! window above it. Its header names the file and what was read from it.
//! The summary says which account the rows go into and counts them: new,
//! already here, and lines that couldn't be read, which always add up to
//! the file's rows. The list shows the lines that couldn't be read first,
//! each with a plain reason, then the new rows, newest first; the skipped
//! rows show on request. The footer's one primary adds the rows, or, with
//! nothing new, the sheet says so and offers only Close.
//!
//! A CSV file doesn't say which account it is from, so the sheet never
//! guesses: it starts on the account the last import went into, if there
//! was one, and the user can change it. "New account" in the same menu
//! asks for a name, kind and currency. That account is created in the same
//! write as the import, so cancelling at any step writes nothing.
//!
//! The board's parts that need what CSV files and this release don't have
//! are left out: recognising the bank, checking a closing balance, and the
//! category a rule would give each row. A possible duplicate is marked and
//! added with the new rows; leaving one out isn't offered yet.
//!
//! The file is read, parsed and previewed on the background executor, by
//! the rules in [`model`]. The sheet needs a [`CsvMapping`] to read the file,
//! which comes from whoever opens it. The app has no mapping step yet
//! (SLI-252), so nothing in the app opens the sheet: only tests and the
//! `import_sheet` example do, with a mapping of their own.
//!
//! While the sheet is open it observes the app's [`LedgerWatch`] and keeps a
//! [`Freshness`]: if another process writes, it reads the accounts and the
//! preview again. It adds the
//! rows through the watch, so every view reloads at once, then tells its
//! owner through [`ImportSheetEvent`], and the owner closes it.

pub mod model;

use std::path::PathBuf;
use std::sync::Arc;

use gpui::{
    AnyElement, App, BoxShadow, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement,
    KeyBinding, PathPromptOptions, SharedString, Subscription, Task, UniformListScrollHandle,
    Window, actions, div, point, prelude::*, px, rgba, uniform_list,
};
use stacktite_core::{AccountKind, CsvMapping};
use stacktite_ledger::{Error as LedgerError, StoredAccount};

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

use model::{Committed, Prepared, Row, Target, Tone};

/// The key context the sheet's own keys live in.
pub const KEY_CONTEXT: &str = "ImportSheet";

/// Space between the window's top edge and the sheet, from the board.
const ABOVE_SHEET: gpui::Pixels = px(40.);
/// Width of the line number in a row that couldn't be read, and of the
/// date in a new row: the board's date column.
const LEAD_COLUMN: gpui::Pixels = theme::CONTAINER_COLUMN_DATE;
/// Size of the close icon, from the board.
const CLOSE_ICON: gpui::Pixels = px(16.);
/// Size of the icon on the head of the lines that couldn't be read.
const HEAD_ICON: gpui::Pixels = px(12.);

actions!(
    import_sheet,
    [
        /// Closes the sheet without importing anything.
        Cancel,
        /// Adds the new rows to the account.
        AddRows,
    ]
);

/// Registers the sheet's keys: esc closes it, ⌘↵ (Ctrl-↵ off macOS) adds
/// the rows. Call it once at start-up.
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys(key_bindings());
}

fn key_bindings() -> Vec<KeyBinding> {
    let context = Some(KEY_CONTEXT);
    let add = if cfg!(target_os = "macos") {
        "cmd-enter"
    } else {
        "ctrl-enter"
    };
    vec![
        KeyBinding::new("escape", Cancel, context),
        KeyBinding::new(add, AddRows, context),
    ]
}

/// The add key as the button shows it.
const ADD_KEY: &str = if cfg!(target_os = "macos") {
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

/// The import sheet. Create it with `cx.new`, subscribe to its
/// [`ImportSheetEvent`]s, and draw it over the window.
pub struct ImportSheet {
    watch: Entity<LedgerWatch>,
    mapping: Arc<CsvMapping>,
    file_name: SharedString,
    file: File,
    /// The accounts, once read.
    accounts: Option<Vec<StoredAccount>>,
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
    /// A sheet importing the file at `path`, read with `mapping`. It reads
    /// the file and the accounts on the background executor straight away,
    /// and takes focus.
    pub fn new(
        path: PathBuf,
        mapping: CsvMapping,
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

        let mut subscriptions = vec![
            cx.subscribe_in(&select, window, Self::on_select_event),
            cx.observe_in(&watch, window, |sheet: &mut Self, watch, window, cx| {
                if let Some(latest) = watch.read(cx).revision()
                    && sheet.freshness.changed(latest)
                {
                    sheet.read_accounts(window, cx);
                }
            }),
        ];
        for input in [&name, &currency] {
            subscriptions.push(cx.subscribe_in(input, window, Self::on_input_event));
        }

        let focus = cx.focus_handle();
        let mut sheet = ImportSheet {
            watch,
            mapping: Arc::new(mapping),
            file_name,
            file: File::Reading,
            accounts: None,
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

    /// Reads the file's bytes and checks they are text the mapping can
    /// split, on the background executor.
    fn read_file(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let mapping = self.mapping.clone();
        cx.spawn_in(window, async move |this, cx| {
            let read = cx
                .background_spawn(async move {
                    let bytes: Arc<[u8]> = std::fs::read(&path)
                        .map_err(|error| model::read_message(&error))?
                        .into();
                    model::check_file(&bytes, &mapping)?;
                    Ok::<_, String>(bytes)
                })
                .await;
            this.update_in(cx, |sheet, window, cx| {
                sheet.file = match read {
                    Ok(bytes) => File::Read(bytes),
                    Err(message) => File::Broken(message.into()),
                };
                sheet.prepare(true, window, cx);
                sheet.settle_focus(window, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Reads the accounts and the account last imported into, on the
    /// background executor. The first read picks the starting choice. Call
    /// it only when [`Freshness`] says to, so one read runs at a time.
    fn read_accounts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ledger = self.watch.read(cx).ledger().clone();
        cx.spawn_in(window, async move |this, cx| {
            let (before, result) = cx
                .background_spawn(async move {
                    let before = ledger.revision().ok();
                    let read = ledger.list_accounts().and_then(|(revision, accounts)| {
                        Ok((revision, accounts, ledger.last_imported_account()?))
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
                    Ok((_, accounts, last)) => sheet.accounts_read(accounts, last, window, cx),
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
        last: Option<stacktite_ledger::AccountId>,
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
        if !self.chose_at_start {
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
            // Before the choice below previews, so a first import reads the
            // file in this currency.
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
        self.prepare(false, window, cx);
        self.settle_focus(window, cx);
        cx.notify();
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

    /// Reads the file for the chosen account and previews the import, on the
    /// background executor. With `fresh`, what was shown for another account
    /// goes at once rather than when the new preview lands.
    fn prepare(&mut self, fresh: bool, window: &mut Window, cx: &mut Context<Self>) {
        let File::Read(bytes) = &self.file else {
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
        let mapping = self.mapping.clone();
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
        self.prepare(true, window, cx);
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
        if *input == self.new_account.currency && self.choice == Choice::New {
            // A different currency reads the amounts differently.
            if self.prepared.as_ref().map(|p| p.target) != self.target(cx)
                || self.target(cx).is_none()
            {
                self.prepare(true, window, cx);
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
    /// choice, in one write through the watch. On success the sheet tells
    /// its owner and closes; on failure it says why and nothing is added.
    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_add() {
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
        if !self.committing {
            order.push(self.cancel_focus.clone());
        }
        if self.shows_add() && self.can_add() {
            order.push(self.add_focus.clone());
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

    /// Whether the footer offers Add: not for a broken file, and not when
    /// the file has nothing new.
    fn shows_add(&self) -> bool {
        match &self.file {
            File::Broken(_) => false,
            _ => !self
                .prepared
                .as_ref()
                .is_some_and(|prepared| prepared.summary.nothing_new()),
        }
    }

    fn rows(&mut self, range: std::ops::Range<usize>, cx: &mut Context<Self>) -> Vec<AnyElement> {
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
        let subtitle: SharedString = match (&self.file, &self.prepared) {
            (_, Some(prepared)) => prepared.summary.subtitle.clone().into(),
            (File::Broken(_), _) => "This file can\u{2019}t be imported".into(),
            _ => "CSV".into(),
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

        let body = match &self.file {
            File::Broken(message) => broken_file(message.clone()).into_any_element(),
            _ => div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .child(self.render_summary(window, cx))
                .child(self.render_rows(cx))
                .into_any_element(),
        };

        let sheet = div()
            .id("import-sheet")
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(|sheet, _: &Cancel, _window, cx| sheet.cancel(cx)))
            .on_action(cx.listener(|sheet, _: &AddRows, window, cx| sheet.add(window, cx)))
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
            .child(self.render_footer(cx));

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
    fn render_summary(&self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let note: Option<&'static str> = match self.choice {
            Choice::None => Some("A CSV file doesn\u{2019}t say which account it\u{2019}s from"),
            Choice::Existing(_) if self.choice_from_last_import => Some("Where you last imported"),
            Choice::Existing(_) => None,
            Choice::New => Some("Created when you add the rows"),
        };
        let into = div()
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
            .children(note.map(|note| div().text_color(theme::COLOR_FAINT).child(note)));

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
            .child(into)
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
        let cancel = cx.listener(|sheet, _: &(), _window, cx| sheet.cancel(cx));
        let add = cx.listener(|sheet, _: &(), window, cx| sheet.add(window, cx));
        let shows_add = self.shows_add();
        let add_label = self
            .prepared
            .as_ref()
            .map_or_else(|| "Add rows".to_owned(), |p| p.summary.add_label());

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
            .child(div().flex_1().min_w_0().text_color(note_colour).child(note))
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
                        .key(ADD_KEY)
                        .disabled(!self.can_add())
                        .on_press(move |window, cx| add(&(), window, cx)),
                )
            })
    }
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
