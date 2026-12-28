use gpui::{
    App, ElementId, FocusHandle, Pixels, SharedString, Stateful, Window, div, prelude::*, px,
};

use crate::button;
use crate::focus;
use crate::icon::Icon;
use crate::popover::ring;
use crate::sheet::focus_ring;
use crate::theme;

const BOX: Pixels = px(14.);
const TICK: Pixels = px(10.);

pub(crate) fn check_box(
    id: impl Into<ElementId>,
    checked: bool,
    label: SharedString,
    focus: &FocusHandle,
    toggle: impl Fn(&mut Window, &mut App) + Clone + 'static,
) -> Stateful<gpui::Div> {
    let on_key = toggle.clone();
    let mark = div()
        .size(BOX)
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(theme::RADIUS_SM);
    let mark = if checked {
        mark.bg(theme::COLOR_ACCENT)
            .child(Icon::Check.render(TICK, theme::COLOR_ON_ACCENT))
    } else {
        mark.shadow(vec![ring(theme::COLOR_INDICATOR, 1.5, true)])
    };
    div()
        .id(id)
        .key_context(button::KEY_CONTEXT)
        .track_focus(focus::control(focus, false))
        .min_w_0()
        .flex()
        .items_center()
        .gap(theme::SPACING_2)
        .px(theme::SPACING_1)
        .mx(-theme::SPACING_1)
        .rounded(theme::RADIUS_SM)
        .cursor_pointer()
        .focus_visible(|style| style.shadow(vec![focus_ring()]))
        .on_click(move |_, window, cx| toggle(window, cx))
        .on_action(move |_: &button::Press, window, cx| on_key(window, cx))
        .child(mark)
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_color(theme::COLOR_INK_2)
                .child(label),
        )
}
