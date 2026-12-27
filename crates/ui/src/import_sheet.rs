pub mod columns;
mod columns_step;
pub mod model;
mod preview;

use std::collections::HashMap;
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;

use gpui::{
    AnyElement, App, Context, Div, ElementId, Entity, EventEmitter, FocusHandle, Focusable,
    IntoElement, KeyBinding, PathPromptOptions, Pixels, ScrollStrategy, SharedString, Stateful,
    Subscription, Task, UniformListScrollHandle, Window, actions, div, prelude::*, px,
    uniform_list,
};
use stacktite_core::{AccountKind, CsvMapping};
use stacktite_ledger::{AccountId, Error as LedgerError, StoredAccount};

use crate::button::{self, Button};
use crate::focus;
use crate::icon::Icon;
use crate::input::{TextInput, TextInputEvent};
use crate::places::accounts::{error_line, form, kind_label};
use crate::places::ledger::{DATE_COLUMN, current_year};
use crate::segmented::Segmented;
use crate::select::{Select, SelectEvent, SelectOption};
use crate::sheet::{self, focus_ring};
use crate::theme;
use crate::watch::{Freshness, LedgerWatch};
use crate::{FocusNext, FocusPrevious};

use columns::{Origin, Role};
use columns_step::ColumnsStep;
use model::{Committed, Mark, Row, Summary, Target, Tone};
use preview::Preview;

pub const KEY_CONTEXT: &str = "ImportSheet";
const MARKED_CONTEXT: &str = "PossibleDuplicates";

const LEAD_COLUMN: Pixels = DATE_COLUMN;
const HEAD_ICON: Pixels = px(12.);

const FOCUS_BAR: Pixels = px(2.);

actions!(
    import_sheet,
    [Cancel, Proceed, PreviousMarked, NextMarked, ToggleLeftOut,]
);

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys(key_bindings());
}

fn key_bindings() -> Vec<KeyBinding> {
    let context = Some(KEY_CONTEXT);
    let marked = Some(MARKED_CONTEXT);
    let proceed = if cfg!(target_os = "macos") {
        "cmd-enter"
    } else {
        "ctrl-enter"
    };
    vec![
        KeyBinding::new("escape", Cancel, context),
        KeyBinding::new(proceed, Proceed, context),
        KeyBinding::new("up", PreviousMarked, marked),
        KeyBinding::new("k", PreviousMarked, marked),
        KeyBinding::new("down", NextMarked, marked),
        KeyBinding::new("j", NextMarked, marked),
        KeyBinding::new("space", ToggleLeftOut, marked),
        KeyBinding::new("enter", ToggleLeftOut, marked),
    ]
}

const PROCEED_KEY: &str = if cfg!(target_os = "macos") {
    "\u{2318}\u{21b5}"
} else {
    "Ctrl \u{21b5}"
};

pub fn choose_file(cx: &mut App) -> Task<Result<Option<PathBuf>, String>> {
    let chosen = cx.prompt_for_paths(PathPromptOptions {
        files: true,
        directories: false,
        multiple: false,
        prompt: Some("Import".into()),
    });
    cx.spawn(async move |_cx| match chosen.await {
        Ok(Ok(Some(mut paths))) => Ok(paths.pop()),
        Ok(Ok(None)) | Err(_) => Ok(None),
        Ok(Err(error)) => Err(format!(
            "Stacktite couldn\u{2019}t open the file picker: {error}."
        )),
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportSheetEvent {
    Imported(Committed),
    Closed,
}

enum File {
    Reading,
    Read(Arc<[u8]>),
    Broken(SharedString),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Columns,
    Preview,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Choice {
    None,
    Existing(usize),
    New,
}

struct NewAccount {
    name: Entity<TextInput>,
    kind: AccountKind,
    currency: Entity<TextInput>,
    errors: form::Errors,
}

pub struct ImportSheet {
    watch: Entity<LedgerWatch>,
    step: Step,
    columns: ColumnsStep,
    mapping: Option<Arc<CsvMapping>>,
    file_name: SharedString,
    file: File,
    accounts: Option<Vec<StoredAccount>>,
    saved: HashMap<AccountId, CsvMapping>,
    accounts_failure: Option<SharedString>,
    chose_at_start: bool,
    choice: Choice,
    choice_from_last_import: bool,
    new_account: NewAccount,
    preview: Preview,
    freshness: Freshness,
    this_year: u16,
    select: Entity<Select>,
    focus: FocusHandle,
    close_focus: FocusHandle,
    kind_focus: FocusHandle,
    back_focus: FocusHandle,
    cancel_focus: FocusHandle,
    add_focus: FocusHandle,
    leave_out_all_focus: FocusHandle,
    put_all_back_focus: FocusHandle,
    marked_focus: FocusHandle,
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

        let columns = ColumnsStep::new(window, cx);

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
        subscriptions.extend(columns.subscriptions(window, cx));
        for input in [&name, &currency, &columns.skip, &columns.pending] {
            subscriptions.push(cx.subscribe_in(input, window, Self::on_input_event));
        }

        let focus = cx.focus_handle();
        let mut sheet = ImportSheet {
            watch,
            step: Step::Columns,
            columns,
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
            preview: Preview::default(),
            freshness: Freshness::default(),
            this_year: current_year(),
            select,
            focus,
            close_focus: cx.focus_handle(),
            kind_focus: cx.focus_handle(),
            back_focus: cx.focus_handle(),
            cancel_focus: cx.focus_handle(),
            add_focus: cx.focus_handle(),
            leave_out_all_focus: cx.focus_handle(),
            put_all_back_focus: cx.focus_handle(),
            marked_focus: cx.focus_handle(),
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
                        sheet.refresh(window, cx);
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

    fn read_accounts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ledger = self.watch.read(cx).ledger().clone();
        cx.spawn_in(window, async move |this, cx| {
            let (before, result) = cx
                .background_spawn(async move {
                    let before = ledger.revision().ok();
                    (before, ledger.import_start())
                })
                .await;
            this.update_in(cx, |sheet, window, cx| {
                let read_at = match &result {
                    Ok((revision, ..)) => Some(*revision),
                    Err(_) => before,
                };
                let again = sheet.freshness.loaded(read_at);
                match result {
                    Ok((_, start)) => {
                        sheet.saved = start.csv_mappings;
                        sheet.accounts_read(start.accounts, start.last_imported, window, cx);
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
                self.choice = Choice::New;
                let focus = self.new_account.name.focus_handle(cx);
                window.focus(&focus, cx);
            }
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
        if first {
            self.load_saved_columns(window, cx);
        }
        self.refresh(window, cx);
        self.settle_focus(window, cx);
        cx.notify();
    }

    fn chosen_account(&self) -> Option<&StoredAccount> {
        match self.choice {
            Choice::Existing(index) => self.accounts.as_ref()?.get(index),
            _ => None,
        }
    }

    fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.step {
            Step::Columns => self.read_columns(window, cx),
            Step::Preview => self.prepare(window, cx),
        }
    }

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

    fn prepare(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (File::Read(bytes), Some(mapping)) = (&self.file, &self.mapping) else {
            return;
        };
        let target = self.target(cx);
        cx.notify();
        let Some(preparation) = self.preview.prepare(target) else {
            return;
        };
        let target = preparation.target;
        let ledger = self.watch.read(cx).ledger().clone();
        let bytes = bytes.clone();
        let mapping = mapping.clone();
        let file_name = self.file_name.clone();
        let this_year = self.this_year;
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    model::prepare(&ledger, &bytes, &mapping, target, &file_name, this_year)
                })
                .await;
            this.update_in(cx, |sheet, window, cx| {
                if sheet.preview.finish(preparation, result) {
                    sheet.settle_focus(window, cx);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn toggle_left_out(&mut self, marked: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.preview.toggle_left_out(marked) {
            self.settle_focus(window, cx);
            cx.notify();
        }
    }

    fn set_all_left_out(&mut self, left_out: bool, window: &mut Window, cx: &mut Context<Self>) {
        let (pressed, other) = if left_out {
            (&self.leave_out_all_focus, &self.put_all_back_focus)
        } else {
            (&self.put_all_back_focus, &self.leave_out_all_focus)
        };
        if !self.preview.is_adding() && pressed.is_focused(window) {
            window.focus(&other.clone(), cx);
        }
        if self.preview.set_all_left_out(left_out) {
            self.settle_focus(window, cx);
            cx.notify();
        }
    }

    fn move_marked(&mut self, forward: bool, cx: &mut Context<Self>) {
        self.preview.move_marked(forward);
        self.scroll_to_marked();
        cx.notify();
    }

    fn scroll_to_marked(&self) {
        if let Some(row) = self.preview.marked_row() {
            self.scroll.scroll_to_item(row, ScrollStrategy::Nearest);
        }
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
        self.preview.reset();
        if self.choice == Choice::New {
            let focus = self.new_account.name.focus_handle(cx);
            window.focus(&focus, cx);
        }
        if self.step == Step::Columns {
            self.load_saved_columns(window, cx);
        }
        self.refresh(window, cx);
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
            self.skip_changed(window, cx);
            return;
        }
        if *input == self.columns.pending {
            self.pending_changed(window, cx);
            return;
        }
        if *input == self.new_account.currency && self.choice == Choice::New {
            match self.step {
                Step::Columns => self.read_columns(window, cx),
                Step::Preview => {
                    let target = self.target(cx);
                    if target.is_none() || self.preview.target() != target {
                        self.prepare(window, cx);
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

    fn go_on(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.step != Step::Columns || !self.can_go_on() {
            return;
        }
        let Ok(mapping) = self.columns.draft.mapping() else {
            return;
        };
        self.mapping = Some(Arc::new(mapping));
        self.step = Step::Preview;
        self.prepare(window, cx);
        let menu = self.select.focus_handle(cx);
        window.focus(&menu, cx);
        cx.notify();
    }

    fn back_to_columns(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.step != Step::Preview || !self.preview.reset() {
            return;
        }
        self.step = Step::Columns;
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

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.step != Step::Preview || !self.preview.can_add() {
            return;
        }
        let Some(mut prepared) = self.preview.prepared().cloned() else {
            return;
        };
        if self.choice == Choice::New {
            match self.validate_new_account(cx) {
                Ok(account) => {
                    if prepared.preview.set_new_account(account).is_err() {
                        return;
                    }
                }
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
            }
        }
        if !self.preview.start_adding() {
            return;
        }
        self.select
            .update(cx, |select, cx| select.set_disabled(true, cx));
        let write = self.watch.update(cx, |watch, cx| {
            watch.write(move |ledger| model::commit(ledger, &prepared), cx)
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
        self.select
            .update(cx, |select, cx| select.set_disabled(false, cx));
        match result {
            Ok(committed) => {
                cx.emit(ImportSheetEvent::Imported(committed));
            }
            Err(error) => {
                if let Some(message) = form::duplicate_name_message(&error) {
                    self.new_account.errors.name = Some(message);
                    self.show_errors(cx);
                    let focus = self.new_account.name.focus_handle(cx);
                    window.focus(&focus, cx);
                }
                if self.preview.add_failed(&error) {
                    self.prepare(window, cx);
                }
                self.settle_focus(window, cx);
            }
        }
        cx.notify();
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        if !self.preview.is_adding() {
            cx.emit(ImportSheetEvent::Closed);
        }
    }

    fn toggle_skipped(&mut self, cx: &mut Context<Self>) {
        self.preview.toggle_skipped();
        cx.notify();
    }

    fn focus_order(&self, cx: &App) -> Vec<FocusHandle> {
        let broken = matches!(self.file, File::Broken(_));
        let mut order = vec![self.close_focus.clone()];
        if !broken && !self.preview.is_adding() {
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
        if !broken && self.step == Step::Preview && !self.preview.is_adding() {
            if let Some(summary) = self.preview.summary() {
                if summary.can_leave_out_all() {
                    order.push(self.leave_out_all_focus.clone());
                }
                if summary.can_put_all_back() {
                    order.push(self.put_all_back_focus.clone());
                }
                if !summary.marked.is_empty() {
                    order.push(self.marked_focus.clone());
                }
            }
            order.push(self.back_focus.clone());
        }
        if !self.preview.is_adding() {
            order.push(self.cancel_focus.clone());
        }
        match self.step {
            Step::Columns if self.can_go_on() => order.push(self.columns.preview_focus.clone()),
            Step::Preview if self.shows_add() && self.preview.can_add() => {
                order.push(self.add_focus.clone())
            }
            _ => {}
        }
        order
    }

    fn settle_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let order = self.focus_order(cx);
        if order.iter().any(|handle| handle.is_focused(window)) {
            return;
        }
        let fallback = order.get(1).unwrap_or(&self.close_focus).clone();
        window.focus(&fallback, cx);
    }

    fn move_focus(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let order = self.focus_order(cx);
        let current = order.iter().position(|handle| handle.is_focused(window));
        let next = focus::cycle(current, order.len(), forward);
        if let Some(handle) = order.get(next) {
            window.focus(handle, cx);
            if *handle == self.marked_focus {
                self.scroll_to_marked();
            }
        }
    }

    fn shows_add(&self) -> bool {
        match &self.file {
            File::Broken(_) => false,
            _ => !self.preview.nothing_new(),
        }
    }

    fn rows(
        &mut self,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let Some(summary) = self.preview.summary() else {
            return Vec::new();
        };
        let focused = (self.marked_focus.is_focused(window) && window.last_input_was_keyboard())
            .then(|| self.preview.marked_row())
            .flatten();
        let shown = |index: usize| {
            summary.rows.get(index).or_else(|| {
                self.preview
                    .shows_skipped()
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
                            let label = if self.preview.shows_skipped() {
                                "Hide the skipped rows".to_owned()
                            } else {
                                format!("Show the {} skipped", skipped)
                            };
                            link_text("toggle-skipped", label).on_click(toggle)
                        });
                        group_head(text.clone()).children(link).into_any_element()
                    }
                    row => {
                        let link = match (row, summary.marked.binary_search(&index)) {
                            (
                                Row::New {
                                    possible_duplicate: Some(mark),
                                    ..
                                },
                                Ok(marked),
                            ) => {
                                let toggle = cx.listener(move |sheet, _, window, cx| {
                                    sheet.toggle_left_out(marked, window, cx)
                                });
                                Some(
                                    link_text(("toggle-left-out", marked), mark_action(*mark))
                                        .on_click(toggle),
                                )
                            }
                            _ => None,
                        };
                        list_row(row, last_problem, link)
                            .when(focused == Some(index), |row| {
                                row.relative().bg(theme::COLOR_SURFACE_HOVER).child(
                                    div()
                                        .absolute()
                                        .left_0()
                                        .top_0()
                                        .w(FOCUS_BAR)
                                        .h(theme::SPACING_ROW)
                                        .bg(theme::COLOR_ACCENT),
                                )
                            })
                            .into_any_element()
                    }
                })
            })
            .collect()
    }
}

fn mark_action(mark: Mark) -> &'static str {
    match mark {
        Mark::Kept => "Leave out",
        Mark::LeftOut => "Put back",
    }
}

fn link_text(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .cursor_pointer()
        .text_color(theme::COLOR_ACCENT_TEXT)
        .hover(|style| style.text_color(theme::COLOR_INK))
        .child(label.into())
}

impl Render for ImportSheet {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let subtitle: SharedString = match (&self.file, self.step, self.preview.summary()) {
            (File::Broken(_), ..) => "This file can\u{2019}t be imported".into(),
            (_, Step::Columns, _) => self
                .columns
                .read
                .as_ref()
                .map_or_else(|| "CSV".into(), |read| columns::subtitle(read).into()),
            (_, Step::Preview, Some(summary)) => summary.subtitle.clone().into(),
            (_, Step::Preview, None) => "CSV".into(),
        };
        let close = cx.listener(|sheet, _: &(), _window, cx| sheet.cancel(cx));
        let header = sheet::header(
            format!("Import {}", self.file_name),
            subtitle,
            sheet::close_button("import-close", &self.close_focus, move |window, cx| {
                close(&(), window, cx)
            }),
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
                .children(self.render_marked_bar(cx))
                .child(self.render_rows(cx))
                .into_any_element(),
        };
        let footer = match self.step {
            Step::Columns => self.render_columns_footer(cx).into_any_element(),
            Step::Preview => self.render_footer(cx).into_any_element(),
        };

        let sheet = sheet::frame("import-sheet")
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
            .child(header)
            .child(body)
            .child(footer);

        sheet::over_window("import-scrim", sheet, window)
    }
}

impl ImportSheet {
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
        let counts = self.preview.summary().map(|summary| {
            div()
                .flex()
                .flex_wrap()
                .gap(theme::SPACING_8 + theme::SPACING_2)
                .children(summary.counts.iter().map(|count| {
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

    fn render_marked_bar(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let summary = self.preview.summary()?;
        let note = summary.marked_note()?;
        let all = |id: &'static str, label: &'static str, focus: &FocusHandle, left_out| {
            let click = cx.listener(move |sheet, _, window, cx| {
                sheet.set_all_left_out(left_out, window, cx);
            });
            let press = cx.listener(move |sheet, _: &button::Press, window, cx| {
                sheet.set_all_left_out(left_out, window, cx);
            });
            link_text(id, label)
                .key_context(button::KEY_CONTEXT)
                .track_focus(focus::control(focus, self.preview.is_adding()))
                .px(theme::SPACING_1)
                .mx(-theme::SPACING_1)
                .rounded(theme::RADIUS_SM)
                .focus_visible(|style| style.shadow(vec![focus_ring()]))
                .on_click(click)
                .on_action(press)
        };
        let leave_out = summary.can_leave_out_all().then(|| {
            all(
                "leave-out-all",
                "Leave out all",
                &self.leave_out_all_focus,
                true,
            )
        });
        let put_back = summary.can_put_all_back().then(|| {
            all(
                "put-all-back",
                "Put all back",
                &self.put_all_back_focus,
                false,
            )
        });
        Some(
            div()
                .h(theme::SPACING_ROW)
                .flex_none()
                .flex()
                .items_center()
                .gap(theme::SPACING_4)
                .px(theme::SPACING_8)
                .border_b_1()
                .border_color(theme::COLOR_HAIRLINE)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_color(theme::COLOR_INK_2)
                        .child(note),
                )
                .children(leave_out)
                .children(put_back),
        )
    }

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
            .or_else(|| self.preview.failure().cloned())
        {
            return div()
                .flex_1()
                .min_h_0()
                .px(theme::SPACING_8)
                .py(theme::SPACING_5)
                .child(error_line(message))
                .into_any_element();
        }
        let Some(summary) = self.preview.summary() else {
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
        let count = summary.rows.len()
            + if self.preview.shows_skipped() {
                summary.skipped_rows.len()
            } else {
                0
            };
        let list = uniform_list(
            "import-rows",
            count,
            cx.processor(|sheet, range, window, cx| sheet.rows(range, window, cx)),
        )
        .track_scroll(&self.scroll)
        .flex_1()
        .min_h_0();
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .when(!summary.marked.is_empty(), |rows| {
                rows.key_context(MARKED_CONTEXT)
                    .track_focus(focus::control(&self.marked_focus, self.preview.is_adding()))
                    .on_action(
                        cx.listener(|sheet, _: &PreviousMarked, _, cx| {
                            sheet.move_marked(false, cx)
                        }),
                    )
                    .on_action(
                        cx.listener(|sheet, _: &NextMarked, _, cx| sheet.move_marked(true, cx)),
                    )
                    .on_action(cx.listener(|sheet, _: &ToggleLeftOut, window, cx| {
                        sheet.toggle_left_out(sheet.preview.marked_at(), window, cx);
                        sheet.scroll_to_marked();
                    }))
            })
            .child(list)
            .into_any_element()
    }

    fn render_footer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let summary = self.preview.summary();
        let nothing_new = self.preview.nothing_new();
        let all_left_out = summary.is_some_and(Summary::all_left_out);
        let broken = matches!(self.file, File::Broken(_));
        let (note, note_colour): (SharedString, _) = match self.preview.add_failure() {
            Some(failure) => (failure.clone(), theme::COLOR_BROKEN),
            None if broken => ("Nothing was added.".into(), theme::COLOR_MUTED),
            None if nothing_new => ("Nothing new in this file".into(), theme::COLOR_MUTED),
            None if all_left_out => (
                "Every new row has been left out.".into(),
                theme::COLOR_MUTED,
            ),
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
        let add_label = summary.map_or_else(|| "Add rows".to_owned(), Summary::add_label);

        footer()
            .child(div().flex_1().min_w_0().text_color(note_colour).child(note))
            .when(!broken, |footer| {
                footer.child(
                    Button::quiet("import-back", "Columns", &self.back_focus)
                        .disabled(self.preview.is_adding())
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
                .disabled(self.preview.is_adding())
                .on_press(move |window, cx| cancel(&(), window, cx)),
            )
            .when(shows_add, |footer| {
                footer.child(
                    Button::primary("import-add", add_label, &self.add_focus)
                        .large()
                        .key(PROCEED_KEY)
                        .disabled(!self.preview.can_add())
                        .on_press(move |window, cx| add(&(), window, cx)),
                )
            })
    }
}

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

fn labelled(text: &'static str, control: impl IntoElement) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .gap(theme::SPACING_1_5)
        .child(div().text_color(theme::COLOR_MUTED).child(text))
        .child(control)
}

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

fn list_row(row: &Row, last_problem: bool, link: Option<Stateful<Div>>) -> Div {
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
            ..
        } => {
            let left_out = *possible_duplicate == Some(Mark::LeftOut);
            let ink = if left_out {
                theme::COLOR_FAINT
            } else {
                theme::COLOR_INK
            };
            line()
                .border_color(theme::COLOR_HAIRLINE_SOFT)
                .text_size(theme::TEXT_LABEL)
                .child(
                    lead(date.clone()).when(left_out, |date| date.text_color(theme::COLOR_FAINT)),
                )
                .child(truncated(payee.clone()).text_color(ink))
                .children(possible_duplicate.map(|mark| {
                    let (text, colour) = match mark {
                        Mark::Kept => ("May be a duplicate", theme::COLOR_ATTENTION),
                        Mark::LeftOut => ("Left out", theme::COLOR_FAINT),
                    };
                    div()
                        .w(theme::CONTAINER_COLUMN_CATEGORY)
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_between()
                        .whitespace_nowrap()
                        .child(div().text_color(colour).child(text))
                        .children(link)
                }))
                .child(amount(money.clone(), ink))
        }
        Row::SkippedHead(text) => group_head(text.clone()),
        Row::Skipped {
            date,
            payee,
            amount: money,
            repeats,
        } => line()
            .border_color(theme::COLOR_HAIRLINE_SOFT)
            .text_size(theme::TEXT_LABEL)
            .child(lead(date.clone()))
            .child(truncated(payee.clone()).text_color(theme::COLOR_MUTED))
            .children(repeats.clone().map(|text| {
                div()
                    .min_w(theme::CONTAINER_COLUMN_CATEGORY)
                    .flex_none()
                    .whitespace_nowrap()
                    .text_color(theme::COLOR_FAINT)
                    .child(text)
            }))
            .child(amount(money.clone(), theme::COLOR_MUTED)),
        Row::NewHead { text, .. } => group_head(text.clone()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(target_os = "linux")]
    use crate::places::ledger::date_label;

    #[test]
    fn every_key_binding_parses() {
        assert_eq!(key_bindings().len(), 8);
    }

    #[cfg(target_os = "linux")]
    fn width(text: String, size: Pixels, cx: &App) -> Pixels {
        let mut font = gpui::font(theme::FONT_SANS);
        font.weight = theme::FONT_WEIGHT_REGULAR;
        font.features = theme::font_features();
        let run = gpui::TextRun {
            len: text.len(),
            font,
            color: theme::COLOR_MUTED.into(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        gpui::WindowTextSystem::new(cx.text_system().clone())
            .shape_line(text.into(), size, &[run], None)
            .width()
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_date_with_its_year_and_a_long_line_number_fit_the_first_column() {
        crate::tests::in_a_window(async |_, cx| {
            cx.update(|cx| {
                theme::load_fonts(cx).unwrap();
                for month in 1..=12 {
                    let date = stacktite_core::Date::new(2025, month, 28).unwrap();
                    let label = date_label(date, 2026);
                    let width = width(label.clone(), theme::TEXT_LABEL, cx);
                    assert!(width <= LEAD_COLUMN, "{label} is {width} wide");
                }
                let width = width("Line 99999".to_owned(), theme::TEXT_BODY, cx);
                assert!(width <= LEAD_COLUMN, "a line number is {width} wide");
            });
        });
    }
}
