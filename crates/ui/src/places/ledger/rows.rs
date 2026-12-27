use gpui::{BoxShadow, Div, Pixels, SharedString, div, point, prelude::*, px};

use super::DATE_COLUMN;
use super::register::{Category, Row};
use crate::icon::Icon;
use crate::input::TextInput;
use crate::places::accounts::error_line;
use crate::popover::ring;
use crate::swatch;
use crate::theme;
use crate::transfer_menu::Direction;

const SMALL_ICON: Pixels = px(10.);
const ACCENT_BAR: Pixels = px(2.);
const GROUP: &str = "ledger-row";
const CELL_PADDING: Pixels = theme::SPACING_2;
const DESCRIPTION_AT_LEAST: Pixels = px(160.);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Standing {
    pub(super) focused: bool,
    pub(super) selected: bool,
}

fn frame() -> Div {
    div()
        .w_full()
        .h(theme::SPACING_ROW)
        .flex_none()
        .flex()
        .items_center()
        .gap(theme::SPACING_4)
        .px(theme::SPACING_8)
        .border_b_1()
}

fn no_select_box() -> impl IntoElement {
    div().w(theme::SPACING_4).flex_none()
}

fn description_column() -> Div {
    div().flex_1().min_w(DESCRIPTION_AT_LEAST).truncate()
}

fn account_column() -> Div {
    div()
        .w(theme::CONTAINER_COLUMN_ACCOUNT)
        .min_w_0()
        .truncate()
}

pub(super) fn column_heads() -> impl IntoElement {
    frame()
        .border_color(theme::COLOR_HAIRLINE)
        .text_size(theme::TEXT_META)
        .line_height(theme::LEADING_LABEL)
        .text_color(theme::COLOR_FAINT)
        .child(no_select_box())
        .child(
            div()
                .w(DATE_COLUMN)
                .flex_none()
                .flex()
                .items_center()
                .gap(theme::SPACING_1)
                .text_color(theme::COLOR_INK_2)
                .child("Date")
                .child(Icon::SortDown.render(SMALL_ICON, theme::COLOR_INK_2)),
        )
        .child(description_column().child("Description"))
        .child(category_column().child("Category"))
        .child(account_column().child("Account"))
        .child(
            div()
                .w(theme::CONTAINER_COLUMN_AMOUNT)
                .flex_none()
                .text_right()
                .child("Amount"),
        )
}

pub(super) fn ledger_row(row: &Row, standing: Standing, select_box: Div, category: Div) -> Div {
    let weight = if row.direction == Direction::From {
        theme::FONT_WEIGHT_MEDIUM
    } else {
        theme::FONT_WEIGHT_REGULAR
    };
    let amount = if row.transfer().is_some() {
        theme::COLOR_MUTED
    } else {
        theme::COLOR_INK
    };
    let ground = match standing {
        Standing { selected: true, .. } => Some(theme::COLOR_ACCENT_TINT),
        Standing { focused: true, .. } => Some(theme::COLOR_SURFACE_HOVER),
        _ => None,
    };
    frame()
        .group(GROUP)
        .border_color(theme::COLOR_HAIRLINE_SOFT)
        .text_size(theme::TEXT_LABEL)
        .line_height(theme::LEADING_LABEL)
        .map(|frame| match ground {
            Some(ground) => frame.bg(ground),
            None => frame.hover(|style| style.bg(theme::COLOR_SURFACE)),
        })
        .when(standing.focused, |frame| frame.shadow(vec![accent_bar()]))
        .child(select_box)
        .child(
            div()
                .w(DATE_COLUMN)
                .flex_none()
                .text_color(theme::COLOR_MUTED)
                .child(row.date.clone()),
        )
        .child(
            description_column()
                .text_color(theme::COLOR_INK)
                .child(row.description.clone()),
        )
        .child(category_slot(category))
        .child(
            account_column()
                .text_color(theme::COLOR_MUTED)
                .child(row.account.clone()),
        )
        .child(
            div()
                .min_w(theme::CONTAINER_COLUMN_AMOUNT)
                .flex_none()
                .text_right()
                .whitespace_nowrap()
                .font_family(theme::FONT_MONO)
                .font_weight(weight)
                .text_color(amount)
                .child(row.amount.clone()),
        )
}

fn accent_bar() -> BoxShadow {
    BoxShadow {
        offset: point(ACCENT_BAR, px(0.)),
        ..ring(theme::COLOR_ACCENT, 0., true)
    }
}

pub(super) fn select_box(selected: bool) -> Div {
    let mark = div()
        .size(theme::SPACING_4)
        .flex_none()
        .rounded(theme::RADIUS_SM)
        .flex()
        .items_center()
        .justify_center();
    let mark = if selected {
        mark.bg(theme::COLOR_ACCENT)
            .child(Icon::Check.render(SMALL_ICON, theme::COLOR_ON_ACCENT))
    } else {
        mark.group_hover(GROUP, |style| {
            style.shadow(vec![ring(theme::COLOR_INDICATOR, 1.5, true)])
        })
    };
    div()
        .flex_none()
        .h_full()
        .ml(-theme::SPACING_4)
        .pl(theme::SPACING_4)
        .mr(-theme::SPACING_2)
        .pr(theme::SPACING_2)
        .flex()
        .items_center()
        .cursor_pointer()
        .child(mark)
}

fn category_column() -> Div {
    div().w(theme::CONTAINER_COLUMN_CATEGORY).min_w_0()
}

fn category_slot(cell: Div) -> Div {
    category_column().child(cell.w_full().ml(-CELL_PADDING))
}

pub(super) fn category_cell(category: &Category) -> Div {
    let (mark, name, colour) = match category {
        Category::Named { name, swatch, .. } => (
            swatch::filled(*swatch).into_any_element(),
            name.clone(),
            theme::COLOR_INK_2,
        ),
        Category::Uncategorised => (
            swatch::hollow().into_any_element(),
            "Uncategorised".into(),
            theme::COLOR_ATTENTION,
        ),
        Category::Transfer { label, .. } => (
            Icon::Transfer
                .render(SMALL_ICON, theme::COLOR_MUTED)
                .into_any_element(),
            label.clone(),
            theme::COLOR_MUTED,
        ),
    };
    div()
        .h(theme::SPACING_CELL_EDITOR)
        .px(CELL_PADDING)
        .rounded(theme::RADIUS_SM)
        .flex()
        .items_center()
        .gap(theme::SPACING_2)
        .cursor_pointer()
        .group_hover(GROUP, |style| style.shadow(TextInput::edge(false, false)))
        .child(mark)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(colour)
                .child(name),
        )
}

pub(super) fn stalled_row(message: SharedString) -> impl IntoElement {
    frame()
        .border_color(theme::COLOR_HAIRLINE_SOFT)
        .child(no_select_box())
        .child(div().flex_1().min_w_0().child(error_line(format!(
            "Stacktite couldn\u{2019}t read more transactions: {message}. Stacktite tries \
             again when your data changes."
        ))))
}
