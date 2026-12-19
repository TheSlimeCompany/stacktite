use std::rc::Rc;

use gpui::{
    App, BoxShadow, ElementId, FocusHandle, Hsla, IntoElement, KeyBinding, RenderOnce,
    SharedString, Window, actions, div, point, prelude::*, px,
};

use crate::focus;
use crate::theme;

pub const KEY_CONTEXT: &str = "Segmented";

actions!(segmented, [SelectPrevious, SelectNext,]);

pub fn bind_keys(cx: &mut App) {
    let context = Some(KEY_CONTEXT);
    cx.bind_keys([
        KeyBinding::new("left", SelectPrevious, context),
        KeyBinding::new("right", SelectNext, context),
    ]);
}

type OnSelect = Rc<dyn Fn(usize, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct Segmented {
    id: ElementId,
    focus: FocusHandle,
    labels: Vec<SharedString>,
    selected: usize,
    on_select: OnSelect,
}

impl Segmented {
    pub fn new(
        id: impl Into<ElementId>,
        focus: &FocusHandle,
        labels: Vec<SharedString>,
        selected: usize,
        on_select: impl Fn(usize, &mut Window, &mut App) + 'static,
    ) -> Self {
        Segmented {
            id: id.into(),
            focus: focus.clone(),
            labels,
            selected,
            on_select: Rc::new(on_select),
        }
    }
}

fn step(selected: usize, len: usize, delta: isize) -> usize {
    let last = len.saturating_sub(1);
    selected.saturating_add_signed(delta).min(last)
}

impl RenderOnce for Segmented {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let len = self.labels.len();
        let selected = self.selected;
        let choose = {
            let on_select = self.on_select.clone();
            move |index: usize, window: &mut Window, cx: &mut App| {
                if index != selected {
                    on_select(index, window, cx);
                }
            }
        };
        let previous = choose.clone();
        let next = choose.clone();

        div()
            .id(self.id)
            .key_context(KEY_CONTEXT)
            .track_focus(focus::tab_stop(&self.focus, true))
            .on_action(move |_: &SelectPrevious, window, cx| {
                previous(step(selected, len, -1), window, cx)
            })
            .on_action(move |_: &SelectNext, window, cx| next(step(selected, len, 1), window, cx))
            .h(theme::SPACING_CONTROL)
            .flex_none()
            .flex()
            .items_center()
            .gap(theme::SPACING_0_5)
            .p(theme::SPACING_0_5)
            .rounded(theme::RADIUS_MD)
            .shadow(vec![edge()])
            .focus_visible(|style| style.shadow(focused_edge()))
            .text_size(theme::TEXT_LABEL)
            .line_height(theme::LEADING_LABEL)
            .children(self.labels.into_iter().enumerate().map(|(index, label)| {
                let chosen = index == selected;
                let choose = choose.clone();
                div()
                    .id(index)
                    .h_full()
                    .flex()
                    .items_center()
                    .px(theme::SPACING_2_5)
                    .rounded(theme::RADIUS_SM)
                    .cursor_pointer()
                    .when(chosen, |segment| {
                        segment
                            .bg(theme::COLOR_SURFACE_HOVER)
                            .shadow(vec![top_highlight()])
                            .text_color(theme::COLOR_INK)
                            .font_weight(theme::FONT_WEIGHT_MEDIUM)
                    })
                    .when(!chosen, |segment| {
                        segment
                            .text_color(theme::COLOR_INK_2)
                            .hover(|style| style.bg(theme::COLOR_SURFACE))
                    })
                    .on_click(move |_, window, cx| choose(index, window, cx))
                    .child(label)
            }))
    }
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

fn edge() -> BoxShadow {
    ring(theme::COLOR_HAIRLINE, 1., true)
}

fn focused_edge() -> Vec<BoxShadow> {
    vec![
        ring(theme::COLOR_ACCENT_TEXT, 4., false),
        ring(theme::COLOR_GROUND, 2., false),
        edge(),
    ]
}

fn top_highlight() -> BoxShadow {
    BoxShadow {
        offset: point(px(0.), px(1.)),
        ..ring(theme::COLOR_HIGHLIGHT, 0., true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arrows_move_one_segment_and_stop_at_the_ends() {
        assert_eq!(step(0, 4, 1), 1);
        assert_eq!(step(2, 4, -1), 1);
        assert_eq!(step(3, 4, 1), 3);
        assert_eq!(step(0, 4, -1), 0);
    }

    #[test]
    fn arrows_do_nothing_harmful_with_one_or_no_segments() {
        assert_eq!(step(0, 1, 1), 0);
        assert_eq!(step(0, 0, 1), 0);
        assert_eq!(step(0, 0, -1), 0);
    }

    #[test]
    fn focus_keeps_the_edge_and_adds_the_buttons_ring() {
        let shadows: Vec<_> = focused_edge()
            .iter()
            .map(|s| (s.color, f32::from(s.spread_radius), s.inset))
            .collect();
        assert_eq!(
            shadows,
            [
                (theme::COLOR_ACCENT_TEXT.into(), 4., false),
                (theme::COLOR_GROUND.into(), 2., false),
                (theme::COLOR_HAIRLINE.into(), 1., true),
            ]
        );
    }
}
