use gpui::{App, IntoElement, Pixels, RenderOnce, SharedString, Window, div, prelude::*, px};

use crate::button::Button;
use crate::icon::Icon;
use crate::theme;

const WIDTH: Pixels = px(440.);
const WELL: Pixels = px(40.);
const ICON: Pixels = px(18.);

#[derive(IntoElement)]
pub struct EmptyState {
    icon: Icon,
    title: SharedString,
    body: SharedString,
    place: Option<SharedString>,
    actions: Vec<Button>,
}

impl EmptyState {
    pub fn new(icon: Icon, title: impl Into<SharedString>, body: impl Into<SharedString>) -> Self {
        EmptyState {
            icon,
            title: title.into(),
            body: body.into(),
            place: None,
            actions: Vec::new(),
        }
    }

    pub fn place(mut self, place: impl Into<SharedString>) -> Self {
        self.place = Some(place.into());
        self
    }

    pub fn action(mut self, button: Button) -> Self {
        self.actions.push(button.large());
        self
    }
}

impl RenderOnce for EmptyState {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        div()
            .w(WIDTH)
            .flex()
            .flex_col()
            .items_center()
            .gap(theme::SPACING_4)
            .child(
                div()
                    .size(WELL)
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(theme::RADIUS_FULL)
                    .bg(theme::COLOR_TRACK)
                    .child(self.icon.render(ICON, theme::COLOR_INK_2)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(theme::SPACING_1_5)
                    .child(
                        div()
                            .text_color(theme::COLOR_INK)
                            .text_size(theme::TEXT_TITLE)
                            .line_height(theme::LEADING_TITLE)
                            .font_weight(theme::FONT_WEIGHT_MEDIUM)
                            .child(self.title),
                    )
                    .child(
                        div()
                            .text_color(theme::COLOR_MUTED)
                            .text_size(theme::TEXT_LABEL)
                            .line_height(theme::LEADING_BODY)
                            .text_center()
                            .child(self.body),
                    ),
            )
            .children(self.place.map(|place| {
                div()
                    .max_w_full()
                    .text_color(theme::COLOR_FAINT)
                    .font_family(theme::FONT_MONO)
                    .text_size(theme::TEXT_CODE)
                    .line_height(theme::LEADING_CODE)
                    .text_center()
                    .child(place)
            }))
            .when(!self.actions.is_empty(), |state| {
                state.child(
                    div()
                        .pt(theme::SPACING_2)
                        .flex()
                        .gap(theme::SPACING_3)
                        .children(self.actions),
                )
            })
    }
}
