use std::ops::Range;

use gpui::{
    AnyElement, ClickEvent, Context, Div, FocusHandle, IntoElement, MouseButton, Pixels,
    SharedString, Stateful, Window, div, prelude::*, px, uniform_list,
};

use super::list::Entry;
use super::model::{self, Item, Key, Pair, Row};
use super::{
    Close, Dismiss, Editor, Go, KEY_CONTEXT, Load, MarkTransfer, READ_AHEAD, ROWS_CONTEXT,
    ReviewSheet, RowAbove, RowBelow,
};
use crate::button::{self, Button};
use crate::changes::{Done, UNDO_KEY};
use crate::empty_state::EmptyState;
use crate::focus::{self, accent_bar};
use crate::icon::Icon;
use crate::input::TextInput;
use crate::money;
use crate::places::accounts::{centred, error_line};
use crate::places::ledger::DATE_COLUMN;
use crate::places::ledger::editing::UndoLastChange;
use crate::popover::{self, ring};
use crate::sheet::{self, focus_ring};
use crate::swatch;
use crate::theme;
use crate::transfer_menu::Direction;
use crate::{FocusNext, FocusPrevious, IMPORT_KEY, ImportFile};

const FOOTER: Pixels = theme::SPACING_12;
const UNDO_BUTTON: Pixels = theme::SPACING_6;
const DISMISS: Pixels = px(22.);
const CHECK: Pixels = px(14.);
const SMALL_ICON: Pixels = px(10.);
const CROSS: Pixels = px(12.);

const MOVE: (&str, &str) = ("J K", "move");
const ASSIGN: (&str, &str) = ("\u{21b5}", "assign and next");
const TRANSFER: (&str, &str) = ("T", "transfer");
const ACCEPT: (&str, &str) = ("\u{21b5}", "accept");
const NOT_A_TRANSFER: (&str, &str) = ("\u{232b}", "not a transfer");

impl ReviewSheet {
    pub(super) fn hints(&self, window: &Window) -> &'static [(&'static str, &'static str)] {
        if self.editing.is_some() {
            return &[];
        }
        match self.list.at_cursor() {
            Some(_) if !self.rows_focus.is_focused(window) => &[MOVE],
            Some(Item::Row(_)) => &[MOVE, ASSIGN, TRANSFER],
            Some(Item::Pair(_)) => &[MOVE, ACCEPT, NOT_A_TRANSFER],
            None => &[],
        }
    }

    fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let title = self
            .shape()
            .map_or_else(|| "Review".to_owned(), |shape| shape.scope.title());
        let count = self.count().filter(|count| *count > 0).map(|count| {
            div()
                .flex()
                .items_baseline()
                .gap(theme::SPACING_1_5)
                .child(
                    div()
                        .text_size(theme::TEXT_FIGURE)
                        .line_height(theme::LEADING_FIGURE)
                        .font_weight(theme::FONT_WEIGHT_MEDIUM)
                        .child(money::group(&count.to_string())),
                )
                .child(
                    div()
                        .pb(theme::SPACING_0_5)
                        .text_size(theme::TEXT_LABEL)
                        .text_color(theme::COLOR_MUTED)
                        .child("to review"),
                )
        });
        let divided = count.is_some().then(|| {
            div()
                .w(px(1.))
                .h(theme::SPACING_5)
                .bg(theme::COLOR_HAIRLINE)
        });
        let close = cx.listener(|sheet, _: &(), _, cx| sheet.close(cx));
        let aside = div()
            .flex_none()
            .flex()
            .items_center()
            .gap(theme::SPACING_4)
            .children(count)
            .children(divided)
            .child(sheet::close_button(
                "review-close",
                &self.close_focus,
                move |window, cx| close(&(), window, cx),
            ));
        sheet::header(
            title,
            "Give each row a category. A row leaves the list once it has one.",
            aside,
        )
    }

    fn render_body(&self, cx: &mut Context<Self>) -> AnyElement {
        match &self.load {
            Load::Loading => div().flex_1().into_any_element(),
            Load::Failed(message) => div()
                .flex_1()
                .px(theme::SPACING_8)
                .py(theme::SPACING_5)
                .child(error_line(format!(
                    "Stacktite couldn\u{2019}t read what there is to review: {message}. Nothing \
                     has changed. Stacktite tries again when your data changes."
                )))
                .into_any_element(),
            Load::NoTransactions => {
                let done = cx.listener(|sheet, _: &(), _, cx| sheet.done(cx));
                centred(
                    EmptyState::new(
                        Icon::Import,
                        "No transactions yet",
                        "Import a CSV export from your bank, and the rows that need a category \
                         wait here.",
                    )
                    .action(
                        Button::primary("review-import", "Import a file", &self.done_focus)
                            .key(IMPORT_KEY)
                            .on_press(move |window, cx| done(&(), window, cx)),
                    ),
                )
                .into_any_element()
            }
            Load::Loaded(shape) if self.list.rows().is_empty() => {
                if shape.unread > 0 {
                    return div().flex_1().into_any_element();
                }
                let done = cx.listener(|sheet, _: &(), _, cx| sheet.done(cx));
                let back = shape
                    .scope
                    .name()
                    .filter(|_| !shape.scope.widened)
                    .unwrap_or_else(|| self.behind.title().to_owned());
                let body = model::nothing_left(shape.last_import.as_ref());
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(centred(
                        EmptyState::new(Icon::Check, shape.scope.all_done(), body).action(
                            Button::primary(
                                "review-done",
                                format!("Back to {back}"),
                                &self.done_focus,
                            )
                            .on_surface()
                            .key("\u{21b5}")
                            .on_press(move |window, cx| done(&(), window, cx)),
                        ),
                    ))
                    .children(self.render_end(cx))
                    .into_any_element()
            }
            Load::Loaded(shape) => {
                let end = shape.unread == 0 && self.elsewhere().is_some();
                let count = self.list.rows().len() + usize::from(end);
                self.takes_keys(cx)
                    .child(
                        uniform_list(
                            "review-rows",
                            count,
                            cx.processor(|sheet, range, window, cx| sheet.items(range, window, cx)),
                        )
                        .track_scroll(&self.scroll)
                        .flex_1()
                        .min_h_0(),
                    )
                    .into_any_element()
            }
        }
    }

    fn takes_keys(&self, cx: &mut Context<Self>) -> Div {
        let on_rows = |act: fn(&mut Self, &mut Window, &mut Context<Self>)| {
            move |sheet: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                if sheet.rows_focus.is_focused(window) {
                    act(sheet, window, cx);
                }
            }
        };
        let (go, mark, dismiss) = (
            on_rows(Self::go),
            on_rows(Self::mark),
            on_rows(Self::dismiss_focused),
        );
        div()
            .key_context(ROWS_CONTEXT)
            .track_focus(focus::control(&self.rows_focus, false))
            .on_action(cx.listener(move |sheet, _: &Go, window, cx| go(sheet, window, cx)))
            .on_action(
                cx.listener(move |sheet, _: &MarkTransfer, window, cx| mark(sheet, window, cx)),
            )
            .on_action(
                cx.listener(move |sheet, _: &Dismiss, window, cx| dismiss(sheet, window, cx)),
            )
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
    }

    fn items(
        &mut self,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        if range.end + READ_AHEAD >= self.list.rows().len() {
            self.read_more(window, cx);
        }
        let on_rows = self.editing.is_some() || self.rows_focus.is_focused(window);
        range
            .filter_map(|index| match self.list.rows().get(index) {
                Some(item) => {
                    let focused = on_rows && self.list.cursor() == Some(item.key());
                    Some(match item {
                        Item::Row(row) => self.render_row(row, focused, cx).into_any_element(),
                        Item::Pair(pair) => {
                            render_pair(pair, focused, self.date_column(), cx).into_any_element()
                        }
                    })
                }
                None => self.render_end(cx).map(IntoElement::into_any_element),
            })
            .collect()
    }

    fn date_column(&self) -> Pixels {
        if self.shape().is_some_and(|shape| shape.scope.has_years()) {
            DATE_COLUMN
        } else {
            theme::CONTAINER_COLUMN_DATE
        }
    }

    fn render_row(&self, row: &Row, focused: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let id = row.id;
        let field = match self.editing.as_ref().filter(|editing| editing.row == id) {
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
            None => uncategorised_field(focused).on_mouse_down(
                MouseButton::Left,
                cx.listener(move |sheet, _, window, cx| {
                    sheet.edit_category(id, window, cx);
                    window.prevent_default();
                    cx.stop_propagation();
                }),
            ),
        };
        let weight = if row.direction == Direction::From {
            theme::FONT_WEIGHT_MEDIUM
        } else {
            theme::FONT_WEIGHT_REGULAR
        };
        frame(Key::Row(id), focused, cx)
            .child(date(&row.date, self.date_column()))
            .child(two_lines(&row.description, &row.account))
            .child(amount(&row.amount).font_weight(weight))
            .child(field.w(theme::CONTAINER_FIELD_SHORT).flex_none())
    }

    fn render_end(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let line = self.elsewhere()?;
        let scope = self.shape()?.scope;
        let link: SharedString = match scope.name() {
            Some(name) if scope.widened => format!("Show only {name}").into(),
            _ => "Show every month".into(),
        };
        let click = cx.listener(|sheet, _: &ClickEvent, window, cx| sheet.widen(window, cx));
        let press = cx.listener(|sheet, _: &button::Press, window, cx| sheet.widen(window, cx));
        Some(
            div()
                .w_full()
                .h(theme::SPACING_REVIEW_ROW)
                .flex_none()
                .flex()
                .items_center()
                .gap(theme::SPACING_3)
                .px(theme::SPACING_8)
                .text_size(theme::TEXT_LABEL)
                .child(div().text_color(theme::COLOR_MUTED).child(line))
                .child(
                    link_button(&self.widen_focus, link)
                        .on_click(click)
                        .on_action(press),
                ),
        )
    }

    fn render_footer(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let undo = self.undoable(cx).then(|| {
            let click = cx.listener(|sheet, event: &ClickEvent, window, cx| {
                if event.click_count() < 2 {
                    sheet.undo(window, cx);
                }
            });
            let press = cx.listener(|sheet, _: &button::Press, window, cx| sheet.undo(window, cx));
            undo_button(&self.undo_focus)
                .on_click(click)
                .on_action(press)
        });
        let changes = self.changes.read(cx);
        let done = match self.added {
            Some(1) => Some(Done {
                rows: "1 row".into(),
                what: "added".into(),
            }),
            Some(added) => Some(Done {
                rows: format!("{} rows", money::group(&added.to_string())).into(),
                what: "added".into(),
            }),
            None => changes.last().cloned(),
        };
        let slot = done.map(|done| {
            div()
                .min_w_0()
                .flex()
                .items_center()
                .gap(theme::SPACING_3)
                .child(Icon::Check.render(CHECK, theme::COLOR_INK_2))
                .child(
                    div()
                        .min_w_0()
                        .flex()
                        .gap(theme::SPACING_1)
                        .whitespace_nowrap()
                        .text_color(theme::COLOR_INK_2)
                        .child(div().min_w_0().truncate().child(done.rows))
                        .child(div().flex_none().child(done.what)),
                )
                .children(undo)
        });
        let aside = match changes.problem() {
            Some(problem) => div().min_w_0().child(error_line(problem.clone())),
            None => div()
                .flex_none()
                .flex()
                .gap(theme::SPACING_4)
                .text_color(theme::COLOR_FAINT)
                .children(self.hints(window).iter().map(|(key, what)| {
                    div()
                        .flex()
                        .gap(theme::SPACING_1)
                        .child(div().text_color(theme::COLOR_INK_2).child(*key))
                        .child(*what)
                }))
                .child("Changes save as you go"),
        };
        div()
            .flex_none()
            .h(FOOTER)
            .flex()
            .items_center()
            .justify_between()
            .gap(theme::SPACING_5)
            .pl(theme::SPACING_8)
            .pr(theme::SPACING_6)
            .bg(theme::COLOR_SHEET_FOOTER)
            .border_t_1()
            .border_color(theme::COLOR_HAIRLINE)
            .child(div().min_w_0().children(slot))
            .child(aside)
    }
}

impl Render for ReviewSheet {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let sheet = sheet::frame("review-sheet")
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus)
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .on_action(cx.listener(|sheet, _: &Close, _, cx| sheet.close(cx)))
            .on_action(cx.listener(|sheet, _: &UndoLastChange, window, cx| sheet.undo(window, cx)))
            .on_action(cx.listener(|sheet, _: &RowAbove, window, cx| {
                sheet.step(false, window, cx);
            }))
            .on_action(cx.listener(|sheet, _: &RowBelow, window, cx| {
                sheet.step(true, window, cx);
            }))
            .on_action(cx.listener(|sheet, _: &FocusNext, window, cx| {
                sheet.move_focus(true, window, cx);
            }))
            .on_action(cx.listener(|sheet, _: &FocusPrevious, window, cx| {
                sheet.move_focus(false, window, cx);
            }))
            .when(matches!(self.load, Load::NoTransactions), |sheet| {
                sheet.on_action(cx.listener(|sheet, _: &ImportFile, _, cx| sheet.done(cx)))
            })
            .child(self.render_header(cx))
            .child(self.render_body(cx))
            .child(self.render_footer(window, cx));
        sheet::over_window("review-scrim", sheet, window)
    }
}

fn frame(key: Key, focused: bool, cx: &mut Context<ReviewSheet>) -> Stateful<Div> {
    let id = match key {
        Key::Row(id) | Key::Pair(id, _) => SharedString::from(format!("review-row-{id}")),
    };
    div()
        .id(id)
        .w_full()
        .h(theme::SPACING_REVIEW_ROW)
        .flex_none()
        .flex()
        .items_center()
        .gap(theme::SPACING_4)
        .px(theme::SPACING_8)
        .border_b_1()
        .border_color(theme::COLOR_HAIRLINE_SOFT)
        .text_size(theme::TEXT_LABEL)
        .when(focused, |row| {
            row.bg(theme::COLOR_SURFACE_HOVER)
                .shadow(vec![accent_bar()])
        })
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |sheet, _, window, cx| {
                sheet.press_row(key, window, cx);
                window.prevent_default();
            }),
        )
}

fn date(text: &SharedString, width: Pixels) -> Div {
    div()
        .w(width)
        .flex_none()
        .whitespace_nowrap()
        .text_color(theme::COLOR_MUTED)
        .child(text.clone())
}

fn two_lines(first: &SharedString, second: &SharedString) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(theme::SPACING_0_5)
        .child(
            div()
                .truncate()
                .text_color(theme::COLOR_INK)
                .child(first.clone()),
        )
        .child(
            div()
                .truncate()
                .text_size(theme::TEXT_META)
                .text_color(theme::COLOR_MUTED)
                .child(second.clone()),
        )
}

fn amount(text: &SharedString) -> Div {
    div()
        .min_w(theme::CONTAINER_COLUMN_AMOUNT)
        .flex_none()
        .text_right()
        .whitespace_nowrap()
        .text_color(theme::COLOR_INK)
        .child(text.clone())
}

fn field() -> Div {
    div()
        .h(theme::SPACING_CONTROL)
        .flex()
        .items_center()
        .gap(theme::SPACING_2)
        .pl(theme::SPACING_2_5)
        .rounded(theme::RADIUS_MD)
        .cursor_pointer()
}

fn uncategorised_field(row_focused: bool) -> Div {
    let stronger = || vec![ring(theme::COLOR_HAIRLINE_STRONG, 1., true)];
    let edge = if row_focused {
        stronger()
    } else {
        TextInput::edge(false, false)
    };
    field()
        .pr(theme::SPACING_2_5)
        .shadow(edge)
        .hover(move |style| style.shadow(stronger()))
        .child(swatch::hollow())
        .child(popover::label(theme::COLOR_MUTED).child("Uncategorised"))
}

fn render_pair(
    pair: &Pair,
    focused: bool,
    date_column: Pixels,
    cx: &mut Context<ReviewSheet>,
) -> Stateful<Div> {
    let act = |act: fn(&mut ReviewSheet, &Pair, &mut Window, &mut Context<ReviewSheet>)| {
        let pair = pair.clone();
        cx.listener(move |sheet, event: &ClickEvent, window, cx| {
            if event.click_count() < 2 {
                act(sheet, &pair, window, cx);
            }
            cx.stop_propagation();
        })
    };
    let (accept, dismiss) = (act(ReviewSheet::accept), act(ReviewSheet::dismiss));
    let cross = div()
        .id("dismiss")
        .size(DISMISS)
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(theme::RADIUS_SM)
        .hover(|style| style.bg(theme::COLOR_WELL))
        .on_click(dismiss)
        .child(Icon::Close.render(CROSS, theme::COLOR_MUTED));
    let field = field()
        .id("accept")
        .w(theme::CONTAINER_FIELD_SHORT)
        .flex_none()
        .pr(px(3.))
        .border_1()
        .border_dashed()
        .border_color(theme::COLOR_HAIRLINE_STRONG)
        .hover(|style| style.bg(theme::COLOR_SURFACE_HOVER))
        .on_click(accept)
        .child(Icon::Transfer.render(SMALL_ICON, theme::COLOR_MUTED))
        .child(popover::label(theme::COLOR_INK_2).child("Transfer"))
        .child(popover::detail().child("\u{21b5} accept"))
        .child(cross);
    frame(Key::Pair(pair.money_out, pair.money_in), focused, cx)
        .child(date(&pair.date, date_column))
        .child(two_lines(&pair.description, &pair.detail))
        .child(amount(&pair.amount))
        .child(field)
}

fn link_button(focus: &FocusHandle, label: SharedString) -> Stateful<Div> {
    div()
        .id("review-widen")
        .key_context(button::KEY_CONTEXT)
        .track_focus(focus::control(focus, false))
        .flex_none()
        .px(theme::SPACING_1)
        .mx(-theme::SPACING_1)
        .py(theme::SPACING_0_5)
        .rounded(theme::RADIUS_SM)
        .cursor_pointer()
        .text_color(theme::COLOR_ACCENT_TEXT)
        .hover(|style| style.text_color(theme::COLOR_INK))
        .focus_visible(|style| style.shadow(vec![focus_ring()]))
        .child(label)
}

fn undo_button(focus: &FocusHandle) -> Stateful<Div> {
    div()
        .id("review-undo")
        .key_context(button::KEY_CONTEXT)
        .track_focus(focus::control(focus, false))
        .h(UNDO_BUTTON)
        .flex_none()
        .flex()
        .items_center()
        .gap(theme::SPACING_1_5)
        .pl(theme::SPACING_2)
        .pr(theme::SPACING_1_5)
        .rounded(theme::RADIUS_SM)
        .cursor_pointer()
        .shadow(vec![ring(theme::COLOR_HAIRLINE_STRONG, 1., true)])
        .hover(|style| style.bg(theme::COLOR_SURFACE_HOVER))
        .active(|style| style.bg(theme::COLOR_WELL))
        .focus_visible(|style| style.shadow(vec![focus_ring()]))
        .child(div().text_color(theme::COLOR_INK).child("Undo"))
        .child(div().text_color(theme::COLOR_FAINT).child(UNDO_KEY))
}
