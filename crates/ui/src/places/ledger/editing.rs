use std::collections::HashSet;

use gpui::{
    AnyElement, App, Context, Div, Entity, Focusable, KeyBinding, MouseButton, MouseDownEvent,
    Pixels, ScrollStrategy, SharedString, Subscription, Window, actions, div, prelude::*, px,
};
use stacktite_ledger::{CategoryId, Change, Ledger, TransactionId};

use super::register::{Category, Register, Row};
use super::rows::{Standing, category_cell, ledger_row, select_box};
use super::selection::index_of;
use super::{LedgerView, Load};
use crate::category_combobox::{CategoryCombobox, CategoryComboboxEvent, Choice, FieldSize};
use crate::changes::{ChangesEvent, Deed, What};
use crate::focus;
use crate::places::NOT_TYPING;
use crate::theme;
use crate::transfer_menu::{Marking, Offer, TransferMenu, TransferMenuEvent};

pub const KEY_CONTEXT: &str = "LedgerRows";

const IN_ROWS: &str = "LedgerRows && !TextInput && !TransferMenu";

actions!(
    ledger_rows,
    [
        FocusRowAbove,
        FocusRowBelow,
        SelectRowAbove,
        SelectRowBelow,
        EditCategory,
        ClearCategory,
        MarkTransfer,
        ToggleSelected,
        StepBack,
        UndoLastChange,
    ]
);

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys(key_bindings(cfg!(target_os = "macos")));
}

fn key_bindings(macos: bool) -> Vec<KeyBinding> {
    let (rows, place) = (Some(IN_ROWS), Some(NOT_TYPING));
    let undo = if macos { "cmd-z" } else { "ctrl-z" };
    vec![
        KeyBinding::new("j", FocusRowBelow, place),
        KeyBinding::new("k", FocusRowAbove, place),
        KeyBinding::new(undo, UndoLastChange, place),
        KeyBinding::new("down", FocusRowBelow, rows),
        KeyBinding::new("up", FocusRowAbove, rows),
        KeyBinding::new("shift-j", SelectRowBelow, rows),
        KeyBinding::new("shift-k", SelectRowAbove, rows),
        KeyBinding::new("shift-down", SelectRowBelow, rows),
        KeyBinding::new("shift-up", SelectRowAbove, rows),
        KeyBinding::new("enter", EditCategory, rows),
        KeyBinding::new("backspace", ClearCategory, rows),
        KeyBinding::new("delete", ClearCategory, rows),
        KeyBinding::new("t", MarkTransfer, rows),
        KeyBinding::new("x", ToggleSelected, rows),
        KeyBinding::new("escape", StepBack, rows),
    ]
}

enum Editor {
    Category(Entity<CategoryCombobox>),
    Transfer(Entity<TransferMenu>),
}

pub(super) struct Editing {
    row: TransactionId,
    rows: Vec<TransactionId>,
    editor: Editor,
    _events: Subscription,
}

impl LedgerView {
    fn register(&self) -> Option<&Register> {
        match &self.load {
            Load::Loaded(register) => Some(register),
            _ => None,
        }
    }

    fn listed(&self) -> &[Row] {
        self.register().map_or(&[], |register| &register.rows)
    }

    fn row(&self, id: TransactionId) -> Option<&Row> {
        let rows = self.listed();
        rows.get(index_of(rows, id)?)
    }

    fn only(&self, ids: &[TransactionId], keep: impl Fn(&Row) -> bool) -> Vec<TransactionId> {
        let wanted: HashSet<_> = ids.iter().collect();
        self.listed()
            .iter()
            .filter(|row| wanted.contains(&row.id) && keep(row))
            .map(|row| row.id)
            .collect()
    }

    fn scrolled(&self) -> (Pixels, Pixels) {
        let handle = self.scroll.0.borrow().base_handle.clone();
        (-handle.offset().y, handle.bounds().size.height)
    }

    fn first_shown(&self) -> usize {
        let (top, _) = self.scrolled();
        (top / theme::SPACING_ROW).ceil().max(0.) as usize
    }

    fn is_shown(&self, index: usize) -> bool {
        let (top, height) = self.scrolled();
        let row = theme::SPACING_ROW * index as f32;
        row + theme::SPACING_ROW > top && row < top + height
    }

    pub(crate) fn focus_rows(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.rows_focus, cx);
        cx.notify();
    }

    pub(super) fn rows_focused(&mut self, cx: &mut Context<Self>) {
        if self.selection.index(self.listed()).is_none() {
            let first = self.first_shown();
            if let Some(row) = self.listed().get(first).map(|row| row.id) {
                self.selection.move_to(row);
                cx.notify();
            }
        }
    }

    pub(crate) fn step(&mut self, down: bool, window: &mut Window, cx: &mut Context<Self>) {
        let first = self.first_shown();
        let Load::Loaded(register) = &self.load else {
            return;
        };
        let reached = self.selection.step(&register.rows, down, first);
        self.reached(reached, window, cx);
    }

    fn stretch(&mut self, down: bool, window: &mut Window, cx: &mut Context<Self>) {
        let first = self.first_shown();
        let Load::Loaded(register) = &self.load else {
            return;
        };
        let reached = self.selection.stretch(&register.rows, down, first);
        self.reached(reached, window, cx);
    }

    fn reached(&mut self, index: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(index) = index {
            self.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
            self.focus_rows(window, cx);
        }
    }

    fn press_row(
        &mut self,
        id: TransactionId,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.modifiers.shift {
            self.stretch_to(id);
        } else {
            self.selection.move_to(id);
        }
        self.focus_rows(window, cx);
    }

    fn press_select_box(
        &mut self,
        id: TransactionId,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.modifiers.shift {
            self.stretch_to(id);
        } else {
            self.selection.toggle(id);
        }
        self.focus_rows(window, cx);
    }

    fn stretch_to(&mut self, id: TransactionId) {
        if let Load::Loaded(register) = &self.load
            && let Some(index) = index_of(&register.rows, id)
        {
            self.selection.stretch_to(&register.rows, index);
        }
    }

    fn toggle_selected(&mut self, cx: &mut Context<Self>) {
        if let Some(cursor) = self.selection.cursor() {
            self.selection.toggle(cursor);
            cx.notify();
        }
    }

    fn step_back(&mut self, cx: &mut Context<Self>) {
        let deselected = self.selection.deselect_all();
        self.changes
            .update(cx, |changes, cx| changes.clear_problem(cx));
        if deselected {
            cx.notify();
        }
    }

    fn row_to_edit(&mut self) -> Option<TransactionId> {
        let index = self.selection.row_to_edit(self.listed())?;
        self.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
        Some(self.listed()[index].id)
    }

    fn edit_focused(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(row) = self.row_to_edit() {
            self.edit(row, window, cx);
        }
    }

    fn mark_focused(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(row) = self.row_to_edit() {
            self.edit_transfer(row, window, cx);
        }
    }

    fn clear_focused(&mut self, cx: &mut Context<Self>) {
        if let Some(row) = self.row_to_edit() {
            let rows = self.selection.with(row);
            let rows = self.only(&rows, |row| row.category_id().is_some());
            self.make(
                rows,
                What::CategoryCleared,
                |ledger, rows| ledger.set_category(rows, None),
                cx,
            );
        }
    }

    fn edit(&mut self, id: TransactionId, window: &mut Window, cx: &mut Context<Self>) {
        match self.row(id) {
            Some(row) if row.transfer().is_some() => self.edit_transfer(id, window, cx),
            Some(_) => self.edit_category(id, window, cx),
            None => {}
        }
    }

    fn edit_category(&mut self, id: TransactionId, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(row), Some(register)) = (self.row(id), self.register()) else {
            return;
        };
        let current = row.category_id();
        let choices = choices(register);
        let combobox = cx.new(|cx| {
            let size = FieldSize::LedgerCell;
            let mut combobox = CategoryCombobox::new(size, choices, current, window, cx);
            combobox.open(window, cx);
            combobox
        });
        let events = cx.subscribe_in(&combobox, window, Self::category_event);
        self.start_editing(id, Editor::Category(combobox), events, cx);
    }

    fn edit_transfer(&mut self, id: TransactionId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(offer) = self.transfer_offer(id) else {
            return;
        };
        let menu = cx.new(|cx| TransferMenu::new(FieldSize::LedgerCell, offer, window, cx));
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
        self.selection.move_to(row);
        self.changes
            .update(cx, |changes, cx| changes.clear_problem(cx));
        self.editing = Some(Editing {
            row,
            rows: self.selection.with(row),
            editor,
            _events: events,
        });
        cx.notify();
    }

    fn transfer_offer(&self, id: TransactionId) -> Option<Offer> {
        let (row, register) = (self.row(id)?, self.register()?);
        let chosen = self.selection.with(id);
        let chosen: Vec<&Row> = self
            .only(&chosen, |_| true)
            .into_iter()
            .filter_map(|id| self.row(id))
            .collect();
        let markable: Vec<&&Row> = chosen.iter().filter(|row| !row.has_both_sides()).collect();
        let direction = markable
            .iter()
            .map(|row| row.direction)
            .reduce(|one, other| one.and(other))
            .unwrap_or(row.direction);
        let accounts: Vec<_> = register
            .accounts
            .iter()
            .filter(|(account, _)| markable.iter().all(|row| row.held_in != *account))
            .cloned()
            .collect();
        let current = row
            .transfer()
            .filter(|_| !row.has_both_sides())
            .map(|side| Marking::As(side.other_account));
        let offer = Offer::new(
            (!markable.is_empty()).then_some(&accounts[..]),
            direction,
            chosen.iter().any(|row| row.transfer().is_some()),
            current,
        );
        Some(match &row.category {
            Category::Transfer { label, .. } => offer.shown_as(label.clone()),
            Category::Uncategorised | Category::Named { .. } => offer,
        })
    }

    fn category_event(
        &mut self,
        combobox: &Entity<CategoryCombobox>,
        event: &CategoryComboboxEvent<CategoryId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let still_here = combobox.focus_handle(cx).is_focused(window);
        let Some(editing) = self.finish_editing(still_here, window, cx) else {
            return;
        };
        let rows = self.only(&editing.rows, |row| row.transfer().is_none());
        match event {
            CategoryComboboxEvent::Chosen(category) => {
                let name = self.category_name(*category);
                let category = Some(*category);
                self.make(
                    rows,
                    What::CategorySet(name),
                    move |ledger, rows| ledger.set_category(rows, category),
                    cx,
                );
            }
            CategoryComboboxEvent::New(name) => {
                let name = name.clone();
                self.make(
                    rows,
                    What::CategorySet(name.as_str().to_owned().into()),
                    move |ledger, rows| {
                        let (_, change) = ledger.set_new_category(rows, &name)?;
                        Ok(change)
                    },
                    cx,
                );
            }
            CategoryComboboxEvent::Transfer => self.edit_transfer(editing.row, window, cx),
            CategoryComboboxEvent::NextUncategorised => {
                self.edit_next_uncategorised(editing.row, window, cx);
            }
            CategoryComboboxEvent::Cancelled => {}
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
        let Some(editing) = self.finish_editing(still_here, window, cx) else {
            return;
        };
        match *event {
            TransferMenuEvent::Chosen(Marking::As(account)) => {
                let rows = self.only(&editing.rows, |row| !row.has_both_sides());
                self.make(
                    rows,
                    What::MarkedTransfer,
                    move |ledger, rows| ledger.mark_transfers(rows, account),
                    cx,
                );
            }
            TransferMenuEvent::Chosen(Marking::Off) => {
                let rows = self.only(&editing.rows, |row| row.transfer().is_some());
                self.make(
                    rows,
                    What::NotTransfer,
                    |ledger, rows| ledger.unmark_transfers(rows),
                    cx,
                );
            }
            TransferMenuEvent::Cancelled => {}
        }
    }

    fn finish_editing(
        &mut self,
        still_here: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Editing> {
        let editing = self.editing.take()?;
        if still_here {
            window.focus(&self.rows_focus, cx);
        }
        cx.notify();
        Some(editing)
    }

    fn make(
        &self,
        rows: Vec<TransactionId>,
        what: What,
        make: impl FnOnce(&Ledger, &[TransactionId]) -> stacktite_ledger::Result<Change>
        + Send
        + 'static,
        cx: &mut Context<Self>,
    ) {
        let row = match rows[..] {
            [only] => self.row(only).map(|row| row.description.clone()),
            _ => None,
        };
        self.changes.update(cx, |changes, cx| {
            changes.make(rows, Deed { row, what }, make, cx);
        });
    }

    fn category_name(&self, id: CategoryId) -> SharedString {
        self.register()
            .and_then(|register| register.categories.iter().find(|stored| stored.id == id))
            .map(|stored| stored.category.name.as_str().to_owned().into())
            .unwrap_or_default()
    }

    pub(crate) fn is_typing(&self, window: &Window, cx: &App) -> bool {
        self.editing.is_some() || self.header.search.focus_handle(cx).is_focused(window)
    }

    pub(crate) fn undo(&mut self, cx: &mut Context<Self>) {
        self.changes.update(cx, |changes, cx| changes.undo(cx));
    }

    pub(super) fn changed(&mut self, event: &ChangesEvent, cx: &mut Context<Self>) {
        match event {
            ChangesEvent::Made(_, What::RuleMade(_)) | ChangesEvent::NotMade(..) => {}
            ChangesEvent::Made(rows, _) => self.selection.deselect(rows),
            ChangesEvent::Undone(rows) => {
                let listed = self.only(rows, |_| true);
                let on_one = self
                    .selection
                    .cursor()
                    .is_some_and(|cursor| listed.contains(&cursor));
                if !on_one && let Some(&first) = listed.first() {
                    self.selection.move_to(first);
                }
                if let Some(index) = self
                    .selection
                    .index(self.listed())
                    .filter(|_| !listed.is_empty())
                {
                    self.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
                }
            }
        }
        cx.notify();
    }

    pub(super) fn edit_next_uncategorised(
        &mut self,
        after: TransactionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let rows = self.listed();
        let Some(from) = index_of(rows, after).map(|index| index + 1) else {
            return;
        };
        let next = rows[from..]
            .iter()
            .position(|row| row.category == Category::Uncategorised);
        if let Some(next) = next {
            let row = rows[from + next].id;
            self.scroll
                .scroll_to_item(from + next, ScrollStrategy::Nearest);
            self.edit_category(row, window, cx);
        } else if let Some(last) = rows.last().map(|row| row.id)
            && self.register().is_some_and(Register::wants_more)
        {
            self.seeking = Some(last);
            self.fetch_more(window, cx);
        }
    }

    pub(super) fn keep_seeking(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(after) = self.seeking.take()
            && self.rows_focus.is_focused(window)
        {
            self.edit_next_uncategorised(after, window, cx);
        }
    }

    pub(super) fn keep_place(&mut self, after: &Register) {
        let Load::Loaded(before) = &self.load else {
            return;
        };
        let was = self.selection.index(&before.rows);
        self.selection.reloaded(&before.rows, &after.rows);
        let is = self.selection.index(&after.rows);
        if let (Some(was), Some(is)) = (was, is)
            && was != is
            && self.is_shown(was)
        {
            let handle = self.scroll.0.borrow().base_handle.clone();
            let mut offset = handle.offset();
            offset.y -= theme::SPACING_ROW * (is as f32 - was as f32);
            offset.y = offset.y.min(px(0.));
            handle.set_offset(offset);
        }
    }

    pub(super) fn drop_editor(&mut self, cx: &mut Context<Self>) {
        let Some(editing) = self.editing.take() else {
            return;
        };
        let editor = match &editing.editor {
            Editor::Category(combobox) => combobox.focus_handle(cx),
            Editor::Transfer(menu) => menu.focus_handle(cx),
        };
        let (window, rows) = (self.window, self.rows_focus.clone());
        cx.defer(move |cx| {
            window
                .update(cx, |_, window, cx| {
                    if editor.is_focused(window) {
                        window.focus(&rows, cx);
                    }
                })
                .ok();
        });
    }

    pub(super) fn follow_edited_row(&mut self, cx: &mut Context<Self>) {
        let Some(editing) = &self.editing else {
            return;
        };
        let (Some(row), Some(register)) = (self.row(editing.row), self.register()) else {
            self.drop_editor(cx);
            return;
        };
        if let Editor::Category(combobox) = &editing.editor {
            let (choices, current) = (choices(register), row.category_id());
            combobox.clone().update(cx, |combobox, cx| {
                combobox.set_choices(choices, cx);
                combobox.set_current(current, cx);
            });
        }
    }

    pub(super) fn render_row(&self, row: &Row, focused: bool, cx: &Context<Self>) -> AnyElement {
        let id = row.id;
        let standing = Standing {
            focused: focused && self.selection.cursor() == Some(id),
            selected: self.selection.contains(id),
        };
        let select_box = select_box(standing.selected).on_mouse_down(
            MouseButton::Left,
            cx.listener(move |view, event, window, cx| {
                view.press_select_box(id, event, window, cx);
                window.prevent_default();
                cx.stop_propagation();
            }),
        );
        let category = match self.editing.as_ref().filter(|editing| editing.row == id) {
            Some(editing) => {
                let editor = match &editing.editor {
                    Editor::Category(combobox) => combobox.clone().into_any_element(),
                    Editor::Transfer(menu) => menu.clone().into_any_element(),
                };
                div()
                    .on_mouse_down(MouseButton::Left, |_, window, cx| {
                        window.prevent_default();
                        cx.stop_propagation();
                    })
                    .child(editor)
            }
            None => category_cell(&row.category).on_mouse_down(
                MouseButton::Left,
                cx.listener(move |view, _, window, cx| {
                    view.edit(id, window, cx);
                    window.prevent_default();
                    cx.stop_propagation();
                }),
            ),
        };
        ledger_row(row, standing, select_box, category)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |view, event, window, cx| {
                    view.press_row(id, event, window, cx);
                    window.prevent_default();
                }),
            )
            .into_any_element()
    }

    pub(super) fn takes_keys(&self, rows: Div, cx: &Context<Self>) -> Div {
        rows.key_context(KEY_CONTEXT)
            .track_focus(focus::control(&self.rows_focus, false))
            .on_action(cx.listener(|view, _: &FocusRowAbove, window, cx| {
                view.step(false, window, cx);
            }))
            .on_action(cx.listener(|view, _: &FocusRowBelow, window, cx| {
                view.step(true, window, cx);
            }))
            .on_action(cx.listener(|view, _: &SelectRowAbove, window, cx| {
                view.stretch(false, window, cx);
            }))
            .on_action(cx.listener(|view, _: &SelectRowBelow, window, cx| {
                view.stretch(true, window, cx);
            }))
            .on_action(cx.listener(|view, _: &EditCategory, window, cx| {
                view.edit_focused(window, cx);
            }))
            .on_action(cx.listener(|view, _: &ClearCategory, _, cx| view.clear_focused(cx)))
            .on_action(cx.listener(|view, _: &MarkTransfer, window, cx| {
                view.mark_focused(window, cx);
            }))
            .on_action(cx.listener(|view, _: &ToggleSelected, _, cx| view.toggle_selected(cx)))
            .on_action(cx.listener(|view, _: &StepBack, _, cx| view.step_back(cx)))
    }
}

fn choices(register: &Register) -> Vec<Choice<CategoryId>> {
    register
        .categories
        .iter()
        .cloned()
        .map(Choice::from)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_keys_know_the_contexts_they_must_leave_alone() {
        let typing = crate::input::KEY_CONTEXT;
        let menu = crate::transfer_menu::KEY_CONTEXT;
        assert_eq!(IN_ROWS, format!("{KEY_CONTEXT} && !{typing} && !{menu}"));
    }

    #[test]
    fn undo_uses_the_platform_modifier() {
        for (macos, key) in [(true, "cmd-z"), (false, "ctrl-z")] {
            let bindings = key_bindings(macos);
            let undo = bindings
                .iter()
                .find(|binding| binding.action().partial_eq(&UndoLastChange))
                .unwrap();
            let expected = KeyBinding::new(key, UndoLastChange, None);
            assert_eq!(
                undo.keystrokes()[0].inner().modifiers,
                expected.keystrokes()[0].inner().modifiers
            );
        }
    }
}
