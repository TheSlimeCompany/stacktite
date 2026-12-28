mod count;
mod list;
mod model;
mod rows;
#[cfg(all(test, target_os = "linux"))]
mod tests;

use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, KeyBinding, ScrollStrategy,
    SharedString, Subscription, UniformListScrollHandle, Window, actions, prelude::*, px,
};
use stacktite_core::MonthRange;
use stacktite_ledger::{CategoryId, Change, Ledger, TransactionId};

use crate::category_combobox::{CategoryCombobox, CategoryComboboxEvent, Choice, FieldSize};
use crate::changes::{Changes, ChangesEvent, Deed, What};
use crate::focus;
use crate::import_sheet::model::Committed;
use crate::period::{AppPeriod, Shown};
use crate::places::Place;
use crate::places::ledger::editing::UndoLastChange;
use crate::rule_offer::RuleOffer;
use crate::theme;
use crate::transfer_menu::{Marking, Offer, TransferMenu, TransferMenuEvent};
use crate::watch::{Freshness, LedgerWatch};
pub use count::ReviewCount;
use list::{Entry, List};
use model::{Item, Key, Pair, Reading, Row, Scope};

pub const KEY_CONTEXT: &str = "ReviewSheet";
const ROWS_CONTEXT: &str = "ReviewRows";

const IN_SHEET: &str = "ReviewSheet && !TextInput && !TransferMenu";
const IN_ROWS: &str = "ReviewRows && !TextInput && !TransferMenu";

const FIRST_READ: usize = 500;
const READ_AHEAD: usize = 100;

actions!(
    review,
    [Close, RowAbove, RowBelow, Go, MarkTransfer, Dismiss,]
);

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys(key_bindings(cfg!(target_os = "macos")));
}

fn key_bindings(macos: bool) -> Vec<KeyBinding> {
    let (sheet, rows) = (Some(IN_SHEET), Some(IN_ROWS));
    let undo = if macos { "cmd-z" } else { "ctrl-z" };
    vec![
        KeyBinding::new("escape", Close, Some(KEY_CONTEXT)),
        KeyBinding::new(undo, UndoLastChange, Some(KEY_CONTEXT)),
        KeyBinding::new("j", RowBelow, sheet),
        KeyBinding::new("k", RowAbove, sheet),
        KeyBinding::new("down", RowBelow, sheet),
        KeyBinding::new("up", RowAbove, sheet),
        KeyBinding::new("enter", Go, rows),
        KeyBinding::new("t", MarkTransfer, rows),
        KeyBinding::new("backspace", Dismiss, rows),
        KeyBinding::new("delete", Dismiss, rows),
    ]
}

fn wanted(period: &AppPeriod) -> Option<Scope> {
    let covered = period.months().map(|months| months.covered());
    match (period.shown()?, covered) {
        (Shown::Months(months), Some(covered)) => Some(Scope {
            period: (!period.is_all_time()).then_some(months),
            covered,
            widened: false,
        }),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewSheetEvent {
    Closed,
    ImportInstead,
}

enum Editor {
    Category(Entity<CategoryCombobox>),
    Transfer(Entity<TransferMenu>),
}

struct Editing {
    row: TransactionId,
    editor: Editor,
    _events: Subscription,
}

struct Shape {
    scope: Scope,
    read: usize,
    unread: usize,
    earlier: usize,
    later: usize,
    last_import: Option<SharedString>,
    choices: Vec<Choice<CategoryId>>,
    accounts: Vec<(stacktite_ledger::AccountId, SharedString)>,
}

enum Load {
    Loading,
    NoTransactions,
    Loaded(Box<Shape>),
    Failed(SharedString),
}

pub struct ReviewSheet {
    watch: Entity<LedgerWatch>,
    period: Entity<AppPeriod>,
    changes: Entity<Changes>,
    offer: Entity<RuleOffer>,
    behind: Place,
    added: Option<usize>,
    imported: Option<MonthRange>,
    chose_to_widen: Option<bool>,
    most: usize,
    load: Load,
    list: List<Item>,
    loads: u64,
    freshness: Freshness,
    returning: Option<(Vec<TransactionId>, u64)>,
    editing: Option<Editing>,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
    rows_focus: FocusHandle,
    widen_focus: FocusHandle,
    done_focus: FocusHandle,
    undo_focus: FocusHandle,
    close_focus: FocusHandle,
    _subscriptions: [Subscription; 6],
}

impl EventEmitter<ReviewSheetEvent> for ReviewSheet {}

impl ReviewSheet {
    pub fn new(
        watch: Entity<LedgerWatch>,
        period: Entity<AppPeriod>,
        offer: Entity<RuleOffer>,
        behind: Place,
        import: Option<Committed>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let changes = offer.read(cx).changes().clone();
        changes.update(cx, |changes, cx| changes.clear_problem(cx));
        let subscriptions = [
            cx.observe_in(&watch, window, |sheet: &mut Self, watch, window, cx| {
                if let Some(latest) = watch.read(cx).revision()
                    && sheet.freshness.changed(latest)
                {
                    sheet.load(window, cx);
                }
            }),
            cx.observe_in(&period, window, |sheet: &mut Self, _, window, cx| {
                sheet.load_unless_loading(window, cx);
            }),
            cx.observe_in(&changes, window, |sheet: &mut Self, _, window, cx| {
                sheet.settle_focus(window, cx);
                cx.notify();
            }),
            cx.subscribe_in(&changes, window, Self::changed),
            cx.observe_in(&offer, window, |sheet: &mut Self, _, window, cx| {
                sheet.settle_focus(window, cx);
                cx.notify();
            }),
            cx.subscribe_in(&offer, window, |sheet: &mut Self, _, _, window, cx| {
                sheet.focus_rows(window, cx);
                sheet.settle_focus(window, cx);
            }),
        ];
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let mut sheet = ReviewSheet {
            watch,
            period,
            changes,
            offer,
            behind,
            added: import.map(|import| import.added),
            imported: import.and_then(|import| import.months),
            chose_to_widen: None,
            most: FIRST_READ,
            load: Load::Loading,
            list: List::default(),
            loads: 0,
            freshness: Freshness::default(),
            returning: None,
            editing: None,
            scroll: UniformListScrollHandle::new(),
            focus,
            rows_focus: cx.focus_handle(),
            widen_focus: cx.focus_handle(),
            done_focus: cx.focus_handle(),
            undo_focus: cx.focus_handle(),
            close_focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        };
        sheet.load_unless_loading(window, cx);
        sheet
    }

    fn wanted(&self, cx: &App) -> Option<Scope> {
        wanted(self.period.read(cx)).map(|scope| Scope {
            widened: scope.period.is_some_and(|period| {
                self.chose_to_widen.unwrap_or_else(|| {
                    self.imported.is_some_and(|imported| {
                        !period.contains(imported.first()) || !period.contains(imported.last())
                    })
                })
            }),
            ..scope
        })
    }

    fn load_unless_loading(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.freshness.start() {
            self.load(window, cx);
        }
    }

    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.loads += 1;
        let load = self.loads;
        let ledger = self.watch.read(cx).ledger().clone();
        let (asked, most) = (self.wanted(cx), self.most);
        cx.spawn_in(window, async move |this, cx| {
            let (before, result) = cx
                .background_spawn(async move {
                    let before = ledger.revision().ok();
                    let reading = asked.map(|scope| Reading::read(&ledger, scope, most));
                    (before, reading.transpose())
                })
                .await;
            this.update_in(cx, |sheet, window, cx| {
                let read_at = match &result {
                    Ok(Some(reading)) => Some(reading.revision),
                    Ok(None) | Err(_) => before,
                };
                let again = sheet.freshness.loaded(read_at);
                let current = sheet.wanted(cx) == asked;
                if current {
                    match result {
                        Ok(Some(reading)) => {
                            if let Some(scope) = asked {
                                sheet.show(scope, reading, load, most, cx);
                            }
                        }
                        Ok(None) => sheet.show_no_rows(cx),
                        Err(error) => sheet.show_failure(error.to_string().into()),
                    }
                    sheet.settle_focus(window, cx);
                    cx.notify();
                }
                if again || ((!current || sheet.most != most) && sheet.freshness.start()) {
                    sheet.load(window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn show_no_rows(&mut self, cx: &App) {
        let period = self.period.read(cx);
        let load = match (period.shown(), period.problem()) {
            (Some(_), _) => Load::NoTransactions,
            (None, Some(problem)) => Load::Failed(problem.clone()),
            (None, None) => Load::Loading,
        };
        self.show_no_list(load);
    }

    fn show_failure(&mut self, message: SharedString) {
        self.show_no_list(Load::Failed(message));
    }

    fn show_no_list(&mut self, load: Load) {
        self.load = load;
        self.list = List::default();
        self.editing = None;
    }

    pub(crate) fn focus_lost(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing.take().is_some() {
            self.list.let_go();
        }
        window.focus(&self.focus, cx);
        self.settle_focus(window, cx);
        cx.notify();
    }

    fn show(
        &mut self,
        scope: Scope,
        reading: Reading,
        load: u64,
        read: usize,
        cx: &mut Context<Self>,
    ) {
        if self.shape().is_none_or(|shape| shape.scope != scope) {
            let months_moved = self.shape().is_some_and(|shape| {
                shape.scope.period != scope.period || shape.scope.widened != scope.widened
            });
            if months_moved {
                self.editing = None;
                self.list = List::default();
                self.scroll.scroll_to_item_strict(0, ScrollStrategy::Top);
            }
        }
        let was = self.list.cursor_index();
        self.list.reload(reading.items, load);
        let returned = self.follow_returned(load);
        if !returned {
            self.keep_in_place(was);
        }
        self.load = Load::Loaded(Box::new(Shape {
            scope,
            read,
            unread: reading.unread,
            earlier: reading.earlier,
            later: reading.later,
            last_import: reading.last_import,
            choices: reading.categories.into_iter().map(Choice::from).collect(),
            accounts: reading.accounts,
        }));
        if let (Some(shape), Some(editing)) = (self.shape(), &self.editing)
            && let Editor::Category(combobox) = &editing.editor
        {
            let (combobox, choices) = (combobox.clone(), shape.choices.clone());
            combobox.update(cx, |combobox, cx| combobox.set_choices(choices, cx));
        }
    }

    fn follow_returned(&mut self, load: u64) -> bool {
        let Some((rows, since)) = self.returning.as_ref().filter(|_| self.editing.is_none()) else {
            return false;
        };
        let found = self
            .list
            .rows()
            .iter()
            .position(|item| item.key().touches(rows));
        if let Some(index) = found {
            self.list.move_to(self.list.rows()[index].key());
            self.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
            self.returning = None;
        } else if load > *since {
            self.returning = None;
        }
        found.is_some()
    }

    fn keep_in_place(&self, was: Option<usize>) {
        let (Some(was), Some(is)) = (was, self.list.cursor_index()) else {
            return;
        };
        let handle = self.scroll.0.borrow().base_handle.clone();
        let mut offset = handle.offset();
        let (top, height) = (-offset.y, handle.bounds().size.height);
        let row = theme::SPACING_REVIEW_ROW * was as f32;
        if was != is && row + theme::SPACING_REVIEW_ROW > top && row < top + height {
            offset.y -= theme::SPACING_REVIEW_ROW * (is as f32 - was as f32);
            offset.y = offset.y.min(px(0.));
            handle.set_offset(offset);
        }
    }

    fn shape(&self) -> Option<&Shape> {
        match &self.load {
            Load::Loaded(shape) => Some(shape),
            _ => None,
        }
    }

    fn count(&self) -> Option<usize> {
        self.shape().map(|shape| self.list.waiting() + shape.unread)
    }

    fn elsewhere(&self) -> Option<String> {
        let shape = self.shape()?;
        if shape.scope.widened {
            return Some("Every month is shown".to_owned());
        }
        model::left_elsewhere(shape.earlier, shape.later)
    }

    fn read_more(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(shape) = self.shape()
            && shape.unread > 0
            && shape.read == self.most
        {
            self.most *= 2;
            self.load_unless_loading(window, cx);
        }
    }

    fn widen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(scope) = self.wanted(cx) else {
            return;
        };
        self.chose_to_widen = Some(!scope.widened);
        self.most = FIRST_READ;
        self.focus_rows(window, cx);
        self.load_unless_loading(window, cx);
    }

    fn focus_rows(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.rows_focus, cx);
        cx.notify();
    }

    fn focus_order(&self, cx: &App) -> Vec<FocusHandle> {
        let mut order = Vec::new();
        let empty = self.list.rows().is_empty();
        if !empty {
            order.push(self.rows_focus.clone());
        } else if matches!(self.load, Load::Loaded(_) | Load::NoTransactions) {
            order.push(self.done_focus.clone());
        }
        if self.elsewhere().is_some() && self.shape().is_some_and(|shape| shape.unread == 0) {
            order.push(self.widen_focus.clone());
        }
        order.extend(self.offer.read(cx).focus_order(cx));
        if self.undoable(cx) {
            order.push(self.undo_focus.clone());
        }
        order.push(self.close_focus.clone());
        order
    }

    fn settle_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing.is_some() || matches!(self.load, Load::Loading) {
            return;
        }
        let order = self.focus_order(cx);
        if !order.iter().any(|handle| handle.is_focused(window)) {
            window.focus(&order[0], cx);
        }
    }

    fn move_focus(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let order = self.focus_order(cx);
        let current = order.iter().position(|handle| handle.is_focused(window));
        let handle = &order[focus::cycle(current, order.len(), forward)];
        if *handle == self.widen_focus {
            let end = self.list.rows().len();
            self.scroll.scroll_to_item(end, ScrollStrategy::Nearest);
        } else if *handle == self.rows_focus
            && let Some(index) = self.list.cursor_index()
        {
            self.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
        }
        window.focus(handle, cx);
        cx.notify();
    }

    fn step(&mut self, down: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(index) = self.list.step(down) {
            self.returning = None;
            self.clear_problem(cx);
            self.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
            self.focus_rows(window, cx);
        }
    }

    fn press_row(&mut self, key: Key, window: &mut Window, cx: &mut Context<Self>) {
        self.returning = None;
        self.list.move_to(key);
        self.clear_problem(cx);
        self.focus_rows(window, cx);
    }

    fn clear_problem(&self, cx: &mut Context<Self>) {
        self.changes
            .update(cx, |changes, cx| changes.clear_problem(cx));
    }

    fn is_typing(&self, window: &Window, cx: &App) -> bool {
        self.editing.is_some() || self.offer.read(cx).is_typing(window, cx)
    }

    fn undoable(&self, cx: &App) -> bool {
        self.added.is_none() && self.changes.read(cx).last().is_some()
    }

    fn undo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(editing) = &self.editing
            && let Editor::Category(combobox) = &editing.editor
        {
            let combobox = combobox.clone();
            if combobox.update(cx, |combobox, cx| combobox.clear_typed(window, cx)) {
                return;
            }
        }
        if !self.undoable(cx) {
            return;
        }
        self.stop_editing(window, cx);
        self.changes.update(cx, |changes, cx| changes.undo(cx));
    }

    fn stop_editing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing.take().is_some() {
            self.list.let_go();
            self.focus_rows(window, cx);
        }
    }

    fn changed(
        &mut self,
        _: &Entity<Changes>,
        event: &ChangesEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            ChangesEvent::Made(_, What::RuleMade(_)) => {
                self.added = None;
                self.offer.update(cx, |offer, cx| offer.forget_made(cx));
            }
            ChangesEvent::NotMade(_, What::RuleMade(_)) => {}
            ChangesEvent::Made(rows, _) => {
                self.list.written(|key| key.is_all_of(rows), self.loads);
            }
            ChangesEvent::NotMade(rows, _) => {
                self.list.come_back(|key| key.is_all_of(rows));
                self.returning = Some((rows.clone(), self.loads));
                self.load_unless_loading(window, cx);
            }
            ChangesEvent::Undone(rows) => {
                self.list.come_back(|key| key.is_all_of(rows));
                self.returning = Some((rows.clone(), self.loads));
            }
        }
    }

    fn go(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.list.at_cursor() {
            Some(Item::Row(row)) => self.edit_category(row.id, window, cx),
            Some(Item::Pair(pair)) => {
                let pair = pair.clone();
                self.accept(&pair, window, cx);
            }
            None => {}
        }
    }

    fn mark(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Item::Row(row)) = self.list.at_cursor() {
            self.edit_transfer(row.id, window, cx);
        }
    }

    fn dismiss_focused(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Item::Pair(pair)) = self.list.at_cursor() {
            let pair = pair.clone();
            self.dismiss(&pair, window, cx);
        }
    }

    fn accept(&mut self, pair: &Pair, window: &mut Window, cx: &mut Context<Self>) {
        let (out, into) = (pair.money_out, pair.money_in);
        let deed = Deed {
            row: Some(pair.description.clone()),
            what: What::MarkedTransfer,
        };
        self.make(
            vec![out, into],
            deed,
            move |ledger, _| ledger.accept_suggested_transfer(out, into),
            cx,
        );
        let next = self.list.finish(Key::Pair(out, into), Vec::new());
        self.go_on(next, window, cx);
    }

    fn dismiss(&mut self, pair: &Pair, window: &mut Window, cx: &mut Context<Self>) {
        let (out, into) = (pair.money_out, pair.money_in);
        let deed = Deed {
            row: Some(pair.description.clone()),
            what: What::NotTransfer,
        };
        self.make(
            vec![out, into],
            deed,
            move |ledger, _| ledger.dismiss_suggested_transfer(out, into),
            cx,
        );
        let sides = pair.if_dismissed.iter().cloned().map(Item::Row).collect();
        let next = self.list.finish(Key::Pair(out, into), sides);
        self.go_on(next, window, cx);
    }

    fn go_on(&mut self, next: Option<Key>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(index) = self.list.cursor_index() {
            self.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
        }
        self.focus_rows(window, cx);
        match next {
            Some(Key::Row(row)) if window.last_input_was_keyboard() => {
                self.edit_category(row, window, cx);
            }
            _ => self.settle_focus(window, cx),
        }
    }

    fn row(&self, id: TransactionId) -> Option<&Row> {
        match self.list.get(Key::Row(id))? {
            Item::Row(row) => Some(row),
            Item::Pair(_) => None,
        }
    }

    fn edit_category(&mut self, id: TransactionId, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(_), Some(shape)) = (self.row(id), self.shape()) else {
            return;
        };
        let choices = shape.choices.clone();
        let combobox = cx.new(|cx| {
            let size = FieldSize::ReviewField;
            let mut combobox = CategoryCombobox::new(size, choices, None, window, cx);
            combobox.open(window, cx);
            combobox
        });
        let events = cx.subscribe_in(&combobox, window, Self::category_event);
        self.start_editing(id, Editor::Category(combobox), events, cx);
    }

    fn edit_transfer(&mut self, id: TransactionId, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(row), Some(shape)) = (self.row(id), self.shape()) else {
            return;
        };
        let accounts: Vec<_> = shape
            .accounts
            .iter()
            .filter(|(account, _)| *account != row.held_in)
            .cloned()
            .collect();
        let offer = Offer::new(Some(&accounts), row.direction, false, None);
        let menu = cx.new(|cx| TransferMenu::new(FieldSize::ReviewField, offer, window, cx));
        let events = cx.subscribe_in(&menu, window, Self::transfer_event);
        self.start_editing(id, Editor::Transfer(menu), events, cx);
    }

    fn start_editing(
        &mut self,
        row: TransactionId,
        editor: Editor,
        events: Subscription,
        cx: &mut Context<Self>,
    ) {
        self.returning = None;
        self.list.hold(Key::Row(row));
        if let Some(index) = self.list.cursor_index() {
            self.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
        }
        self.editing = Some(Editing {
            row,
            editor,
            _events: events,
        });
        cx.notify();
    }

    fn finish_editing(
        &mut self,
        still_here: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<TransactionId> {
        let editing = self.editing.take()?;
        if still_here {
            window.focus(&self.rows_focus, cx);
        }
        cx.notify();
        Some(editing.row)
    }

    fn category_event(
        &mut self,
        combobox: &Entity<CategoryCombobox>,
        event: &CategoryComboboxEvent<CategoryId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let still_here = combobox.focus_handle(cx).is_focused(window);
        let Some(row) = self.finish_editing(still_here, window, cx) else {
            return;
        };
        match event {
            CategoryComboboxEvent::Chosen(category) => {
                let name = self.category_name(*category);
                let category = Some(*category);
                self.set(
                    row,
                    What::CategorySet(name),
                    move |ledger, rows| ledger.set_category(rows, category),
                    window,
                    cx,
                );
            }
            CategoryComboboxEvent::New(name) => {
                let name = name.clone();
                self.set(
                    row,
                    What::CategorySet(name.as_str().to_owned().into()),
                    move |ledger, rows| {
                        let (_, change) = ledger.set_new_category(rows, &name)?;
                        Ok(change)
                    },
                    window,
                    cx,
                );
            }
            CategoryComboboxEvent::Transfer => self.edit_transfer(row, window, cx),
            CategoryComboboxEvent::NextUncategorised => {
                let next = self
                    .list
                    .next_after(Key::Row(row), |item| matches!(item, Item::Row(_)));
                self.list.let_go();
                if let Some(Key::Row(next)) = next {
                    self.edit_category(next, window, cx);
                }
            }
            CategoryComboboxEvent::Cancelled => self.list.let_go(),
        }
    }

    fn transfer_event(
        &mut self,
        menu: &Entity<TransferMenu>,
        event: &TransferMenuEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let still_here = menu.focus_handle(cx).is_focused(window);
        let Some(row) = self.finish_editing(still_here, window, cx) else {
            return;
        };
        match *event {
            TransferMenuEvent::Chosen(Marking::As(account)) => self.set(
                row,
                What::MarkedTransfer,
                move |ledger, rows| ledger.mark_transfers(rows, account),
                window,
                cx,
            ),
            TransferMenuEvent::Chosen(Marking::Off) | TransferMenuEvent::Cancelled => {
                self.list.let_go();
            }
        }
    }

    fn category_name(&self, id: CategoryId) -> SharedString {
        self.shape()
            .and_then(|shape| shape.choices.iter().find(|choice| choice.id == id))
            .map(|choice| choice.category.name.as_str().to_owned().into())
            .unwrap_or_default()
    }

    fn set(
        &mut self,
        row: TransactionId,
        what: What,
        make: impl FnOnce(&Ledger, &[TransactionId]) -> stacktite_ledger::Result<Change>
        + Send
        + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let description = self.row(row).map(|row| row.description.clone());
        let deed = Deed {
            row: Some(description.unwrap_or_default()),
            what,
        };
        self.make(vec![row], deed, make, cx);
        let next = self.list.finish(Key::Row(row), Vec::new());
        self.go_on(next, window, cx);
    }

    fn make(
        &mut self,
        rows: Vec<TransactionId>,
        deed: Deed,
        make: impl FnOnce(&Ledger, &[TransactionId]) -> stacktite_ledger::Result<Change>
        + Send
        + 'static,
        cx: &mut Context<Self>,
    ) {
        self.added = None;
        self.returning = None;
        self.changes
            .update(cx, |changes, cx| changes.make(rows, deed, make, cx));
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        cx.emit(ReviewSheetEvent::Closed);
    }

    fn done(&mut self, cx: &mut Context<Self>) {
        cx.emit(match self.load {
            Load::NoTransactions => ReviewSheetEvent::ImportInstead,
            _ => ReviewSheetEvent::Closed,
        });
    }
}
