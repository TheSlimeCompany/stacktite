//! Buttons, drawn to the Buttons board in Paper: a primary (accent fill) for
//! the one next step on a surface, and a quiet one (hairline only) for
//! everything else.
//!
//! Both are [`theme::SPACING_CONTROL`] tall with a 13px label. Empty states
//! use the large size, [`theme::SPACING_CONTROL_LG`] with a 14px label
//! ([`Button::large`]); nothing else does. Hover darkens
//! the primary and gives the quiet one a surface fill; pressing goes one step
//! further. Keyboard focus draws the 2px accent-text ring outside the button,
//! with a 2px gap in the ground colour. A button with a key shows it: in a
//! cap at the primary's right edge, as faint text on a quiet one. The key is
//! only shown here; whoever owns the shortcut binds it.
//!
//! Labels are verbs that say what happens ("Add account"), never "OK".
//! A disabled button shows at [`theme::OPACITY_DISABLED`] and does nothing.
//!
//! The view that owns a button keeps its [`FocusHandle`], so focus survives
//! from one frame to the next. ↵ and space press a focused button. Call
//! [`bind_keys`] once at start-up.

use std::rc::Rc;

use gpui::{
    App, BoxShadow, ElementId, FocusHandle, Hsla, IntoElement, KeyBinding, RenderOnce,
    SharedString, Window, actions, div, point, prelude::*, px,
};

use crate::icon::Icon;
use crate::theme;

/// The key context a focused button's keys live in.
pub const KEY_CONTEXT: &str = "Button";

actions!(
    button,
    [
        /// Presses the focused button, as a click would.
        Press,
    ]
);

/// Registers ↵ and space for focused buttons. Call it once at start-up.
pub fn bind_keys(cx: &mut App) {
    let context = Some(KEY_CONTEXT);
    cx.bind_keys([
        KeyBinding::new("enter", Press, context),
        KeyBinding::new("space", Press, context),
    ]);
}

/// Which of the board's variants a button is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Variant {
    /// Accent fill, on-accent 13/500. One per surface, for the next step.
    Primary,
    /// Hairline only, ink-2 13. The default.
    Quiet,
}

type Handler = Rc<dyn Fn(&mut Window, &mut App)>;

/// A button. Build it with [`Button::primary`] or [`Button::quiet`].
#[derive(IntoElement)]
pub struct Button {
    id: ElementId,
    variant: Variant,
    label: SharedString,
    focus: FocusHandle,
    icon: Option<Icon>,
    key: Option<SharedString>,
    large: bool,
    disabled: bool,
    on_press: Option<Handler>,
}

impl Button {
    /// A primary button: the one next step on its surface.
    pub fn primary(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        focus: &FocusHandle,
    ) -> Self {
        Self::new(id, Variant::Primary, label, focus)
    }

    /// A quiet button, for every other action.
    pub fn quiet(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        focus: &FocusHandle,
    ) -> Self {
        Self::new(id, Variant::Quiet, label, focus)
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
            disabled: false,
            on_press: None,
        }
    }

    /// An icon before the label, 14px in muted, as on "Add an account".
    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    /// The key that also does this, shown after the label, such as "esc".
    pub fn key(mut self, key: impl Into<SharedString>) -> Self {
        self.key = Some(key.into());
        self
    }

    /// The large size, for the one primary in an empty state.
    pub fn large(mut self) -> Self {
        self.large = true;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// What a click, ↵ or space does.
    pub fn on_press(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_press = Some(Rc::new(handler));
        self
    }
}

/// Size of the icon before a label, from the "Add an account" button.
const ICON: gpui::Pixels = px(14.);
/// Height of the key cap on a primary button, from the board.
const KEY_CAP: gpui::Pixels = px(18.);
/// Height of the key cap on a large primary button, from the First run screen.
const KEY_CAP_LG: gpui::Pixels = px(20.);

impl RenderOnce for Button {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let primary = self.variant == Variant::Primary;
        let (fill, hover, pressed) = match self.variant {
            Variant::Primary => (
                Some(theme::COLOR_ACCENT),
                theme::COLOR_ACCENT_HOVER,
                theme::COLOR_ACCENT_PRESSED,
            ),
            Variant::Quiet => (None, theme::COLOR_SURFACE, theme::COLOR_SURFACE_HOVER),
        };
        let large = self.large;
        let key_cap = if large { KEY_CAP_LG } else { KEY_CAP };
        let key = self.key.map(|key| {
            if primary {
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
            .track_focus(&self.focus)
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
            .when(primary, |button| {
                button
                    .gap(theme::SPACING_2_5)
                    .pl(if large {
                        theme::SPACING_4
                    } else {
                        theme::SPACING_3_5
                    })
                    .pr(if has_key {
                        theme::SPACING_2
                    } else {
                        theme::SPACING_3_5
                    })
                    .font_weight(theme::FONT_WEIGHT_MEDIUM)
                    .text_color(theme::COLOR_ON_ACCENT)
            })
            .when(!primary, |button| {
                button
                    .gap(theme::SPACING_2)
                    .pl(theme::SPACING_3)
                    .pr(if has_key {
                        theme::SPACING_2_5
                    } else {
                        theme::SPACING_3
                    })
                    .text_color(theme::COLOR_INK_2)
            })
            .when_some(fill, |button, fill| button.bg(fill))
            .shadow(resting_shadow(self.variant))
            .children(self.icon.map(|icon| icon.render(ICON, theme::COLOR_MUTED)))
            .child(self.label)
            .children(key);

        if self.disabled {
            return button.opacity(theme::OPACITY_DISABLED);
        }
        let on_press = self.on_press;
        let on_key = on_press.clone();
        button
            .tab_index(0)
            .cursor_pointer()
            .hover(move |style| style.bg(hover))
            .active(move |style| style.bg(pressed))
            .focus_visible(move |style| style.shadow(focus_shadow(self.variant)))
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

/// A shadow with no blur or offset: an edge or a ring.
fn ring(colour: impl Into<Hsla>, spread: f32, inset: bool) -> BoxShadow {
    BoxShadow {
        color: colour.into(),
        offset: point(px(0.), px(0.)),
        blur_radius: px(0.),
        spread_radius: px(spread),
        inset,
    }
}

/// The shadows a button has at rest: the primary's 1px top highlight, the
/// quiet one's hairline edge.
fn resting_shadow(variant: Variant) -> Vec<BoxShadow> {
    match variant {
        Variant::Primary => vec![BoxShadow {
            offset: point(px(0.), px(1.)),
            ..ring(theme::COLOR_ON_ACCENT_KEY, 0., true)
        }],
        Variant::Quiet => vec![ring(theme::COLOR_HAIRLINE, 1., true)],
    }
}

/// The shadows of a focused button: the quiet one keeps its hairline, and
/// both get the 2px accent-text ring outside a 2px gap in ground. The ring
/// is listed first because GPUI paints later shadows on top, so the gap
/// covers its inner half.
fn focus_shadow(variant: Variant) -> Vec<BoxShadow> {
    let mut shadows = vec![
        ring(theme::COLOR_ACCENT_TEXT, 4., false),
        ring(theme::COLOR_GROUND, 2., false),
    ];
    if variant == Variant::Quiet {
        shadows.push(ring(theme::COLOR_HAIRLINE, 1., true));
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
        for variant in [Variant::Primary, Variant::Quiet] {
            let shadows = rings(&focus_shadow(variant));
            assert_eq!(
                &shadows[..2],
                [
                    (theme::COLOR_ACCENT_TEXT.into(), 4., false),
                    (theme::COLOR_GROUND.into(), 2., false),
                ]
            );
        }
    }

    #[test]
    fn a_quiet_button_keeps_its_hairline_when_focused() {
        assert_eq!(
            rings(&resting_shadow(Variant::Quiet)),
            [(theme::COLOR_HAIRLINE.into(), 1., true)]
        );
        assert!(rings(&focus_shadow(Variant::Quiet)).contains(&(
            theme::COLOR_HAIRLINE.into(),
            1.,
            true
        )));
        assert_eq!(focus_shadow(Variant::Primary).len(), 2);
    }

    #[test]
    fn a_primary_button_has_a_one_pixel_top_highlight_at_rest() {
        let [highlight] = resting_shadow(Variant::Primary).try_into().unwrap();
        assert!(highlight.inset);
        assert_eq!(highlight.offset, point(px(0.), px(1.)));
        assert_eq!(highlight.color, theme::COLOR_ON_ACCENT_KEY.into());
    }
}
