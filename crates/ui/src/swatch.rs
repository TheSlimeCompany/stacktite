use gpui::{Div, Rgba, div, prelude::*, px};

use crate::theme;

fn mark() -> Div {
    div()
        .flex_none()
        .size(theme::SPACING_SWATCH)
        .rounded(theme::RADIUS_SWATCH)
}

pub(crate) fn filled(colour: Rgba) -> Div {
    mark().bg(colour)
}

pub(crate) fn hollow() -> Div {
    mark().border(px(1.5)).border_color(theme::COLOR_ATTENTION)
}
