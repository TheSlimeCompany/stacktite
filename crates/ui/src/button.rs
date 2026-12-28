use std::rc::Rc;

use gpui::{
    AnyElement, App, BoxShadow, Div, ElementId, FocusHandle, Hsla, IntoElement, KeyBinding,
    MouseButton, RenderOnce, Rgba, SharedString, Stateful, Window, actions, div, point, prelude::*,
    px,
};

use crate::focus;
use crate::icon::Icon;
use crate::theme;

pub const KEY_CONTEXT: &str = "Button";

actions!(button, [Press,]);

pub fn bind_keys(cx: &mut App) {
    let context = Some(KEY_CONTEXT);
    cx.bind_keys([
        KeyBinding::new("enter", Press, context),
        KeyBinding::new("space", Press, context),
    ]);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Variant {
    Primary,
    Quiet,
    Destructive,
    QuietDestructive,
}

impl Variant {
    fn filled(self) -> bool {
        matches!(self, Variant::Primary | Variant::Destructive)
    }

    fn text(self) -> Rgba {
        match self {
            Variant::Primary => theme::COLOR_ON_ACCENT,
            Variant::Quiet => theme::COLOR_INK_2,
            Variant::Destructive => theme::COLOR_ON_BROKEN,
            Variant::QuietDestructive => theme::COLOR_BROKEN,
        }
    }
}

pub(crate) type Handler = Rc<dyn Fn(&mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct Button {
    id: ElementId,
    variant: Variant,
    label: SharedString,
    focus: FocusHandle,
    icon: Option<Icon>,
    key: Option<SharedString>,
    large: bool,
    on_surface: bool,
    disabled: bool,
    on_press: Option<Handler>,
}

impl Button {
    pub fn primary(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        focus: &FocusHandle,
    ) -> Self {
        Self::new(id, Variant::Primary, label, focus)
    }

    pub fn quiet(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        focus: &FocusHandle,
    ) -> Self {
        Self::new(id, Variant::Quiet, label, focus)
    }

    pub fn destructive(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        focus: &FocusHandle,
    ) -> Self {
        Self::new(id, Variant::Destructive, label, focus)
    }

    pub fn quiet_destructive(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        focus: &FocusHandle,
    ) -> Self {
        Self::new(id, Variant::QuietDestructive, label, focus)
    }

    fn new(
        id: impl Into<ElementId>,
        variant: Variant,
        label: impl Into<SharedString>,
        focus: &FocusHandle,
    ) -> Self {
        Button {
            id: id.into(),
            variant,
            label: label.into(),
            focus: focus.clone(),
            icon: None,
            key: None,
            large: false,
            on_surface: false,
            disabled: false,
            on_press: None,
        }
    }

    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn key(mut self, key: impl Into<SharedString>) -> Self {
        self.key = Some(key.into());
        self
    }

    pub fn large(mut self) -> Self {
        self.large = true;
        self
    }

    pub fn on_surface(mut self) -> Self {
        self.on_surface = true;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn on_press(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_press = Some(Rc::new(handler));
        self
    }
}

const ICON: gpui::Pixels = px(14.);
const KEY_CAP: gpui::Pixels = px(18.);
const KEY_CAP_LG: gpui::Pixels = px(20.);

impl RenderOnce for Button {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let filled = self.variant.filled();
        let on_surface = self.on_surface;
        let (fill, hover, pressed) = match self.variant {
            Variant::Primary => (
                Some(theme::COLOR_ACCENT),
                theme::COLOR_ACCENT_HOVER,
                theme::COLOR_ACCENT_PRESSED,
            ),
            Variant::Quiet if on_surface => (None, theme::COLOR_SURFACE_HOVER, theme::COLOR_WELL),
            Variant::Quiet => (None, theme::COLOR_SURFACE, theme::COLOR_SURFACE_HOVER),
            Variant::Destructive => (
                Some(theme::COLOR_BROKEN),
                theme::COLOR_BROKEN_HOVER,
                theme::COLOR_BROKEN_PRESSED,
            ),
            Variant::QuietDestructive => (None, theme::COLOR_BROKEN_TINT, theme::COLOR_BROKEN_EDGE),
        };
        let large = self.large;
        let key_cap = if large { KEY_CAP_LG } else { KEY_CAP };
        let key = self.key.map(|key| {
            if filled {
                div()
                    .h(key_cap)
                    .min_w(key_cap)
                    .px(px(5.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(theme::RADIUS_SM)
                    .bg(theme::COLOR_ON_ACCENT_KEY)
                    .text_size(theme::TEXT_KEY_CAP)
                    .line_height(theme::LEADING_KEY_CAP)
                    .font_weight(theme::FONT_WEIGHT_MEDIUM)
                    .text_color(theme::COLOR_ON_ACCENT)
                    .child(key)
            } else {
                div()
                    .text_size(theme::TEXT_META)
                    .line_height(theme::LEADING_LABEL)
                    .text_color(theme::COLOR_FAINT)
                    .child(key)
            }
        });
        let has_key = key.is_some();

        let button = div()
            .id(self.id)
            .key_context(KEY_CONTEXT)
            .track_focus(focus::control(&self.focus, self.disabled))
            .h(if large {
                theme::SPACING_CONTROL_LG
            } else {
                theme::SPACING_CONTROL
            })
            .flex_none()
            .flex()
            .items_center()
            .rounded(theme::RADIUS_MD)
            .when(!large, |button| {
                button
                    .text_size(theme::TEXT_LABEL)
                    .line_height(theme::LEADING_LABEL)
            })
            .when(large, |button| {
                button
                    .text_size(theme::TEXT_BODY)
                    .line_height(theme::LEADING_BODY)
            })
            .when(filled, |button| {
                button
                    .gap(theme::SPACING_2_5)
                    .pl(if large {
                        theme::SPACING_4
                    } else {
                        theme::SPACING_3_5
                    })
                    .pr(match (has_key, large) {
                        (true, _) => theme::SPACING_2,
                        (false, true) => theme::SPACING_4,
                        (false, false) => theme::SPACING_3_5,
                    })
                    .font_weight(theme::FONT_WEIGHT_MEDIUM)
            })
            .when(!filled, |button| {
                button
                    .gap(theme::SPACING_2)
                    .pl(theme::SPACING_3)
                    .pr(if has_key {
                        theme::SPACING_2_5
                    } else {
                        theme::SPACING_3
                    })
            })
            .text_color(self.variant.text())
            .when_some(fill, |button, fill| button.bg(fill))
            .shadow(resting_shadow(self.variant, on_surface))
            .children(self.icon.map(|icon| icon.render(ICON, theme::COLOR_MUTED)))
            .child(self.label)
            .children(key);

        if self.disabled {
            return button.opacity(theme::OPACITY_DISABLED);
        }
        let on_press = self.on_press;
        let on_key = on_press.clone();
        button
            .cursor_pointer()
            .hover(move |style| style.bg(hover))
            .active(move |style| style.bg(pressed))
            .focus_visible(move |style| style.shadow(focus_shadow(self.variant, on_surface)))
            .on_click(move |_, window, cx| {
                if let Some(press) = &on_press {
                    press(window, cx);
                }
            })
            .on_action(move |_: &Press, window, cx| {
                if let Some(press) = &on_key {
                    press(window, cx);
                }
            })
    }
}

const BACK: gpui::Pixels = px(26.);
const BACK_ICON: gpui::Pixels = px(12.);

pub fn back(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    focus: &FocusHandle,
    on_press: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let on_press = Rc::new(on_press);
    let on_key = on_press.clone();
    div()
        .id(id)
        .key_context(KEY_CONTEXT)
        .track_focus(focus::control(focus, false))
        .occlude()
        .h(BACK)
        .flex_none()
        .flex()
        .items_center()
        .gap(theme::SPACING_1_5)
        .pl(theme::SPACING_1)
        .pr(theme::SPACING_2)
        .rounded(theme::RADIUS_MD)
        .text_size(theme::TEXT_META)
        .line_height(theme::LEADING_LABEL)
        .text_color(theme::COLOR_INK_2)
        .shadow(resting_shadow(Variant::Quiet, false))
        .cursor_pointer()
        .hover(|style| style.bg(theme::COLOR_SURFACE))
        .active(|style| style.bg(theme::COLOR_SURFACE_HOVER))
        .focus_visible(|style| style.shadow(focus_shadow(Variant::Quiet, false)))
        .on_click(move |_, window, cx| on_press(window, cx))
        .on_action(move |_: &Press, window, cx| on_key(window, cx))
        .child(Icon::ChevronLeft.render(BACK_ICON, theme::COLOR_MUTED))
        .child(label.into())
}

pub(crate) fn text(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    focus: &FocusHandle,
    on_press: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    let on_press = Rc::new(on_press);
    let on_key = on_press.clone();
    div()
        .id(id)
        .key_context(KEY_CONTEXT)
        .track_focus(focus::control(focus, false))
        .h(BACK)
        .flex_none()
        .flex()
        .items_center()
        .px(theme::SPACING_2)
        .rounded(theme::RADIUS_MD)
        .text_size(theme::TEXT_META)
        .line_height(theme::LEADING_LABEL)
        .text_color(theme::COLOR_MUTED)
        .cursor_pointer()
        .hover(|style| style.bg(theme::COLOR_SURFACE))
        .active(|style| style.bg(theme::COLOR_SURFACE_HOVER))
        .focus_visible(|style| {
            style
                .bg(theme::COLOR_GROUND)
                .shadow(vec![ring(theme::COLOR_ACCENT_TEXT, 2., false)])
        })
        .on_click(move |_, window, cx| on_press(window, cx))
        .on_action(move |_: &Press, window, cx| on_key(window, cx))
        .child(label.into())
        .into_any_element()
}

pub(crate) fn link(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    focus: &FocusHandle,
) -> Stateful<Div> {
    div()
        .id(id)
        .key_context(KEY_CONTEXT)
        .track_focus(focus::control(focus, false))
        .flex_none()
        .px(theme::SPACING_1)
        .mx(-theme::SPACING_1)
        .py(theme::SPACING_0_5)
        .rounded(theme::RADIUS_SM)
        .cursor_pointer()
        .text_color(theme::COLOR_ACCENT_TEXT)
        .hover(|style| style.text_color(theme::COLOR_INK))
        .focus_visible(|style| style.shadow(vec![ring(theme::COLOR_ACCENT_TEXT, 2., true)]))
        .child(label.into())
}

const CLEAR: gpui::Pixels = px(18.);
const CLEAR_ICON: gpui::Pixels = px(10.);

pub(crate) fn clear(
    id: impl Into<ElementId>,
    focus: &FocusHandle,
    on_press: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    let on_press = Rc::new(on_press);
    let on_key = on_press.clone();
    div()
        .id(id)
        .key_context(KEY_CONTEXT)
        .track_focus(focus::control(focus, false))
        .size(CLEAR)
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(theme::RADIUS_SM)
        .cursor_pointer()
        .hover(|style| style.bg(theme::COLOR_WELL))
        .focus_visible(|style| {
            style
                .bg(theme::COLOR_WELL)
                .shadow(vec![ring(theme::COLOR_ACCENT_TEXT, 2., false)])
        })
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |_, window, cx| on_press(window, cx))
        .on_action(move |_: &Press, window, cx| on_key(window, cx))
        .child(Icon::Close.render(CLEAR_ICON, theme::COLOR_MUTED))
        .into_any_element()
}

fn ring(colour: impl Into<Hsla>, spread: f32, inset: bool) -> BoxShadow {
    BoxShadow {
        color: colour.into(),
        offset: point(px(0.), px(0.)),
        blur_radius: px(0.),
        spread_radius: px(spread),
        inset,
    }
}

fn resting_shadow(variant: Variant, on_surface: bool) -> Vec<BoxShadow> {
    match variant {
        Variant::Primary => vec![BoxShadow {
            offset: point(px(0.), px(1.)),
            ..ring(theme::COLOR_ON_ACCENT_KEY, 0., true)
        }],
        Variant::Quiet if on_surface => vec![ring(theme::COLOR_HAIRLINE_STRONG, 1., true)],
        Variant::Quiet => vec![ring(theme::COLOR_HAIRLINE, 1., true)],
        Variant::Destructive => Vec::new(),
        Variant::QuietDestructive => vec![ring(theme::COLOR_BROKEN_EDGE, 1., true)],
    }
}

fn focus_shadow(variant: Variant, on_surface: bool) -> Vec<BoxShadow> {
    let behind = if on_surface {
        theme::COLOR_SURFACE
    } else {
        theme::COLOR_GROUND
    };
    let mut shadows = vec![
        ring(theme::COLOR_ACCENT_TEXT, 4., false),
        ring(behind, 2., false),
    ];
    if !variant.filled() {
        shadows.extend(resting_shadow(variant, on_surface));
    }
    shadows
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rings(shadows: &[BoxShadow]) -> Vec<(Hsla, f32, bool)> {
        shadows
            .iter()
            .map(|s| (s.color, f32::from(s.spread_radius), s.inset))
            .collect()
    }

    #[test]
    fn focus_is_a_two_pixel_accent_text_ring_outside_a_two_pixel_gap() {
        for variant in [
            Variant::Primary,
            Variant::Quiet,
            Variant::Destructive,
            Variant::QuietDestructive,
        ] {
            for (on_surface, behind) in [(false, theme::COLOR_GROUND), (true, theme::COLOR_SURFACE)]
            {
                let shadows = rings(&focus_shadow(variant, on_surface));
                assert_eq!(
                    &shadows[..2],
                    [
                        (theme::COLOR_ACCENT_TEXT.into(), 4., false),
                        (behind.into(), 2., false),
                    ]
                );
            }
        }
    }

    #[test]
    fn a_quiet_destructive_button_keeps_its_broken_edge_when_focused() {
        let edge = (theme::COLOR_BROKEN_EDGE.into(), 1., true);
        assert_eq!(
            rings(&resting_shadow(Variant::QuietDestructive, true)),
            [edge]
        );
        assert!(rings(&focus_shadow(Variant::QuietDestructive, true)).contains(&edge));
    }

    #[test]
    fn only_the_filled_destructive_button_has_dark_text() {
        assert_eq!(Variant::Destructive.text(), theme::COLOR_ON_BROKEN);
        assert_eq!(Variant::QuietDestructive.text(), theme::COLOR_BROKEN);
    }

    #[test]
    fn a_quiet_button_keeps_its_hairline_when_focused() {
        assert_eq!(
            rings(&resting_shadow(Variant::Quiet, false)),
            [(theme::COLOR_HAIRLINE.into(), 1., true)]
        );
        assert!(rings(&focus_shadow(Variant::Quiet, false)).contains(&(
            theme::COLOR_HAIRLINE.into(),
            1.,
            true
        )));
        assert_eq!(focus_shadow(Variant::Primary, false).len(), 2);
    }

    #[test]
    fn a_primary_button_has_a_one_pixel_top_highlight_at_rest() {
        let [highlight] = resting_shadow(Variant::Primary, false).try_into().unwrap();
        assert!(highlight.inset);
        assert_eq!(highlight.offset, point(px(0.), px(1.)));
        assert_eq!(highlight.color, theme::COLOR_ON_ACCENT_KEY.into());
    }
}
