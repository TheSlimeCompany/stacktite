//! The "nothing yet" empty state from the Empty state board in Paper: an icon
//! in a well, one plain sentence of fact as the title, and one sentence under
//! it. It sits on ground, where the content would be.
//!
//! The board allows at most one primary button under the text. None is drawn
//! yet, because no action that fills a place works yet, and the app never
//! shows a button that does nothing. Add it here when one does.
//!
//! This module draws only; the view that uses it decides when it shows.

use gpui::{App, IntoElement, Pixels, RenderOnce, SharedString, Window, div, prelude::*, px};

use crate::icon::Icon;
use crate::theme;

/// Width of the block, from the First run screen in Paper. The body wraps inside it.
const WIDTH: Pixels = px(440.);
/// Size of the round well behind the icon, from the Empty state board.
const WELL: Pixels = px(40.);
/// Size of the icon in the well, from the Empty state board.
const ICON: Pixels = px(18.);

/// A "nothing yet" empty state. Centre it in the space the content would fill.
#[derive(IntoElement)]
pub struct EmptyState {
    icon: Icon,
    title: SharedString,
    body: SharedString,
}

impl EmptyState {
    /// An empty state with `icon` in the well, `title` saying what is missing,
    /// and `body` saying what will fill it.
    pub fn new(icon: Icon, title: impl Into<SharedString>, body: impl Into<SharedString>) -> Self {
        EmptyState {
            icon,
            title: title.into(),
            body: body.into(),
        }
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
    }
}
