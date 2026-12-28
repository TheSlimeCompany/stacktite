use gpui::{ClickEvent, Div, FocusHandle, Pixels, Stateful, div, prelude::*, px};

use crate::button;
use crate::changes::{Done, UNDO_KEY};
use crate::focus;
use crate::icon::Icon;
use crate::popover::ring;
use crate::sheet::focus_ring;
use crate::theme;

const BUTTON: Pixels = theme::SPACING_6;
const CHECK: Pixels = px(14.);

pub(crate) fn undo_slot(done: Done, undo: Option<Stateful<Div>>) -> Div {
    div()
        .min_w_0()
        .flex()
        .items_center()
        .gap(theme::SPACING_3)
        .text_size(theme::TEXT_META)
        .line_height(theme::LEADING_LABEL)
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
}

pub(crate) fn undo_button(
    id: &'static str,
    focus: &FocusHandle,
    undo: button::Handler,
) -> Stateful<Div> {
    let on_key = undo.clone();
    div()
        .id(id)
        .key_context(button::KEY_CONTEXT)
        .track_focus(focus::control(focus, false))
        .h(BUTTON)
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
        .on_click(move |event: &ClickEvent, window, cx| {
            if event.click_count() < 2 {
                undo(window, cx);
            }
        })
        .on_action(move |_: &button::Press, window, cx| on_key(window, cx))
        .child(div().text_color(theme::COLOR_INK).child("Undo"))
        .child(div().text_color(theme::COLOR_FAINT).child(UNDO_KEY))
}
