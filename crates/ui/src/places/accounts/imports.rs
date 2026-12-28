// https://app.paper.design/file/01M9KXSZTZJCSFPMXKHQN434RN/p-1-0/aL7C

use std::ops::Range;

use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, FocusHandle, IntoElement, KeyBinding, Pixels,
    ScrollStrategy, SharedString, Subscription, UniformListScrollHandle, Window, actions, div,
    prelude::*, px, uniform_list,
};
use stacktite_ledger::{
    AccountId, AccountImports, Error as LedgerError, ImportId, ImportTime, SetCounts, StoredImport,
    UndoEffect,
};
use unicode_segmentation::UnicodeSegmentation;

use super::{accent_bar, error_line, next_row, status_line};
use crate::button::Button;
use crate::dialog::{self, ConfirmDialog, ConfirmEvent, Question};
use crate::empty_state::EmptyState;
use crate::focus;
use crate::icon::Icon;
use crate::money;
use crate::places::ledger::{current_year, date_label};
use crate::theme;
use crate::watch::{Freshness, LedgerWatch};
use crate::{FocusNext, FocusPrevious};

pub const LIST_KEY_CONTEXT: &str = "ImportList";

actions!(imports, [FocusImportAbove, FocusImportBelow, AskToUndo,]);

pub fn bind_keys(cx: &mut App) {
    let list = Some(LIST_KEY_CONTEXT);
    cx.bind_keys([
        KeyBinding::new("up", FocusImportAbove, list),
        KeyBinding::new("k", FocusImportAbove, list),
        KeyBinding::new("down", FocusImportBelow, list),
        KeyBinding::new("j", FocusImportBelow, list),
        KeyBinding::new("enter", AskToUndo, list),
        KeyBinding::new("space", AskToUndo, list),
    ]);
}

const EFFECT_CHANGED: &str = "The account changed while this was open, so nothing was undone. \
                              Check what goes above.";

const HEADS: Pixels = px(28.);
const COUNT_COLUMN: Pixels = px(56.);
const ACTION_COLUMN: Pixels = px(96.);
const LEAST_ROWS: usize = 4;
const NAME_IN_QUESTION: usize = 34;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportsEvent {
    Closed,
    Gone,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Row {
    id: ImportId,
    file_name: SharedString,
    when: SharedString,
    added: SharedString,
    skipped: SharedString,
    undo: UndoEffect,
}

impl Row {
    fn new(import: StoredImport, this_year: u16) -> Self {
        Row {
            id: import.id,
            file_name: on_one_line(&import.file_name).into(),
            when: when(import.imported_at, this_year).into(),
            added: number(import.added).into(),
            skipped: number(import.skipped).into(),
            undo: import.undo,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Listed {
    rows: Vec<Row>,
    older_transactions: usize,
}

impl Listed {
    fn new(imports: AccountImports, this_year: u16) -> Self {
        Listed {
            rows: imports
                .imports
                .into_iter()
                .map(|import| Row::new(import, this_year))
                .collect(),
            older_transactions: imports.transactions_without_import,
        }
    }

    fn row_after_change(&self, at: usize, was: &Listed) -> usize {
        was.rows
            .get(at)
            .and_then(|current| self.rows.iter().position(|row| row.id == current.id))
            .unwrap_or_else(|| at.min(self.rows.len().saturating_sub(1)))
    }
}

enum Load {
    Reading,
    Loaded(Listed),
    Failed(SharedString),
}

struct Confirming {
    import: ImportId,
    file_name: SharedString,
    effect: UndoEffect,
    dialog: Entity<ConfirmDialog>,
}

pub struct ImportsDialog {
    account: AccountId,
    watch: Entity<LedgerWatch>,
    freshness: Freshness,
    load: Load,
    current: usize,
    undoing: bool,
    notice: Option<SharedString>,
    confirming: Option<Confirming>,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
    list_focus: FocusHandle,
    close_focus: FocusHandle,
    _watch: Subscription,
}

impl EventEmitter<ImportsEvent> for ImportsDialog {}

impl ImportsDialog {
    pub fn new(
        account: AccountId,
        watch: Entity<LedgerWatch>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscription = cx.observe_in(&watch, window, |dialog, watch, window, cx| {
            if let Some(latest) = watch.read(cx).revision()
                && dialog.freshness.changed(latest)
            {
                dialog.load(window, cx);
            }
        });
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let mut dialog = ImportsDialog {
            account,
            watch,
            freshness: Freshness::default(),
            load: Load::Reading,
            current: 0,
            undoing: false,
            notice: None,
            confirming: None,
            scroll: UniformListScrollHandle::new(),
            focus,
            list_focus: cx.focus_handle(),
            close_focus: cx.focus_handle(),
            _watch: subscription,
        };
        dialog.reload(window, cx);
        dialog
    }

    fn rows(&self) -> &[Row] {
        match &self.load {
            Load::Loaded(listed) => &listed.rows,
            _ => &[],
        }
    }

    fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.freshness.start() {
            self.load(window, cx);
        }
    }

    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ledger = self.watch.read(cx).ledger().clone();
        let account = self.account;
        cx.spawn_in(window, async move |this, cx| {
            let (before, result) = cx
                .background_spawn(
                    async move { (ledger.revision().ok(), ledger.list_imports(account)) },
                )
                .await;
            this.update_in(cx, |dialog, window, cx| {
                let read_at = match &result {
                    Ok((revision, _)) => Some(*revision),
                    Err(_) => before,
                };
                let again = dialog.freshness.loaded(read_at);
                if !dialog.undoing {
                    dialog.imports_read(result.map(|(_, imports)| imports), window, cx);
                }
                if again {
                    dialog.load(window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn imports_read(
        &mut self,
        result: Result<AccountImports, LedgerError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match result {
            Ok(imports) => {
                self.show(Listed::new(imports, current_year()), window, cx);
                self.recheck_question(window, cx);
            }
            Err(LedgerError::UnknownAccount(_)) => cx.emit(ImportsEvent::Gone),
            Err(error) => {
                let message = format!(
                    "Stacktite couldn\u{2019}t read this account\u{2019}s imports: {error}. \
                     Nothing has changed."
                );
                match &self.confirming {
                    Some(confirming) => confirming.dialog.update(cx, |dialog, cx| {
                        dialog.ask_again(message, window, cx);
                    }),
                    None => {
                        let message =
                            format!("{message} Stacktite tries again when your data changes.");
                        self.load = Load::Failed(message.into());
                        self.settle_focus(window, cx);
                    }
                }
            }
        }
        cx.notify();
    }

    fn show(&mut self, listed: Listed, window: &mut Window, cx: &mut Context<Self>) {
        if let Load::Loaded(was) = &self.load {
            self.current = listed.row_after_change(self.current, was);
        }
        self.load = Load::Loaded(listed);
        self.settle_focus(window, cx);
    }

    fn settle_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.confirming.is_some() {
            return;
        }
        let lost_its_rows = self.list_focus.is_focused(window) && self.rows().is_empty();
        if self.focus.is_focused(window) || lost_its_rows {
            self.focus_list(window, cx);
        }
    }

    fn focus_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.rows().is_empty() {
            window.focus(&self.close_focus, cx);
        } else {
            window.focus(&self.list_focus, cx);
            self.scroll
                .scroll_to_item(self.current, ScrollStrategy::Nearest);
        }
    }

    fn recheck_question(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(confirming) = &self.confirming else {
            return;
        };
        let now = self
            .rows()
            .iter()
            .find(|row| row.id == confirming.import)
            .map(|row| row.undo);
        let Some(effect) = now else {
            self.undone_elsewhere(window, cx);
            return;
        };
        let moved = effect != confirming.effect;
        let question = question(&confirming.file_name, &effect);
        confirming.dialog.update(cx, |dialog, cx| {
            if moved || dialog.is_busy() {
                dialog.set_question(question, cx);
                dialog.ask_again(EFFECT_CHANGED, window, cx);
            }
        });
        if let Some(confirming) = &mut self.confirming {
            confirming.effect = effect;
        }
    }

    fn undone_elsewhere(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(confirming) = self.confirming.take() {
            let file_name = shortened(&confirming.file_name, NAME_IN_QUESTION);
            self.notice = Some(
                format!("\u{201c}{file_name}\u{201d} was already undone somewhere else.").into(),
            );
            self.focus_list(window, cx);
            cx.notify();
        }
    }

    fn step(&mut self, down: bool, cx: &mut Context<Self>) {
        self.current = next_row(self.current, down, self.rows().len());
        self.scroll
            .scroll_to_item(self.current, ScrollStrategy::Nearest);
        cx.notify();
    }

    fn ask_to_undo(&mut self, import: ImportId, window: &mut Window, cx: &mut Context<Self>) {
        let mut rows = self.rows().iter().enumerate();
        let Some((index, row)) = rows.find(|(_, row)| row.id == import && !row.undo.is_nothing())
        else {
            return;
        };
        let (file_name, effect) = (row.file_name.clone(), row.undo);
        self.current = index;
        self.notice = None;
        let question = question(&file_name, &effect);
        let dialog = cx.new(|cx| {
            ConfirmDialog::new(question, "Undo this import", "Undoing\u{2026}", window, cx)
        });
        cx.subscribe_in(
            &dialog,
            window,
            |imports, _dialog, event, window, cx| match event {
                ConfirmEvent::Confirmed => imports.undo(window, cx),
                ConfirmEvent::Cancelled => {
                    imports.confirming = None;
                    imports.focus_list(window, cx);
                    cx.notify();
                }
            },
        )
        .detach();
        self.confirming = Some(Confirming {
            import,
            file_name,
            effect,
            dialog,
        });
        cx.notify();
    }

    fn undo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(confirming) = self.confirming.as_ref().filter(|_| !self.undoing) else {
            return;
        };
        let (import, effect) = (confirming.import, confirming.effect);
        self.undoing = true;
        let write = self.watch.update(cx, |watch, cx| {
            watch.write(move |ledger| ledger.undo_import(import, &effect), cx)
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = write.await;
            this.update_in(cx, |dialog, window, cx| {
                dialog.undone(import, result, window, cx)
            })
            .ok();
        })
        .detach();
    }

    fn undone(
        &mut self,
        import: ImportId,
        result: Result<(), LedgerError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.undoing = false;
        match result {
            Ok(()) => {
                self.take_out(import);
                self.confirming = None;
                self.focus_list(window, cx);
            }
            Err(LedgerError::UnknownImport(_)) => {
                self.take_out(import);
                self.undone_elsewhere(window, cx);
            }
            Err(LedgerError::UndoEffectChanged) => {}
            Err(error) => {
                if let Some(confirming) = &self.confirming {
                    let message = format!(
                        "Stacktite couldn\u{2019}t undo the import, so nothing has changed: \
                         {error}."
                    );
                    confirming
                        .dialog
                        .update(cx, |dialog, cx| dialog.ask_again(message, window, cx));
                }
            }
        }
        self.reload(window, cx);
        cx.notify();
    }

    fn take_out(&mut self, import: ImportId) {
        if let Load::Loaded(listed) = &mut self.load {
            let was = listed.clone();
            listed.rows.retain(|row| row.id != import);
            self.current = listed.row_after_change(self.current, &was);
        }
    }

    fn move_focus(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let mut order = Vec::new();
        if !self.rows().is_empty() {
            order.push(self.list_focus.clone());
        }
        order.push(self.close_focus.clone());
        dialog::move_focus(&order, forward, window, cx);
        cx.notify();
    }

    fn render_rows(
        &mut self,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let focused = self.list_focus.is_focused(window) && window.last_input_was_keyboard();
        let current = focused.then_some(self.current);
        range
            .filter_map(|index| {
                let row = self.rows().get(index)?;
                let action = if row.undo.is_nothing() {
                    div()
                        .text_size(theme::TEXT_META)
                        .text_color(theme::COLOR_FAINT)
                        .child("Nothing to undo")
                        .into_any_element()
                } else {
                    let import = row.id;
                    div()
                        .id(SharedString::from(format!("undo-import-{import}")))
                        .cursor_pointer()
                        .text_color(theme::COLOR_ACCENT_TEXT)
                        .hover(|style| style.text_color(theme::COLOR_INK))
                        .on_click(cx.listener(move |dialog, _, window, cx| {
                            dialog.ask_to_undo(import, window, cx)
                        }))
                        .child("Undo\u{2026}")
                        .into_any_element()
                };
                Some(import_row(row, current == Some(index), action).into_any_element())
            })
            .collect()
    }

    fn render_list(&self, count: usize, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let rows = uniform_list(
            "import-list",
            count,
            cx.processor(|dialog, range, window, cx| dialog.render_rows(range, window, cx)),
        )
        .track_scroll(&self.scroll)
        .flex_1()
        .min_h_0();
        div()
            .h(theme::SPACING_ROW_CHECKLIST * count.max(LEAST_ROWS) as f32)
            .min_h_0()
            .flex()
            .flex_col()
            .when(count > 0, |list| {
                list.key_context(LIST_KEY_CONTEXT)
                    .track_focus(focus::control(&self.list_focus, false))
                    .on_action(
                        cx.listener(|dialog, _: &FocusImportAbove, _, cx| dialog.step(false, cx)),
                    )
                    .on_action(
                        cx.listener(|dialog, _: &FocusImportBelow, _, cx| dialog.step(true, cx)),
                    )
                    .on_action(cx.listener(|dialog, _: &AskToUndo, window, cx| {
                        if let Some(row) = dialog.rows().get(dialog.current) {
                            dialog.ask_to_undo(row.id, window, cx)
                        }
                    }))
            })
            .child(rows)
    }

    fn render_content(&self, cx: &mut Context<Self>) -> AnyElement {
        let count = match &self.load {
            Load::Reading => 0,
            Load::Failed(message) => {
                return without_rows()
                    .px(theme::SPACING_6)
                    .child(error_line(message.clone()))
                    .into_any_element();
            }
            Load::Loaded(listed) if listed.rows.is_empty() => {
                return without_rows()
                    .items_center()
                    .justify_center()
                    .child(nothing_listed(listed.older_transactions))
                    .into_any_element();
            }
            Load::Loaded(listed) => listed.rows.len(),
        };
        div()
            .min_h_0()
            .flex()
            .flex_col()
            .child(column_heads())
            .child(self.render_list(count, cx))
            .into_any_element()
    }
}

impl Render for ImportsDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(confirming) = &self.confirming {
            return confirming.dialog.clone().into_any_element();
        }
        let about = match &self.load {
            Load::Reading => true,
            Load::Failed(_) => false,
            Load::Loaded(listed) => !listed.rows.is_empty(),
        };
        let older = match &self.load {
            Load::Loaded(listed) if !listed.rows.is_empty() => listed.older_transactions,
            _ => 0,
        };
        let close = cx.listener(|_, _: &(), _window, cx| cx.emit(ImportsEvent::Closed));
        let panel =
            dialog::panel("imports-dialog", &self.focus)
                .w(theme::CONTAINER_LIST)
                .p_0()
                .overflow_hidden()
                .on_action(
                    cx.listener(|_, _: &dialog::Cancel, _window, cx| cx.emit(ImportsEvent::Closed)),
                )
                .on_action(cx.listener(|dialog, _: &FocusNext, window, cx| {
                    dialog.move_focus(true, window, cx)
                }))
                .on_action(cx.listener(|dialog, _: &FocusPrevious, window, cx| {
                    dialog.move_focus(false, window, cx)
                }))
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .flex_col()
                        .gap(theme::SPACING_1)
                        .pt(theme::SPACING_6)
                        .pb(theme::SPACING_3)
                        .px(theme::SPACING_6)
                        .child(dialog::title("Imports"))
                        .when(about, |head| {
                            head.child(
                                div()
                                    .text_size(theme::TEXT_LABEL)
                                    .line_height(theme::LEADING_BODY)
                                    .text_color(theme::COLOR_MUTED)
                                    .child("Undoing one removes the transactions it added."),
                            )
                        })
                        .children(self.notice.clone().map(|notice| {
                            div()
                                .pt(theme::SPACING_1)
                                .child(status_line(notice, theme::COLOR_ATTENTION))
                        })),
                )
                .child(self.render_content(cx))
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(theme::SPACING_4)
                        .py(theme::SPACING_4)
                        .px(theme::SPACING_6)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(theme::TEXT_META)
                                .line_height(theme::LEADING_LABEL)
                                .text_color(theme::COLOR_FAINT)
                                .when(older > 0, |note| note.child(older_transactions(older))),
                        )
                        .child(
                            Button::quiet("imports-close", "Close", &self.close_focus)
                                .on_surface()
                                .key("esc")
                                .on_press(move |window, cx| close(&(), window, cx)),
                        ),
                );
        dialog::over_window(panel, window).into_any_element()
    }
}

fn without_rows() -> gpui::Div {
    let subtitle = theme::SPACING_1 + theme::LEADING_BODY;
    div()
        .h(subtitle + HEADS + theme::SPACING_ROW_CHECKLIST * LEAST_ROWS as f32)
        .min_h_0()
        .flex()
        .flex_col()
}

fn nothing_listed(older: usize) -> EmptyState {
    if older == 0 {
        EmptyState::new(
            Icon::Import,
            "No imports yet",
            "Files you import into this account are listed here, so you can undo one.",
        )
    } else {
        EmptyState::new(
            Icon::Import,
            "No recorded imports",
            older_transactions(older),
        )
    }
}

fn older_transactions(count: usize) -> String {
    let (were, they) = if count == 1 {
        ("transaction was", "it")
    } else {
        ("transactions were", "they")
    };
    format!(
        "{} {were} added before Stacktite recorded its imports, so {they} can\u{2019}t be undone.",
        number(count)
    )
}

fn column_heads() -> impl IntoElement {
    let count = |label: &'static str| div().w(COUNT_COLUMN).flex_none().text_right().child(label);
    div()
        .h(HEADS)
        .flex_none()
        .flex()
        .items_center()
        .gap(theme::SPACING_4)
        .px(theme::SPACING_6)
        .border_b_1()
        .border_color(theme::COLOR_HAIRLINE)
        .text_size(theme::TEXT_META)
        .line_height(theme::LEADING_LABEL)
        .text_color(theme::COLOR_FAINT)
        .child(div().flex_1().min_w_0().child("File"))
        .child(count("Added"))
        .child(count("Skipped"))
        .child(div().w(ACTION_COLUMN).flex_none())
}

fn import_row(row: &Row, focused: bool, action: AnyElement) -> impl IntoElement {
    let count = |count: &SharedString| {
        div()
            .w(COUNT_COLUMN)
            .flex_none()
            .text_right()
            .child(count.clone())
    };
    div()
        .w_full()
        .h(theme::SPACING_ROW_CHECKLIST)
        .flex_none()
        .flex()
        .items_center()
        .gap(theme::SPACING_4)
        .px(theme::SPACING_6)
        .border_b_1()
        .border_color(theme::COLOR_HAIRLINE_SOFT)
        .text_size(theme::TEXT_LABEL)
        .line_height(theme::LEADING_LABEL)
        .when(focused, |row| {
            row.bg(theme::COLOR_SURFACE_HOVER)
                .shadow(vec![accent_bar()])
        })
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(theme::SPACING_0_5)
                .child(
                    div()
                        .truncate()
                        .text_ellipsis_middle()
                        .font_weight(theme::FONT_WEIGHT_MEDIUM)
                        .text_color(theme::COLOR_INK)
                        .child(row.file_name.clone()),
                )
                .child(
                    div()
                        .text_size(theme::TEXT_META)
                        .text_color(theme::COLOR_MUTED)
                        .child(row.when.clone()),
                ),
        )
        .child(count(&row.added).text_color(theme::COLOR_INK))
        .child(count(&row.skipped).text_color(theme::COLOR_MUTED))
        .child(
            div()
                .w(ACTION_COLUMN)
                .flex_none()
                .flex()
                .justify_end()
                .child(action),
        )
}

fn number(count: usize) -> String {
    money::group(&count.to_string())
}

fn when(at: ImportTime, this_year: u16) -> String {
    format!(
        "{}, {:02}:{:02}",
        date_label(at.on, this_year),
        at.hour,
        at.minute
    )
}

fn on_one_line(name: &str) -> String {
    name.replace(char::is_control, " ")
}

fn shortened(name: &str, longest: usize) -> String {
    let letters: Vec<&str> = name.graphemes(true).collect();
    if letters.len() <= longest {
        return name.to_owned();
    }
    let kept = longest - 1;
    let end = kept / 2;
    let start = kept - end;
    format!(
        "{}\u{2026}{}",
        letters[..start].concat(),
        letters[letters.len() - end..].concat()
    )
}

fn question(file_name: &str, effect: &UndoEffect) -> Question {
    let file_name = shortened(file_name, NAME_IN_QUESTION);
    Question {
        title: format!("Undo \u{201c}{file_name}\u{201d}?").into(),
        body: format!("{}\n{}", what_goes(effect), way_back(effect)).into(),
    }
}

fn what_goes(effect: &UndoEffect) -> String {
    let bank_ids = effect.bank_ids();
    let mut goes = Vec::new();
    match (effect.transactions(), effect.categories().all()) {
        (0, _) => {}
        (1, 0) => goes.push("This removes the 1 transaction it added.".to_owned()),
        (1, _) => goes.push("This removes the 1 transaction it added, with its category.".into()),
        (all, 0) => goes.push(format!(
            "This removes the {} transactions it added.",
            number(all)
        )),
        (all, categorised) => goes.push(format!(
            "This removes the {} transactions it added, {} with a category.",
            number(all),
            if all == categorised {
                "all".to_owned()
            } else {
                number(categorised)
            }
        )),
    }
    if effect.later_import_skipped_lines() {
        goes.push("That includes any a later import skipped as already here.".to_owned());
    }
    if let Some(transfers) = transfers_among(effect.transactions(), effect.transfers().all()) {
        goes.push(match (effect.transfers().all(), effect.other_sides()) {
            (_, 0) => format!("{transfers}."),
            (1, _) => {
                format!("{transfers}, and its other side in another account stays a transfer.")
            }
            (_, 1) => {
                format!("{transfers}, and 1 other side in another account stays a transfer.")
            }
            (_, sides) => format!(
                "{transfers}, and {} other sides in other accounts stay transfers.",
                number(sides)
            ),
        });
    }
    match (effect.transactions(), bank_ids) {
        (0, 0) => goes.push("Everything it added is already gone.".to_owned()),
        (_, 0) => {}
        (0, _) => goes.push(format!(
            "It added no transactions. This takes off the bank\u{2019}s id it saved on {} that {} \
             already here.",
            number(bank_ids),
            if bank_ids == 1 { "was" } else { "were" }
        )),
        _ => goes.push(format!(
            "It also takes off the bank\u{2019}s id it saved on {} {}.",
            number(bank_ids),
            if bank_ids == 1 { "other" } else { "others" }
        )),
    }
    goes.join(" ")
}

pub(super) fn transfers_among(transactions: usize, transfers: usize) -> Option<String> {
    match transfers {
        0 => None,
        _ if transactions == 1 => Some("The transaction is a transfer".to_owned()),
        all if all == transactions => Some("All of the transactions are transfers".to_owned()),
        1 => Some("1 of the transactions is a transfer".to_owned()),
        some => Some(format!(
            "{} of the transactions are transfers",
            number(some)
        )),
    }
}

fn way_back(effect: &UndoEffect) -> String {
    let files = if effect.later_import_skipped_lines() {
        "files"
    } else {
        "file"
    };
    let one = effect.transactions() == 1;
    let (categories, transfers) = (effect.categories(), effect.transfers());
    if let Some(set_again) = decided(categories.by_rules, transfers.by_rules) {
        let lost = lost(categories, transfers);
        if lost.is_empty() {
            return format!(
                "It can\u{2019}t be undone, except by importing the {files} again. Your rules then \
                 set {set_again} again."
            );
        }
        return format!(
            "It can\u{2019}t be undone. Importing the {files} again brings them back, and your \
             rules set {set_again} again, but not {}, unless a rule matches.",
            lost.join(" or ")
        );
    }
    let lost = match (categories.all() > 0, transfers.all() > 0, one) {
        (false, false, _) => {
            return format!("It can\u{2019}t be undone, except by importing the {files} again.");
        }
        (true, false, true) => "its category",
        (true, false, false) => "their categories",
        (false, true, true) => "its transfer mark",
        (false, true, false) => "their transfer marks",
        (true, true, _) => "their categories or transfer marks",
    };
    let them = if one { "it" } else { "them" };
    let unless = if effect.has_rules() {
        ", unless a rule matches"
    } else {
        ""
    };
    format!(
        "It can\u{2019}t be undone. Importing the {files} again brings {them} back, but without \
         {lost}{unless}."
    )
}

fn lost(categories: SetCounts, transfers: SetCounts) -> Vec<String> {
    let by_hand = decided(categories.by_hand, transfers.by_hand)
        .map(|decided| format!("the {decided} you set by hand"));
    let by_deleted_rules = decided(categories.by_deleted_rules, transfers.by_deleted_rules)
        .map(|decided| format!("the {decided} from rules you deleted"));
    by_hand.into_iter().chain(by_deleted_rules).collect()
}

fn decided(categories: usize, transfers: usize) -> Option<String> {
    let counted = |count: usize, one: &str, many: &str| {
        let noun = if count == 1 { one } else { many };
        (count > 0).then(|| format!("{} {noun}", number(count)))
    };
    let said: Vec<_> = [
        counted(categories, "category", "categories"),
        counted(transfers, "transfer mark", "transfer marks"),
    ]
    .into_iter()
    .flatten()
    .collect();
    (!said.is_empty()).then(|| said.join(" and "))
}

#[cfg(test)]
mod tests {
    use stacktite_core::{
        Account, AccountKind, Currency, Date, Fingerprint, Money, Statement, StatementAccount,
        StatementLine,
    };
    use stacktite_ledger::{
        ImportTarget, Ledger, MAX_PAGE_SIZE, Rule, RuleAction, RuleWords, TransactionFilter,
    };

    use super::*;

    fn account(ledger: &Ledger) -> AccountId {
        let gbp = Currency::new("GBP").unwrap();
        let account = Account::new("Everyday", AccountKind::Current, gbp, None).unwrap();
        ledger.create_account(&account).unwrap()
    }

    fn import(ledger: &Ledger, into: AccountId, name: &str, lines: Range<usize>, ids: bool) {
        import_of(-100, ledger, into, name, lines, ids);
    }

    fn import_of(
        minor: i64,
        ledger: &Ledger,
        into: AccountId,
        name: &str,
        lines: Range<usize>,
        ids: bool,
    ) {
        let gbp = Currency::new("GBP").unwrap();
        let prints = lines
            .clone()
            .map(|n| Fingerprint::from_text(format!("synthetic {n}|0")))
            .collect();
        let lines = lines
            .map(|n| StatementLine {
                posted: Date::new(2026, 12, u8::try_from(n % 28 + 1).unwrap()).unwrap(),
                amount: Money::from_minor(minor, gbp),
                payee: "Corner Shop".to_owned(),
                memo: None,
                bank_transaction_id: ids.then(|| format!("T{n}")),
            })
            .collect();
        let statement = Statement::new(StatementAccount::default(), lines, prints).unwrap();
        let preview = ledger
            .preview_import(ImportTarget::Account(into), statement, name)
            .unwrap();
        ledger.commit_import(&preview).unwrap();
    }

    fn categorise(ledger: &Ledger, account: AccountId, count: usize) {
        let category = ledger.list_categories().unwrap().1[0].id;
        let filter = TransactionFilter::account(account);
        let (_, page) = ledger
            .list_transactions(&filter, None, MAX_PAGE_SIZE)
            .unwrap();
        for stored in &page.transactions[..count] {
            ledger.set_category(&[stored.id], Some(category)).unwrap();
        }
    }

    fn listed(ledger: &Ledger, account: AccountId) -> Listed {
        Listed::new(ledger.list_imports(account).unwrap().1, 2026)
    }

    fn body(added: usize, categorised: usize, ids: usize, imported_again: bool) -> String {
        let ledger = Ledger::open_in_memory().unwrap();
        let account = account(&ledger);
        let (new, ids_go_on) = (0..added, added..added + ids);
        import(&ledger, account, "ids.csv", ids_go_on, false);
        import(&ledger, account, "nov.csv", 0..added + ids, true);
        if categorised > 0 {
            assert_eq!(ids, 0);
            categorise(&ledger, account, categorised);
        }
        if imported_again {
            import(&ledger, account, "nov.csv", new, true);
        }
        let row = &listed(&ledger, account).rows[usize::from(imported_again)];
        question(&row.file_name, &row.undo).body.to_string()
    }

    #[test]
    fn the_question_counts_what_goes_and_how_to_get_it_back() {
        let again = "It can\u{2019}t be undone, except by importing the file again.";
        assert_eq!(
            body(3, 0, 0, false),
            format!("This removes the 3 transactions it added.\n{again}")
        );
        assert_eq!(
            body(1, 0, 0, false),
            format!("This removes the 1 transaction it added.\n{again}")
        );
        assert_eq!(
            body(3, 2, 0, false),
            "This removes the 3 transactions it added, 2 with a category.\nIt can\u{2019}t be \
             undone. Importing the file again brings them back, but without their categories."
        );
        assert_eq!(
            body(1, 1, 0, false),
            "This removes the 1 transaction it added, with its category.\nIt can\u{2019}t be \
             undone. Importing the file again brings it back, but without its category."
        );
        assert!(body(3, 3, 0, false).starts_with(
            "This removes the 3 transactions it added, all with a category.\nIt can\u{2019}t"
        ));
    }

    #[test]
    fn the_question_counts_the_bank_ids_that_go() {
        let again = "It can\u{2019}t be undone, except by importing the file again.";
        assert_eq!(
            body(0, 0, 2, false),
            format!(
                "It added no transactions. This takes off the bank\u{2019}s id it saved on 2 that \
                 were already here.\n{again}"
            )
        );
        assert_eq!(
            body(2, 0, 1, false),
            format!(
                "This removes the 2 transactions it added. It also takes off the bank\u{2019}s id \
                 it saved on 1 other.\n{again}"
            )
        );
    }

    fn body_with_transfers(added: usize, marked: usize, linked: usize) -> String {
        let ledger = Ledger::open_in_memory().unwrap();
        let everyday = account(&ledger);
        let gbp = Currency::new("GBP").unwrap();
        let card = Account::new("Card", AccountKind::CreditCard, gbp, None).unwrap();
        let card = ledger.create_account(&card).unwrap();
        import(&ledger, everyday, "nov.csv", 0..added, false);
        import_of(100, &ledger, card, "card.csv", 0..added, false);
        let rows = |account| {
            let filter = TransactionFilter::account(account);
            let (_, page) = ledger
                .list_transactions(&filter, None, MAX_PAGE_SIZE)
                .unwrap();
            page.transactions
        };
        for (n, (out, into)) in rows(everyday).iter().zip(rows(card)).enumerate() {
            if n < linked {
                ledger.link_transfer(out.id, into.id).unwrap();
            } else if n < linked + marked {
                ledger.mark_transfers(&[out.id], None).unwrap();
            }
        }
        let row = &listed(&ledger, everyday).rows[0];
        question(&row.file_name, &row.undo).body.to_string()
    }

    #[test]
    fn the_question_counts_the_transfers_that_go_and_the_sides_that_stay() {
        let said = |added, marked, linked| {
            let body = body_with_transfers(added, marked, linked);
            let (goes, way_back) = body.split_once('\n').unwrap();
            let marks = if added == 1 {
                "brings it back, but without its transfer mark."
            } else {
                "brings them back, but without their transfer marks."
            };
            assert!(way_back.ends_with(marks), "{way_back}");
            let (_, transfers) = goes.split_once("it added. ").unwrap();
            transfers.to_owned()
        };
        assert_eq!(said(1, 1, 0), "The transaction is a transfer.");
        assert_eq!(
            said(1, 0, 1),
            "The transaction is a transfer, and its other side in another account stays a \
             transfer."
        );
        assert_eq!(said(3, 1, 0), "1 of the transactions is a transfer.");
        assert_eq!(
            said(3, 0, 1),
            "1 of the transactions is a transfer, and its other side in another account stays a \
             transfer."
        );
        assert_eq!(said(3, 2, 0), "2 of the transactions are transfers.");
        assert_eq!(
            said(3, 1, 1),
            "2 of the transactions are transfers, and 1 other side in another account stays a \
             transfer."
        );
        assert_eq!(
            said(4, 1, 2),
            "3 of the transactions are transfers, and 2 other sides in other accounts stay \
             transfers."
        );
        assert_eq!(said(2, 2, 0), "All of the transactions are transfers.");
        assert!(!body_with_transfers(3, 0, 0).contains("transfer"));
    }

    #[test]
    fn the_question_says_when_categories_and_transfer_marks_are_both_lost() {
        let ledger = Ledger::open_in_memory().unwrap();
        let account = account(&ledger);
        import(&ledger, account, "nov.csv", 0..2, false);
        categorise(&ledger, account, 2);
        let filter = TransactionFilter::account(account);
        let (_, page) = ledger.list_transactions(&filter, None, 1).unwrap();
        ledger
            .mark_transfers(&[page.transactions[0].id], None)
            .unwrap();
        let row = &listed(&ledger, account).rows[0];
        assert_eq!(
            question(&row.file_name, &row.undo).body,
            "This removes the 2 transactions it added, 1 with a category. 1 of the transactions \
             is a transfer.\nIt can\u{2019}t be undone. Importing the file again brings them \
             back, but without their categories or transfer marks."
        );
    }

    #[test]
    fn the_question_says_rules_set_their_categories_again_and_only_the_rest_is_lost() {
        let ledger = Ledger::open_in_memory().unwrap();
        let everyday = account(&ledger);
        let (_, categories) = ledger.list_categories().unwrap();
        let rule = |words: &str, action| Rule {
            words: RuleWords::new(words).unwrap(),
            action,
        };
        let shop = rule("corner", RuleAction::Category(categories[0].id));
        let asked = || {
            let row = &listed(&ledger, everyday).rows[0];
            question(&row.file_name, &row.undo).body.to_string()
        };
        let (first, _) = ledger.create_rule(&shop, None).unwrap();
        import(&ledger, everyday, "nov.csv", 0..4, false);
        assert_eq!(
            asked(),
            "This removes the 4 transactions it added, all with a category.\nIt can\u{2019}t be \
             undone, except by importing the file again. Your rules then set 4 categories again."
        );

        categorise(&ledger, everyday, 1);
        assert_eq!(
            asked(),
            "This removes the 4 transactions it added, all with a category.\nIt can\u{2019}t be \
             undone. Importing the file again brings them back, and your rules set 3 categories \
             again, but not the 1 category you set by hand, unless a rule matches."
        );

        let (_, page) = ledger
            .list_transactions(&TransactionFilter::account(everyday), None, 10)
            .unwrap();
        let all: Vec<_> = page.transactions.iter().map(|row| row.id).collect();
        let change = ledger.set_category(&all, Some(categories[1].id)).unwrap();
        assert!(
            asked().ends_with("back, but without their categories, unless a rule matches."),
            "{}",
            asked()
        );
        ledger.undo_change(&change).unwrap();

        ledger.delete_rule(first).unwrap();
        assert_eq!(
            asked(),
            "This removes the 4 transactions it added, all with a category.\nIt can\u{2019}t be \
             undone. Importing the file again brings them back, but without their categories."
        );

        let marks = rule("shop", RuleAction::Transfer(None));
        let (_, counted) = ledger.count_rule_matches(&marks, None).unwrap();
        ledger.create_rule(&marks, Some(counted)).unwrap();
        assert_eq!(
            asked(),
            "This removes the 4 transactions it added, 1 with a category. 3 of the transactions \
             are transfers.\nIt can\u{2019}t be undone. Importing the file again brings them \
             back, and your rules set 3 transfer marks again, but not the 1 category you set by \
             hand, unless a rule matches."
        );
    }

    #[test]
    fn what_is_lost_names_each_way_it_was_set() {
        let counts = |by_hand, by_deleted_rules| SetCounts {
            by_hand,
            by_rules: 9,
            by_deleted_rules,
        };
        let said = |categories, transfers| lost(categories, transfers).join(" or ");
        assert_eq!(said(counts(0, 0), counts(0, 0)), "");
        assert_eq!(
            said(counts(1_200, 0), counts(1, 0)),
            "the 1,200 categories and 1 transfer mark you set by hand"
        );
        assert_eq!(
            said(counts(2, 1), counts(0, 0)),
            "the 2 categories you set by hand or the 1 category from rules you deleted"
        );
    }

    #[test]
    fn the_question_warns_when_a_later_import_skipped_lines() {
        assert_eq!(
            body(2, 0, 0, true),
            "This removes the 2 transactions it added. That includes any a later import skipped \
             as already here.\nIt can\u{2019}t be undone, except by importing the files again."
        );
    }

    #[test]
    fn the_time_is_the_day_and_a_24_hour_clock_with_the_year_when_it_is_another() {
        let at = |year, hour, minute| ImportTime {
            on: Date::new(year, 1, 3).unwrap(),
            hour,
            minute,
        };
        assert_eq!(when(at(2026, 9, 5), 2026), "3 Jan, 09:05");
        assert_eq!(when(at(2025, 23, 59), 2026), "3 Jan 2025, 23:59");
    }

    #[test]
    fn a_long_file_name_keeps_both_ends_in_the_question() {
        assert_eq!(shortened("nov.csv", 7), "nov.csv");
        assert_eq!(shortened("november.csv", 7), "nov\u{2026}csv");
        assert_eq!(
            shortened("e\u{301}e\u{301}e\u{301}e\u{301}", 3),
            "e\u{301}\u{2026}e\u{301}"
        );
        let long = "x".repeat(255);
        let title = question(&long, &UndoEffect::default()).title;
        assert_eq!(title.chars().count(), NAME_IN_QUESTION + 8);
    }

    #[test]
    fn a_file_name_with_line_breaks_stays_on_one_row() {
        assert_eq!(on_one_line("nov\nember\t.csv"), "nov ember .csv");
    }

    #[test]
    fn the_current_import_is_kept_when_the_list_changes() {
        let ledger = Ledger::open_in_memory().unwrap();
        let account = account(&ledger);
        let mut lists = vec![Listed::default()];
        for n in 0..3 {
            import(&ledger, account, "nov.csv", n..n + 1, false);
            lists.push(listed(&ledger, account));
        }
        let all = &lists[3];
        assert_eq!(all.row_after_change(1, &lists[2]), 2);
        assert_eq!(all.row_after_change(0, &lists[0]), 0);

        let without = |index: usize| {
            let mut fewer = all.clone();
            fewer.rows.remove(index);
            fewer
        };
        assert_eq!(without(1).row_after_change(1, all), 1);
        assert_eq!(without(1).rows[1], all.rows[2]);
        assert_eq!(without(2).row_after_change(2, all), 1);
        assert_eq!(lists[0].row_after_change(2, all), 0);
    }

    #[test]
    fn older_transactions_are_counted() {
        assert_eq!(
            older_transactions(1_214),
            "1,214 transactions were added before Stacktite recorded its imports, so they \
             can\u{2019}t be undone."
        );
        assert!(older_transactions(1).starts_with("1 transaction was added"));
    }

    #[cfg(target_os = "linux")]
    mod in_a_window {
        use std::cell::RefCell;
        use std::rc::Rc;
        use std::time::Duration;

        use gpui::{AnyWindowHandle, AsyncApp, Keystroke, WindowOptions};

        use super::*;

        struct Open {
            ledger: Ledger,
            account: AccountId,
            dialog: Entity<ImportsDialog>,
            window: AnyWindowHandle,
            events: Rc<RefCell<Vec<ImportsEvent>>>,
        }

        impl Open {
            fn press(&self, key: &'static str, cx: &mut AsyncApp) {
                let keystroke = Keystroke::parse(key).unwrap();
                self.window
                    .update(cx, |_, window, cx| {
                        window.dispatch_keystroke(keystroke, cx);
                        window.draw(cx).clear(cx);
                    })
                    .unwrap();
            }

            async fn until(&self, cx: &mut AsyncApp, reached: impl Fn(&ImportsDialog) -> bool) {
                for _ in 0..300 {
                    self.window
                        .update(cx, |_, window, cx| window.draw(cx).clear(cx))
                        .unwrap();
                    if self.dialog.read_with(cx, |dialog, _| reached(dialog)) {
                        return;
                    }
                    let wait = Duration::from_millis(10);
                    cx.background_executor().timer(wait).await;
                }
                panic!("the dialog never got there");
            }

            fn names(&self, cx: &mut AsyncApp) -> Vec<String> {
                self.dialog.read_with(cx, |dialog, _| {
                    let names = dialog.rows().iter().map(|row| row.file_name.to_string());
                    names.collect()
                })
            }

            fn asks(&self, cx: &mut AsyncApp) -> bool {
                self.dialog
                    .read_with(cx, |dialog, _| dialog.confirming.is_some())
            }

            fn focused_on_list(&self, cx: &mut AsyncApp) -> bool {
                self.focused(cx, |dialog| &dialog.list_focus)
            }

            fn focused_on_close(&self, cx: &mut AsyncApp) -> bool {
                self.focused(cx, |dialog| &dialog.close_focus)
            }

            fn focused(
                &self,
                cx: &mut AsyncApp,
                handle: impl Fn(&ImportsDialog) -> &FocusHandle,
            ) -> bool {
                let handle = self
                    .dialog
                    .read_with(cx, |dialog, _| handle(dialog).clone());
                self.window
                    .update(cx, |_, window, _| handle.is_focused(window))
                    .unwrap()
            }
        }

        fn open(files: &[&'static str], test: impl AsyncFnOnce(Open, &mut AsyncApp) + 'static) {
            let ledger = Ledger::open_in_memory().unwrap();
            let account = account(&ledger);
            for (n, name) in files.iter().enumerate() {
                import(&ledger, account, name, n * 2..n * 2 + 2, false);
            }
            gpui_platform::headless().run(move |cx| {
                crate::bind_all_keys(cx);
                cx.spawn(async move |cx| {
                    let shown = ledger.clone();
                    let opening = cx.update(|cx| {
                        cx.open_window(WindowOptions::default(), move |window, cx| {
                            let watch = cx.new(|cx| LedgerWatch::new(shown, cx));
                            cx.new(|cx| ImportsDialog::new(account, watch, window, cx))
                        })
                    });
                    let window = opening.await.unwrap();
                    let dialog = window.entity(cx).unwrap();
                    let events = Rc::new(RefCell::new(Vec::new()));
                    let heard = events.clone();
                    cx.update(|cx| {
                        cx.subscribe(&dialog, move |_, event, _| heard.borrow_mut().push(*event))
                            .detach()
                    });
                    let open = Open {
                        ledger,
                        account,
                        dialog,
                        window: window.into(),
                        events,
                    };
                    open.until(cx, |dialog| !matches!(dialog.load, Load::Reading))
                        .await;
                    test(open, cx).await;
                    cx.update(|cx| cx.quit());
                })
                .detach();
            });
        }

        #[test]
        fn an_import_is_undone_from_the_keyboard_and_focus_moves_to_the_one_below() {
            open(&["oct.csv", "nov.csv", "dec.csv"], async |open, cx| {
                assert!(open.focused_on_list(cx));
                open.press("down", cx);
                open.press("enter", cx);
                assert!(open.asks(cx));

                open.press("escape", cx);
                assert!(!open.asks(cx));
                assert!(open.focused_on_list(cx));
                assert_eq!(open.dialog.read_with(cx, |dialog, _| dialog.current), 1);
                assert_eq!(open.names(cx).len(), 3);

                open.press("enter", cx);
                open.press("tab", cx);
                open.press("enter", cx);
                open.until(cx, |dialog| dialog.confirming.is_none()).await;

                assert_eq!(open.names(cx), ["dec.csv", "oct.csv"]);
                assert!(open.focused_on_list(cx));
                assert_eq!(open.dialog.read_with(cx, |dialog, _| dialog.current), 1);
                let left = listed(&open.ledger, open.account);
                assert_eq!(left.rows.len(), 2);
                assert_eq!(*open.events.borrow(), []);
            });
        }

        #[test]
        fn undoing_the_only_import_leaves_the_focus_on_close() {
            open(&["nov.csv"], async |open, cx| {
                open.press("enter", cx);
                open.press("tab", cx);
                open.press("space", cx);
                open.until(cx, |dialog| dialog.confirming.is_none()).await;
                assert_eq!(open.names(cx), Vec::<String>::new());
                assert!(open.focused_on_close(cx));
                open.press("enter", cx);
                assert_eq!(*open.events.borrow(), [ImportsEvent::Closed]);
            });
        }

        #[test]
        fn tab_goes_round_the_list_and_close() {
            open(&["nov.csv"], async |open, cx| {
                for key in ["tab", "shift-tab"] {
                    assert!(open.focused_on_list(cx));
                    open.press(key, cx);
                    assert!(open.focused_on_close(cx));
                    open.press(key, cx);
                }
                open.press("escape", cx);
                assert_eq!(*open.events.borrow(), [ImportsEvent::Closed]);
            });
        }

        #[test]
        fn an_import_with_nothing_to_undo_asks_nothing() {
            open(&["nov.csv"], async |open, cx| {
                import(&open.ledger, open.account, "again.csv", 0..2, false);
                open.until(cx, |dialog| dialog.rows().len() == 2).await;
                assert_eq!(open.dialog.read_with(cx, |dialog, _| dialog.current), 1);
                open.press("up", cx);
                open.press("enter", cx);
                assert!(!open.asks(cx));
                open.press("down", cx);
                open.press("enter", cx);
                assert!(open.asks(cx));
            });
        }

        #[test]
        fn undo_asks_about_the_import_that_was_clicked_when_the_rows_have_moved() {
            open(&["oct.csv", "nov.csv"], async |open, cx| {
                let clicked = listed(&open.ledger, open.account).rows[0].id;
                let ask = |cx: &mut AsyncApp| {
                    open.window
                        .update(cx, |_, window, cx| {
                            open.dialog.update(cx, |dialog, cx| {
                                dialog.ask_to_undo(clicked, window, cx);
                                let asked = dialog.confirming.as_ref();
                                asked.map(|confirming| confirming.file_name.to_string())
                            })
                        })
                        .unwrap()
                };
                import(&open.ledger, open.account, "dec.csv", 4..6, false);
                open.until(cx, |dialog| dialog.rows().len() == 3).await;
                assert_eq!(ask(cx).as_deref(), Some("nov.csv"));

                open.press("escape", cx);
                let row = listed(&open.ledger, open.account).rows[1].clone();
                open.ledger.undo_import(clicked, &row.undo).unwrap();
                open.until(cx, |dialog| dialog.rows().len() == 2).await;
                assert_eq!(ask(cx), None);
            });
        }

        #[test]
        fn an_import_undone_somewhere_else_closes_its_question_and_says_so() {
            open(&["oct.csv", "nov.csv"], async |open, cx| {
                open.press("enter", cx);
                assert!(open.asks(cx));
                let row = listed(&open.ledger, open.account).rows[0].clone();
                open.ledger.undo_import(row.id, &row.undo).unwrap();
                open.press("tab", cx);
                open.press("enter", cx);

                open.until(cx, |dialog| dialog.confirming.is_none()).await;

                let notice = open.dialog.read_with(cx, |dialog, _| dialog.notice.clone());
                assert_eq!(
                    notice.unwrap(),
                    "\u{201c}nov.csv\u{201d} was already undone somewhere else."
                );
                assert_eq!(open.names(cx), ["oct.csv"]);
                assert!(open.focused_on_list(cx));
            });
        }

        #[test]
        fn a_question_left_open_closes_when_its_import_is_undone_somewhere_else() {
            open(&["oct.csv", "nov.csv"], async |open, cx| {
                open.press("enter", cx);
                assert!(open.asks(cx));
                let row = listed(&open.ledger, open.account).rows[0].clone();
                open.ledger.undo_import(row.id, &row.undo).unwrap();

                open.until(cx, |dialog| dialog.confirming.is_none()).await;

                assert!(
                    open.dialog
                        .read_with(cx, |dialog, _| dialog.notice.is_some())
                );
                assert_eq!(open.names(cx), ["oct.csv"]);
                assert!(open.focused_on_list(cx));
            });
        }

        #[test]
        fn a_question_whose_counts_moved_asks_again_and_undoes_nothing() {
            open(&["nov.csv"], async |open, cx| {
                open.press("enter", cx);
                categorise(&open.ledger, open.account, 1);
                open.press("tab", cx);
                open.press("enter", cx);

                open.until(cx, |dialog| {
                    let confirming = dialog.confirming.as_ref().unwrap();
                    confirming.effect.categories().by_hand == 1
                })
                .await;

                let busy = open.dialog.read_with(cx, |dialog, cx| {
                    let confirming = dialog.confirming.as_ref().unwrap();
                    confirming.dialog.read(cx).is_busy()
                });
                assert!(!busy);
                assert_eq!(listed(&open.ledger, open.account).rows.len(), 1);
                open.press("tab", cx);
                open.press("enter", cx);
                open.until(cx, |dialog| dialog.confirming.is_none()).await;
                assert_eq!(listed(&open.ledger, open.account).rows.len(), 0);
            });
        }

        #[test]
        fn a_deleted_account_ends_the_dialog_even_while_it_asks() {
            open(&["nov.csv"], async |open, cx| {
                open.press("enter", cx);
                let (_, details) = open.ledger.account_details(open.account).unwrap();
                open.ledger
                    .delete_account(open.account, &details.contents)
                    .unwrap();
                open.press("tab", cx);
                open.press("enter", cx);
                let events = open.events.clone();
                open.until(cx, move |_| events.borrow().contains(&ImportsEvent::Gone))
                    .await;
            });
        }
    }
}
