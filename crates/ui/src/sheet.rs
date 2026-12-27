use gpui::{
    App, BoxShadow, Div, ElementId, FocusHandle, IntoElement, Pixels, SharedString, Stateful,
    Window, div, point, prelude::*, px, rgba,
};

use crate::focus;
use crate::icon::Icon;
use crate::popover::{ring, top_highlight};
use crate::theme;
use crate::window_frame;

pub(crate) const ABOVE_SHEET: Pixels = px(40.);

const UNDER_TITLE: Pixels = px(18.);
const CLOSE_ICON: Pixels = px(16.);

pub(crate) fn frame(id: impl Into<ElementId>) -> Stateful<Div> {
    div()
        .id(id)
        .w(theme::CONTAINER_SHEET)
        .h_full()
        .flex_none()
        .flex()
        .flex_col()
        .overflow_hidden()
        .rounded_t(theme::RADIUS_WINDOW)
        .bg(theme::COLOR_SURFACE)
        .shadow(shadow())
        .text_size(theme::TEXT_META)
        .line_height(theme::LEADING_LABEL)
}

pub(crate) fn header(
    title: impl Into<SharedString>,
    subtitle: impl Into<SharedString>,
    aside: impl IntoElement,
) -> Div {
    div()
        .flex_none()
        .flex()
        .items_start()
        .justify_between()
        .gap(theme::SPACING_4)
        .pt(theme::SPACING_5)
        .pb(UNDER_TITLE)
        .pl(theme::SPACING_8)
        .pr(theme::SPACING_6)
        .border_b_1()
        .border_color(theme::COLOR_HAIRLINE)
        .child(
            div()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(theme::SPACING_1)
                .child(
                    div()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .text_size(theme::TEXT_FIGURE)
                        .line_height(theme::LEADING_FIGURE)
                        .font_weight(theme::FONT_WEIGHT_MEDIUM)
                        .child(title.into()),
                )
                .child(
                    div()
                        .text_size(theme::TEXT_LABEL)
                        .line_height(theme::LEADING_LABEL)
                        .text_color(theme::COLOR_MUTED)
                        .child(subtitle.into()),
                ),
        )
        .child(aside)
}

pub(crate) fn close_button(
    id: impl Into<ElementId>,
    focus: &FocusHandle,
    close: impl Fn(&mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    div()
        .id(id)
        .track_focus(focus::tab_stop(focus, true))
        .size(theme::SPACING_ICON_BUTTON)
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(theme::RADIUS_MD)
        .cursor_pointer()
        .hover(|style| style.bg(theme::COLOR_SURFACE_HOVER))
        .focus_visible(|style| style.shadow(vec![focus_ring()]))
        .on_click(move |_, window, cx| close(window, cx))
        .child(Icon::Close.render(CLOSE_ICON, theme::COLOR_MUTED))
}

pub(crate) fn over_window(
    id: impl Into<ElementId>,
    sheet: impl IntoElement,
    window: &Window,
) -> impl IntoElement {
    window_frame::round(div(), window_frame::corners(window))
        .id(id)
        .occlude()
        .absolute()
        .inset_0()
        .flex()
        .justify_center()
        .pt(ABOVE_SHEET)
        .bg(theme::COLOR_SCRIM)
        .child(sheet)
}

pub(crate) fn focus_ring() -> BoxShadow {
    ring(theme::COLOR_ACCENT_TEXT, 2., true)
}

fn shadow() -> Vec<BoxShadow> {
    vec![
        BoxShadow {
            color: rgba(0x0000008C).into(),
            offset: point(px(0.), px(-24.)),
            blur_radius: px(64.),
            spread_radius: px(0.),
            inset: false,
        },
        top_highlight(),
        ring(theme::COLOR_HAIRLINE_STRONG, 1., true),
    ]
}
