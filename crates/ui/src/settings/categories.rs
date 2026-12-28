// https://app.paper.design/file/01M9KXSZTZJCSFPMXKHQN434RN/p-1-0/aMV6

mod delete_dialog;
mod model;
mod name_dialog;
mod rows;
mod rule_dialog;
#[cfg(all(test, target_os = "linux"))]
mod tests;

use gpui::{
    AnyView, App, Context, Entity, FocusHandle, Focusable, KeyBinding, ListAlignment, ListState,
    SharedString, Subscription, Window, actions, prelude::*, px,
};
use stacktite_core::Currency;
use stacktite_ledger::{CategoryId, Result, Revision, Rule, RuleId};

use crate::changes::{Changes, ChangesEvent, What};
use crate::dialog::{ConfirmDialog, ConfirmEvent};
use crate::input::{TextInput, TextInputEvent};
use crate::money;
use crate::places::accounts::form::{amount_placeholder, amount_prefix};
use crate::watch::{Freshness, LedgerWatch};
use delete_dialog::{DeleteDialog, DeleteDialogEvent};
use model::{Item, Shape, currency_typed, read_target, takes_a_target};
use name_dialog::{NameDialog, NameDialogEvent};
use rule_dialog::{RuleDialog, RuleDialogEvent};

const ROWS_CONTEXT: &str = "SettingsRows";
const TARGET_CONTEXT: &str = "SettingsTarget";
const IN_ROWS: &str = "SettingsRows && !TextInput";

const OVERDRAW: gpui::Pixels = px(400.);

actions!(
    settings_categories,
    [
        RowAbove,
        RowBelow,
        EditRow,
        EditTarget,
        DeleteRow,
        PutTargetBack
    ]
);

pub fn bind_keys(cx: &mut App) {
    let rows = Some(IN_ROWS);
    cx.bind_keys([
        KeyBinding::new("j", RowBelow, rows),
        KeyBinding::new("k", RowAbove, rows),
        KeyBinding::new("down", RowBelow, rows),
        KeyBinding::new("up", RowAbove, rows),
        KeyBinding::new("enter", EditRow, rows),
        KeyBinding::new("t", EditTarget, rows),
        KeyBinding::new("backspace", DeleteRow, rows),
        KeyBinding::new("delete", DeleteRow, rows),
        KeyBinding::new("escape", PutTargetBack, Some(TARGET_CONTEXT)),
    ]);
}

enum Load {
    Loading,
    Loaded(Shape),
    Failed(SharedString),
}

struct TargetEditor {
    category: CategoryId,
    shown_in: Currency,
    input: Entity<TextInput>,
    error: Option<SharedString>,
    _events: Subscription,
}

enum Edit {
    Name(Entity<NameDialog>),
    Rule(Entity<RuleDialog>),
}

enum Delete {
    Category(Entity<DeleteDialog>),
    Rule(RuleId, Entity<ConfirmDialog>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum At {
    Category(CategoryId),
    Rule(RuleId),
}

pub(super) struct CategoriesPage {
    watch: Entity<LedgerWatch>,
    changes: Entity<Changes>,
    freshness: Freshness,
    load: Load,
    items: Vec<Item>,
    list: ListState,
    category_at: Option<CategoryId>,
    rule_at: Option<RuleId>,
    arriving: Option<CategoryId>,
    counting: Option<CategoryId>,
    target: Option<TargetEditor>,
    edit: Option<Edit>,
    delete: Option<Delete>,
    problem: Option<SharedString>,
    categories_focus: FocusHandle,
    rules_focus: FocusHandle,
    new_focus: FocusHandle,
    undo_focus: FocusHandle,
    _subscriptions: [Subscription; 3],
}

impl CategoriesPage {
    pub(super) fn new(
        watch: Entity<LedgerWatch>,
        changes: Entity<Changes>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        changes.update(cx, |changes, cx| changes.clear_problem(cx));
        let subscriptions = [
            cx.observe_in(&watch, window, |page: &mut Self, watch, window, cx| {
                if let Some(latest) = watch.read(cx).revision()
                    && page.freshness.changed(latest)
                {
                    page.read(window, cx);
                }
            }),
            cx.observe(&changes, |_, _, cx| cx.notify()),
            cx.subscribe_in(&changes, window, Self::changed),
        ];
        let mut page = CategoriesPage {
            watch,
            changes,
            freshness: Freshness::default(),
            load: Load::Loading,
            items: Vec::new(),
            list: ListState::new(0, ListAlignment::Top, OVERDRAW),
            category_at: None,
            rule_at: None,
            arriving: None,
            counting: None,
            target: None,
            edit: None,
            delete: None,
            problem: None,
            categories_focus: cx.focus_handle(),
            rules_focus: cx.focus_handle(),
            new_focus: cx.focus_handle(),
            undo_focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        };
        if page.freshness.start() {
            page.read(window, cx);
        }
        page
    }

    pub(super) fn start(&self) -> FocusHandle {
        self.categories_focus.clone()
    }

    pub(super) fn dialog(&self) -> Option<AnyView> {
        let delete = self.delete.as_ref().map(|delete| match delete {
            Delete::Category(dialog) => AnyView::from(dialog.clone()),
            Delete::Rule(_, dialog) => dialog.clone().into(),
        });
        delete.or_else(|| {
            self.edit.as_ref().map(|edit| match edit {
                Edit::Name(dialog) => AnyView::from(dialog.clone()),
                Edit::Rule(dialog) => dialog.clone().into(),
            })
        })
    }

    pub(super) fn focus_order(&self, cx: &App) -> Vec<FocusHandle> {
        let mut order = vec![self.new_focus.clone()];
        if let Some(shape) = self.shape() {
            if !shape.categories.is_empty() {
                order.push(self.categories_focus.clone());
            }
            if !shape.rules.is_empty() {
                order.push(self.rules_focus.clone());
            }
        }
        if self.changes.read(cx).last_rule_change().is_some() {
            order.push(self.undo_focus.clone());
        }
        order
    }

    pub(super) fn show_focused(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.new_focus.is_focused(window) {
            self.list.scroll_to_reveal_item(0);
        } else if let Some(at) = self.at(window) {
            self.reveal(at);
        }
        cx.notify();
    }

    fn shape(&self) -> Option<&Shape> {
        match &self.load {
            Load::Loaded(shape) => Some(shape),
            Load::Loading | Load::Failed(_) => None,
        }
    }

    fn category_ids(&self) -> Vec<CategoryId> {
        let rows = self.shape().into_iter().flat_map(|shape| &shape.categories);
        rows.map(|row| row.stored.id).collect()
    }

    fn rule_ids(&self) -> Vec<RuleId> {
        let rows = self.shape().into_iter().flat_map(|shape| &shape.rules);
        rows.map(|rule| rule.id).collect()
    }

    fn category_at(&self) -> Option<CategoryId> {
        self.category_at
            .or_else(|| self.category_ids().first().copied())
    }

    fn rule_at(&self) -> Option<RuleId> {
        self.rule_at.or_else(|| self.rule_ids().first().copied())
    }

    fn at(&self, window: &Window) -> Option<At> {
        if self.rules_focus.is_focused(window) {
            self.rule_at().map(At::Rule)
        } else if self.categories_focus.is_focused(window) {
            self.category_at().map(At::Category)
        } else {
            self.target
                .as_ref()
                .map(|target| At::Category(target.category))
        }
    }

    fn index_of(&self, at: At) -> Option<usize> {
        let wanted = match at {
            At::Category(id) => Item::Category(id),
            At::Rule(id) => Item::Rule(id),
        };
        self.items.iter().position(|item| *item == wanted)
    }

    fn reveal(&self, at: At) {
        if let Some(index) = self.index_of(at) {
            let head = matches!(
                self.items.get(index.wrapping_sub(1)),
                Some(Item::CategoriesHead | Item::RulesHead)
            );
            self.list.scroll_to_reveal_item(index);
            if head {
                self.list.scroll_to_reveal_item(index - 1);
            }
        }
    }

    fn read(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ledger = self.watch.read(cx).ledger().clone();
        cx.spawn_in(window, async move |this, cx| {
            let (before, result) = cx
                .background_spawn(async move { (ledger.revision().ok(), Shape::read(&ledger)) })
                .await;
            this.update_in(cx, |page, window, cx| {
                let read_at = match &result {
                    Ok((revision, _)) => Some(*revision),
                    Err(_) => before,
                };
                let again = page.freshness.loaded(read_at);
                page.loaded(result, window, cx);
                if again {
                    page.read(window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn loaded(
        &mut self,
        result: Result<(Revision, Shape)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let shape = match result {
            Ok((_, shape)) => shape,
            Err(error) => {
                self.load = Load::Failed(
                    format!("Stacktite couldn\u{2019}t read your categories and rules: {error}.")
                        .into(),
                );
                return cx.notify();
            }
        };
        let (categories, rules) = (self.category_ids(), self.rule_ids());
        let items = shape.items();
        if let Some((old, new)) = model::changed(&self.items, &items) {
            self.list.splice(old, new);
        }
        self.items = items;
        self.load = Load::Loaded(shape);
        self.category_at = model::stay_or_move(self.category_at, &categories, &self.category_ids());
        self.rule_at = model::stay_or_move(self.rule_at, &rules, &self.rule_ids());
        if let Some(id) = self.arriving
            && self.index_of(At::Category(id)).is_some()
        {
            self.arriving = None;
            self.category_at = Some(id);
            self.reveal(At::Category(id));
        }
        let editing = self.target.as_ref().map(|target| target.category);
        if editing.is_some_and(|id| !self.category_ids().contains(&id)) {
            self.put_target_back(window, cx);
        }
        if self.rules_focus.is_focused(window) && self.rule_ids().is_empty() {
            window.focus(&self.categories_focus, cx);
        }
        self.tell_dialogs(window, cx);
        cx.notify();
    }

    fn tell_dialogs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Load::Loaded(shape) = &self.load else {
            return;
        };
        match &self.edit {
            Some(Edit::Name(dialog)) => {
                dialog.update(cx, |dialog, cx| dialog.follow(shape, window, cx));
            }
            Some(Edit::Rule(dialog)) => {
                dialog.update(cx, |dialog, cx| dialog.follow(shape, window, cx));
            }
            None => {}
        }
        match &self.delete {
            Some(Delete::Category(dialog)) => {
                dialog.update(cx, |dialog, cx| dialog.follow(shape, window, cx));
            }
            Some(Delete::Rule(id, confirm)) => match shape.rule(*id) {
                Some(rule) => {
                    let question = model::delete_rule_question(rule, shape);
                    confirm.update(cx, |confirm, cx| confirm.set_question(question, cx));
                }
                None if confirm.read(cx).is_busy() => {}
                None => self.close_dialogs(window, cx),
            },
            None => {}
        }
    }

    fn close_dialogs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let on_rules = matches!(self.edit, Some(Edit::Rule(_)))
            || matches!(self.delete, Some(Delete::Rule(..)));
        self.edit = None;
        self.delete = None;
        self.counting = None;
        let back = if on_rules && !self.rule_ids().is_empty() {
            &self.rules_focus
        } else {
            &self.categories_focus
        };
        window.focus(back, cx);
        cx.notify();
    }

    fn step(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.counting = None;
        if self.rules_focus.is_focused(window) {
            self.rule_at = model::step(&self.rule_ids(), self.rule_at(), forward);
        } else {
            let was = self.categories_focus.is_focused(window);
            let at = self.category_at().filter(|_| was);
            self.category_at = model::step(&self.category_ids(), at, forward);
            window.focus(&self.categories_focus, cx);
        }
        if let Some(at) = self.at(window) {
            self.reveal(at);
        }
        cx.notify();
    }

    fn put_at(&mut self, at: At) {
        self.counting = None;
        match at {
            At::Category(id) => self.category_at = Some(id),
            At::Rule(id) => self.rule_at = Some(id),
        }
    }

    fn point_to(&mut self, at: At, window: &mut Window, cx: &mut Context<Self>) {
        self.put_at(at);
        let focus = match at {
            At::Category(_) => &self.categories_focus,
            At::Rule(_) => &self.rules_focus,
        };
        window.focus(focus, cx);
        cx.notify();
    }

    fn edit_at(&mut self, at: At, window: &mut Window, cx: &mut Context<Self>) {
        if self.dialog().is_some() || !self.save_target(window, cx) {
            return;
        }
        self.put_at(at);
        match at {
            At::Category(id) => {
                let Some(row) = self.shape().and_then(|shape| shape.category(id)) else {
                    return;
                };
                let editing = Some((id, row.stored.category.name.clone()));
                self.open_name(editing, window, cx);
            }
            At::Rule(id) => self.edit_rule(id, window, cx),
        }
    }

    fn new_category(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.dialog().is_none() && self.save_target(window, cx) {
            self.open_name(None, window, cx);
        }
    }

    fn open_name(
        &mut self,
        editing: Option<(CategoryId, stacktite_core::CategoryName)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.counting = None;
        let is_new = editing.is_none();
        let watch = self.watch.clone();
        let dialog = cx.new(|cx| NameDialog::new(watch, editing, window, cx));
        cx.subscribe_in(
            &dialog,
            window,
            move |page, _, event, window, cx| match *event {
                NameDialogEvent::Cancelled => {
                    page.close_dialogs(window, cx);
                    if is_new {
                        window.focus(&page.new_focus, cx);
                    }
                }
                NameDialogEvent::Gone => page.close_dialogs(window, cx),
                NameDialogEvent::Saved(id) => {
                    page.close_dialogs(window, cx);
                    page.category_at = Some(id);
                    page.arriving = is_new.then_some(id);
                }
                NameDialogEvent::Delete(id) => page.ask_to_delete(At::Category(id), window, cx),
            },
        )
        .detach();
        self.edit = Some(Edit::Name(dialog));
        cx.notify();
    }

    fn edit_rule(&mut self, id: RuleId, window: &mut Window, cx: &mut Context<Self>) {
        let Some((shape, rule)) = self
            .shape()
            .and_then(|shape| Some((shape, shape.rule(id)?)))
        else {
            return;
        };
        let (watch, shape, rule) = (self.watch.clone(), shape.clone(), rule.clone());
        let dialog = cx.new(|cx| RuleDialog::new(watch, &rule, &shape, window, cx));
        cx.subscribe_in(
            &dialog,
            window,
            move |page, _, event, window, cx| match event {
                RuleDialogEvent::Cancelled | RuleDialogEvent::Gone => {
                    page.close_dialogs(window, cx)
                }
                RuleDialogEvent::Save { rule, set_earlier } => {
                    page.save_rule(id, rule.clone(), *set_earlier, cx)
                }
                RuleDialogEvent::Delete(id) => page.ask_to_delete(At::Rule(*id), window, cx),
            },
        )
        .detach();
        self.edit = Some(Edit::Rule(dialog));
        cx.notify();
    }

    fn save_rule(&mut self, id: RuleId, rule: Rule, set_earlier: bool, cx: &mut Context<Self>) {
        let words = SharedString::from(rule.words.as_str().to_owned());
        self.changes.update(cx, |changes, cx| {
            changes.change_rule(
                words,
                What::RuleEdited,
                move |ledger| ledger.edit_rule(id, &rule, set_earlier),
                cx,
            )
        });
    }

    fn ask_to_delete(&mut self, at: At, window: &mut Window, cx: &mut Context<Self>) {
        if self.delete.is_some() || !self.save_target(window, cx) {
            return;
        }
        self.put_at(at);
        match at {
            At::Category(id) => self.count_and_ask(id, window, cx),
            At::Rule(id) => self.ask_to_delete_rule(id, window, cx),
        }
    }

    fn count_and_ask(&mut self, id: CategoryId, window: &mut Window, cx: &mut Context<Self>) {
        self.counting = Some(id);
        let ledger = self.watch.read(cx).ledger().clone();
        cx.spawn_in(window, async move |this, cx| {
            let counted = cx
                .background_spawn(async move { ledger.category_use(id) })
                .await;
            this.update_in(cx, |page, window, cx| {
                if page.counting != Some(id) || page.delete.is_some() {
                    return;
                }
                page.counting = None;
                let Some(shape) = page.shape().filter(|shape| shape.category(id).is_some()) else {
                    return;
                };
                match counted {
                    Ok((_, counted)) => {
                        let (watch, shape) = (page.watch.clone(), shape.clone());
                        let dialog =
                            cx.new(|cx| DeleteDialog::new(watch, id, counted, &shape, window, cx));
                        cx.subscribe_in(
                            &dialog,
                            window,
                            |page, _, event, window, cx| match event {
                                DeleteDialogEvent::Cancelled => page.keep(window, cx),
                                DeleteDialogEvent::Deleted => page.close_dialogs(window, cx),
                            },
                        )
                        .detach();
                        page.delete = Some(Delete::Category(dialog));
                    }
                    Err(error) => {
                        page.close_dialogs(window, cx);
                        page.problem = Some(
                            format!("Stacktite couldn\u{2019}t count what uses it: {error}.")
                                .into(),
                        );
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn ask_to_delete_rule(&mut self, id: RuleId, window: &mut Window, cx: &mut Context<Self>) {
        let Some((shape, rule)) = self
            .shape()
            .and_then(|shape| Some((shape, shape.rule(id)?)))
        else {
            return;
        };
        let question = model::delete_rule_question(rule, shape);
        let words = SharedString::from(rule.rule.words.as_str().to_owned());
        let confirm = cx
            .new(|cx| ConfirmDialog::new(question, "Delete rule", "Deleting\u{2026}", window, cx));
        cx.subscribe_in(
            &confirm,
            window,
            move |page, _, event, window, cx| match event {
                ConfirmEvent::Cancelled => page.keep(window, cx),
                ConfirmEvent::Confirmed => page.changes.update(cx, |changes, cx| {
                    changes.change_rule(
                        words.clone(),
                        What::RuleDeleted,
                        move |ledger| ledger.delete_rule(id),
                        cx,
                    )
                }),
            },
        )
        .detach();
        self.delete = Some(Delete::Rule(id, confirm));
        cx.notify();
    }

    fn keep(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let was = self.delete.take();
        match &self.edit {
            Some(Edit::Name(dialog)) => {
                dialog.update(cx, |dialog, cx| dialog.focus_delete(window, cx));
            }
            Some(Edit::Rule(dialog)) => {
                dialog.update(cx, |dialog, cx| dialog.focus_delete(window, cx));
            }
            None => {
                let back = match was {
                    Some(Delete::Rule(..)) => &self.rules_focus,
                    _ => &self.categories_focus,
                };
                window.focus(back, cx);
            }
        }
        cx.notify();
    }

    fn changed(
        &mut self,
        changes: &Entity<Changes>,
        event: &ChangesEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            ChangesEvent::Made(_, What::RuleEdited | What::RuleDeleted) => {
                self.close_dialogs(window, cx)
            }
            ChangesEvent::NotMade(_, What::RuleEdited | What::RuleDeleted) => {
                let problem = changes.read(cx).problem().cloned().unwrap_or_default();
                let shown_there = match (&self.delete, &self.edit) {
                    (Some(Delete::Rule(_, confirm)), _) => {
                        confirm.update(cx, |confirm, cx| {
                            confirm.ask_again(problem, window, cx);
                        });
                        true
                    }
                    (None, Some(Edit::Rule(dialog))) => {
                        dialog.update(cx, |dialog, cx| dialog.failed(problem, cx));
                        true
                    }
                    _ => false,
                };
                if shown_there {
                    changes.update(cx, |changes, cx| changes.clear_problem(cx));
                }
            }
            _ => {}
        }
    }

    fn undo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.changes.read(cx).last_rule_change().is_none() {
            return;
        }
        self.problem = None;
        if self.undo_focus.is_focused(window) {
            let back = if self.rule_ids().is_empty() {
                &self.categories_focus
            } else {
                &self.rules_focus
            };
            window.focus(back, cx);
        }
        self.changes.update(cx, |changes, cx| changes.undo(cx));
    }

    fn edit_target(&mut self, id: CategoryId, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .target
            .as_ref()
            .is_some_and(|target| target.category == id)
            || !self.save_target(window, cx)
        {
            return;
        }
        let Some((shape, row)) = self
            .shape()
            .and_then(|shape| Some((shape, shape.category(id)?)))
            .filter(|(_, row)| takes_a_target(row))
        else {
            return;
        };
        let shown_in = shape.target_currency(row);
        let text = row.stored.target.map_or_else(String::new, |target| {
            money::format_for_editing(target.amount())
        });
        let input = cx.new(|cx| {
            let input = TextInput::new(window, cx)
                .cell()
                .align_right()
                .with_placeholder(amount_placeholder(Some(shown_in)))
                .with_text(&text)
                .all_selected();
            match amount_prefix(shown_in.code()) {
                Some(prefix) => input.with_prefix(prefix),
                None => input,
            }
        });
        let events = cx.subscribe_in(&input, window, |page, input, event, window, cx| {
            let window_left =
                *event == TextInputEvent::Blurred && input.focus_handle(cx).is_focused(window);
            match event {
                TextInputEvent::Changed => page.target_typed(cx),
                TextInputEvent::Blurred if window_left => {}
                TextInputEvent::Submitted | TextInputEvent::Blurred => {
                    page.save_target(window, cx);
                }
            }
        });
        window.focus(&input.focus_handle(cx), cx);
        self.category_at = Some(id);
        self.problem = None;
        self.target = Some(TargetEditor {
            category: id,
            shown_in,
            input,
            error: None,
            _events: events,
        });
        self.remeasure(id);
        self.reveal(At::Category(id));
        cx.notify();
    }

    fn remeasure(&self, id: CategoryId) {
        if let Some(index) = self.index_of(At::Category(id)) {
            self.list.remeasure_items(index..index + 1);
        }
    }

    fn target_typed(&mut self, cx: &mut Context<Self>) {
        let Some(target) = &mut self.target else {
            return;
        };
        target.error = None;
        let shown_in = target.shown_in;
        let id = target.category;
        target.input.update(cx, |input, cx| {
            let own = currency_typed(input.text()).is_some();
            let prefix = amount_prefix(shown_in.code()).filter(|_| !own);
            input.set_prefix(prefix.map(SharedString::from), cx);
            input.set_invalid(false, cx);
        });
        self.remeasure(id);
        cx.notify();
    }

    fn save_target(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(target) = &mut self.target else {
            return true;
        };
        let id = target.category;
        let wanted = match read_target(target.input.read(cx).text(), target.shown_in) {
            Ok(wanted) => wanted,
            Err(why) => {
                target.error = Some(why);
                target
                    .input
                    .update(cx, |input, cx| input.set_invalid(true, cx));
                self.remeasure(id);
                cx.notify();
                return false;
            }
        };
        self.put_target_back(window, cx);
        let row = match &mut self.load {
            Load::Loaded(shape) => shape.categories.iter_mut().find(|row| row.stored.id == id),
            Load::Loading | Load::Failed(_) => None,
        };
        let Some(row) = row.filter(|row| row.stored.target != wanted) else {
            return true;
        };
        row.stored.target = wanted;
        let write = self.watch.update(cx, |watch, cx| {
            watch.write(move |ledger| ledger.set_category_target(id, wanted), cx)
        });
        cx.spawn_in(window, async move |this, cx| {
            let Err(error) = write.await else {
                return;
            };
            this.update_in(cx, |page, window, cx| {
                page.problem = Some(format!("The target wasn\u{2019}t saved: {error}.").into());
                if page.freshness.start() {
                    page.read(window, cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        true
    }

    fn put_target_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(target) = self.target.take() {
            if target.input.focus_handle(cx).is_focused(window) {
                window.focus(&self.categories_focus, cx);
            }
            self.remeasure(target.category);
            cx.notify();
        }
    }
}
