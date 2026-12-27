use gpui::{IntoElement, Pixels, SharedString, div, prelude::*, px};

use super::{DATE_COLUMN, Row};
use crate::icon::Icon;
use crate::places::accounts::error_line;
use crate::theme;

const SORT_ICON: Pixels = px(10.);

fn frame() -> gpui::Div {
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

fn select_slot() -> impl IntoElement {
    div().w(theme::SPACING_4).flex_none()
}

pub(super) fn column_heads() -> impl IntoElement {
    frame()
        .border_color(theme::COLOR_HAIRLINE)
        .text_size(theme::TEXT_META)
        .line_height(theme::LEADING_LABEL)
        .text_color(theme::COLOR_FAINT)
        .child(select_slot())
        .child(
            div()
                .w(DATE_COLUMN)
                .flex_none()
                .flex()
                .items_center()
                .gap(theme::SPACING_1)
                .text_color(theme::COLOR_INK_2)
                .child("Date")
                .child(Icon::SortDown.render(SORT_ICON, theme::COLOR_INK_2)),
        )
        .child(div().flex_1().min_w_0().child("Description"))
        .child(
            div()
                .w(theme::CONTAINER_COLUMN_ACCOUNT)
                .flex_none()
                .child("Account"),
        )
        .child(
            div()
                .w(theme::CONTAINER_COLUMN_AMOUNT)
                .flex_none()
                .text_right()
                .child("Amount"),
        )
}

pub(super) fn ledger_row(row: &Row) -> impl IntoElement {
    let weight = if row.money_in {
        theme::FONT_WEIGHT_MEDIUM
    } else {
        theme::FONT_WEIGHT_REGULAR
    };
    frame()
        .border_color(theme::COLOR_HAIRLINE_SOFT)
        .text_size(theme::TEXT_LABEL)
        .line_height(theme::LEADING_LABEL)
        .child(select_slot())
        .child(
            div()
                .w(DATE_COLUMN)
                .flex_none()
                .text_color(theme::COLOR_MUTED)
                .child(row.date.clone()),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(theme::COLOR_INK)
                .child(row.description.clone()),
        )
        .child(
            div()
                .w(theme::CONTAINER_COLUMN_ACCOUNT)
                .flex_none()
                .truncate()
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
                .text_color(theme::COLOR_INK)
                .child(row.amount.clone()),
        )
}

pub(super) fn stalled_row(message: SharedString) -> impl IntoElement {
    frame()
        .border_color(theme::COLOR_HAIRLINE_SOFT)
        .child(select_slot())
        .child(div().flex_1().min_w_0().child(error_line(format!(
            "Stacktite couldn\u{2019}t read more transactions: {message}. Stacktite tries \
             again when your data changes."
        ))))
}
