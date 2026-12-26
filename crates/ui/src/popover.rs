use gpui::{BoxShadow, Div, ElementId, Hsla, Rgba, Stateful, div, point, prelude::*, px, rgba};

use crate::theme;

pub(crate) fn panel(id: impl Into<ElementId>) -> Stateful<Div> {
    div()
        .id(id)
        .occlude()
        .w(theme::CONTAINER_POPOVER)
        .flex()
        .flex_col()
        .p(theme::SPACING_1)
        .rounded(theme::RADIUS_LG)
        .bg(theme::COLOR_SURFACE)
        .shadow(shadow())
}

pub(crate) fn option(id: impl Into<ElementId>, highlighted: bool) -> Stateful<Div> {
    div()
        .id(id)
        .h(theme::SPACING_CONTROL)
        .flex_none()
        .flex()
        .items_center()
        .gap(theme::SPACING_2)
        .px(theme::SPACING_2)
        .rounded(theme::RADIUS_SM)
        .cursor_pointer()
        .when(highlighted, |option| option.bg(theme::COLOR_SURFACE_HOVER))
}

pub(crate) fn label(colour: Rgba) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .overflow_hidden()
        .whitespace_nowrap()
        .text_ellipsis()
        .text_size(theme::TEXT_LABEL)
        .line_height(theme::LEADING_LABEL)
        .text_color(colour)
}

pub(crate) fn detail() -> Div {
    div()
        .flex_none()
        .text_size(theme::TEXT_META)
        .line_height(theme::LEADING_LABEL)
        .text_color(theme::COLOR_FAINT)
}

pub(crate) fn hint(keys: impl IntoIterator<Item = &'static str>) -> Div {
    div()
        .flex()
        .gap(theme::SPACING_3)
        .pt(theme::SPACING_2)
        .pb(theme::SPACING_1)
        .px(theme::SPACING_2)
        .border_t_1()
        .border_color(theme::COLOR_HAIRLINE)
        .text_size(theme::TEXT_META)
        .line_height(theme::LEADING_LABEL)
        .text_color(theme::COLOR_FAINT)
        .children(keys)
}

pub(crate) fn ring(colour: impl Into<Hsla>, spread: f32, inset: bool) -> BoxShadow {
    BoxShadow {
        color: colour.into(),
        offset: point(px(0.), px(0.)),
        blur_radius: px(0.),
        spread_radius: px(spread),
        inset,
    }
}

pub(crate) fn top_highlight() -> BoxShadow {
    BoxShadow {
        offset: point(px(0.), px(1.)),
        ..ring(theme::COLOR_HIGHLIGHT, 0., true)
    }
}

fn shadow() -> Vec<BoxShadow> {
    vec![
        BoxShadow {
            color: rgba(0x0000008C).into(),
            offset: point(px(0.), px(16.)),
            blur_radius: px(48.),
            spread_radius: px(0.),
            inset: false,
        },
        top_highlight(),
        ring(theme::COLOR_HAIRLINE_STRONG, 1., true),
    ]
}
