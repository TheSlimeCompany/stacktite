//! The sidebar, drawn to the "Nav · four items" board in Paper: the wordmark,
//! the four places with their shortcuts, and the foot.
//!
//! Each place is an item. The current place has the surface-hover fill and a
//! top highlight, with its label in medium ink: "you are here", not the accent
//! of a selection. Hovering another item gives it the surface fill and inks its
//! label and icon. Keyboard focus draws a 2px accent-text ring inside the
//! item, which replaces the highlight on the current one.
//!
//! The keyboard follows the board's rules: Tab reaches the nav, landing on
//! the current place; ↑ and ↓ move focus between items without opening them;
//! ↵ opens the focused one. Only one item is a tab stop at a time, so Tab
//! leaves the nav rather than walking through it.
//!
//! The foot keeps the board's layout: actions stacked at the bottom above the
//! status lines. Review, Import and Settings each join it when they do
//! something (Import with SLI-252, the others in a later release), so it holds
//! only the storage line for now.
//!
//! The board's window controls draw only on macOS, in a title bar merged into
//! the window. The app keeps the system title bar on every platform for now,
//! so the sidebar draws none.
//!
//! This module draws the sidebar and moves focus within it. Which place is
//! open belongs to the shell: a click or ↵ dispatches the same action as the
//! place's shortcut, so every way of opening a place takes one path.

use gpui::{
    App, BoxShadow, FocusHandle, IntoElement, KeyBinding, Pixels, RenderOnce, SharedString, Window,
    actions, div, point, prelude::*, px,
};

use crate::icon::Icon;
use crate::places::Place;
use crate::theme;

/// The key context the nav's arrow and Enter bindings live in.
pub const KEY_CONTEXT: &str = "Nav";

/// Size of the mark beside the wordmark, from the board's wordmark rule.
const MARK: Pixels = px(18.);
/// Size of the icon on the storage line, from the board.
const STATUS_ICON: Pixels = px(13.);

actions!(
    nav,
    [
        /// Moves keyboard focus to the item above.
        FocusAbove,
        /// Moves keyboard focus to the item below.
        FocusBelow,
        /// Opens the focused item's place.
        OpenFocused,
    ]
);

/// Registers the nav's keys: ↑, ↓ and ↵. Call it once at start-up.
pub fn bind_keys(cx: &mut App) {
    let context = Some(KEY_CONTEXT);
    cx.bind_keys([
        KeyBinding::new("up", FocusAbove, context),
        KeyBinding::new("down", FocusBelow, context),
        KeyBinding::new("enter", OpenFocused, context),
    ]);
}

/// The sidebar. The shell keeps the focus handles, one per place in
/// [`Place::ALL`] order, so focus survives from one frame to the next.
#[derive(IntoElement)]
pub struct Sidebar {
    current: Place,
    focus: [FocusHandle; 4],
}

impl Sidebar {
    /// A sidebar showing `current` as the open place.
    pub fn new(current: Place, focus: [FocusHandle; 4]) -> Self {
        Sidebar { current, focus }
    }
}

/// The place whose item has keyboard focus, if any.
fn focused_place(focus: &[FocusHandle; 4], window: &Window) -> Option<Place> {
    Place::ALL
        .into_iter()
        .zip(focus)
        .find_map(|(place, handle)| handle.is_focused(window).then_some(place))
}

/// The item Tab lands on: the focused one while the nav has focus, otherwise
/// the current place.
fn tab_stop(current: Place, focused: Option<Place>) -> Place {
    focused.unwrap_or(current)
}

impl RenderOnce for Sidebar {
    fn render(self, window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let focused = focused_place(&self.focus, window);
        let stop = tab_stop(self.current, focused);

        let move_focus = |step: fn(Place) -> Place| {
            let focus = self.focus.clone();
            move |window: &mut Window, cx: &mut App| {
                if let Some(place) = focused_place(&focus, window) {
                    window.focus(&focus[step(place).index()], cx);
                }
            }
        };
        let focus_above = move_focus(Place::above);
        let focus_below = move_focus(Place::below);
        let open_focused = {
            let focus = self.focus.clone();
            move |window: &mut Window, cx: &mut App| {
                if let Some(place) = focused_place(&focus, window) {
                    window.dispatch_action(place.open_action(), cx);
                }
            }
        };

        let nav = div()
            .key_context(KEY_CONTEXT)
            .on_action(move |_: &FocusAbove, window, cx| focus_above(window, cx))
            .on_action(move |_: &FocusBelow, window, cx| focus_below(window, cx))
            .on_action(move |_: &OpenFocused, window, cx| open_focused(window, cx))
            .flex()
            .flex_col()
            .gap(theme::SPACING_0_5)
            .children(
                Place::ALL
                    .into_iter()
                    .zip(&self.focus)
                    .map(|(place, handle)| {
                        item(place, place == self.current, place == stop, handle)
                    }),
            );

        div()
            .w(theme::CONTAINER_SIDEBAR)
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .gap(theme::SPACING_6)
            .py(theme::SPACING_4)
            .px(theme::SPACING_3)
            .bg(theme::COLOR_SIDEBAR)
            .border_r_1()
            .border_color(theme::COLOR_HAIRLINE)
            .child(wordmark())
            .child(nav)
            .child(foot())
    }
}

/// The mark in ink at 18px, a 4px gap, then "Stacktite" in JetBrains Mono at
/// title size. The board also tracks it +0.08em, which waits on GPUI.
fn wordmark() -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap(theme::SPACING_1)
        .px(theme::SPACING_2)
        .pt(theme::SPACING_2)
        .child(Icon::Mark.render(MARK, theme::COLOR_INK))
        .child(
            div()
                .font_family(theme::FONT_MONO)
                .text_size(theme::TEXT_TITLE)
                .line_height(theme::LEADING_WORDMARK)
                .text_color(theme::COLOR_INK)
                .child("Stacktite"),
        )
}

/// One place in the nav: icon, label and shortcut, 32px tall.
fn item(place: Place, current: bool, tab_stop: bool, focus: &FocusHandle) -> impl IntoElement {
    let group = SharedString::from(format!("nav-item-{}", place.digit()));
    let icon_colour = if current {
        theme::COLOR_INK
    } else {
        theme::COLOR_MUTED
    };
    let label_colour = if current {
        theme::COLOR_INK
    } else {
        theme::COLOR_INK_2
    };
    let label_weight = if current {
        theme::FONT_WEIGHT_MEDIUM
    } else {
        theme::FONT_WEIGHT_REGULAR
    };

    div()
        .id(("nav-item", place.index()))
        .group(group.clone())
        .track_focus(focus)
        .tab_index(0)
        .tab_stop(tab_stop)
        .h(theme::SPACING_ROW)
        .flex_none()
        .flex()
        .items_center()
        .gap(theme::SPACING_2_5)
        .px(theme::SPACING_2)
        .rounded(theme::RADIUS_MD)
        .when(current, |item| {
            item.bg(theme::COLOR_SURFACE_HOVER)
                .shadow(vec![top_highlight()])
        })
        .when(!current, |item| {
            item.hover(|style| style.bg(theme::COLOR_SURFACE))
        })
        .focus_visible(|style| style.shadow(vec![focus_ring()]))
        .on_click(move |_, window, cx| window.dispatch_action(place.open_action(), cx))
        .child(
            place
                .icon()
                .render(theme::SPACING_ICON, icon_colour)
                .group_hover(group.clone(), |style| style.text_color(theme::COLOR_INK)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(theme::TEXT_BODY)
                .line_height(theme::LEADING_BODY)
                .font_weight(label_weight)
                .text_color(label_colour)
                .group_hover(group, |style| style.text_color(theme::COLOR_INK))
                .child(place.title()),
        )
        .child(
            div()
                .flex_none()
                .min_w(theme::SPACING_6)
                .text_right()
                .text_size(theme::TEXT_META)
                .line_height(theme::LEADING_LABEL)
                .text_color(theme::COLOR_FAINT)
                .child(place.shortcut_label()),
        )
}

/// The foot: actions at the bottom, above a hairline and the status lines.
/// There are no actions yet; each joins the `actions` column, 2px apart, when
/// it does something.
fn foot() -> impl IntoElement {
    let actions = div().flex().flex_col().gap(theme::SPACING_0_5);
    let status = div()
        .flex()
        .flex_col()
        .gap(theme::SPACING_1)
        .pt(theme::SPACING_3)
        .border_t_1()
        .border_color(theme::COLOR_HAIRLINE)
        .child(storage_line());

    div()
        .flex_1()
        .flex()
        .flex_col()
        .justify_end()
        .gap(theme::SPACING_0_5)
        .child(actions)
        .child(status)
}

/// "Stored on this computer", which is all that is true today. The board
/// allows "Encrypted" only once database encryption ships.
fn storage_line() -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap(theme::SPACING_2)
        .px(theme::SPACING_2)
        .text_size(theme::TEXT_META)
        .line_height(theme::LEADING_LABEL)
        .text_color(theme::COLOR_FAINT)
        .child(Icon::Storage.render(STATUS_ICON, theme::COLOR_FAINT))
        .child("Stored on this computer")
}

/// The current item's 1px highlight along its top edge.
fn top_highlight() -> BoxShadow {
    BoxShadow {
        color: theme::COLOR_HIGHLIGHT.into(),
        offset: point(px(0.), px(1.)),
        blur_radius: px(0.),
        spread_radius: px(0.),
        inset: true,
    }
}

/// The 2px accent-text keyboard focus ring, inside the item.
fn focus_ring() -> BoxShadow {
    BoxShadow {
        color: theme::COLOR_ACCENT_TEXT.into(),
        offset: point(px(0.), px(0.)),
        blur_radius: px(0.),
        spread_radius: px(2.),
        inset: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tab_lands_on_the_current_place_until_the_nav_has_focus() {
        assert_eq!(tab_stop(Place::Trends, None), Place::Trends);
        assert_eq!(tab_stop(Place::Trends, Some(Place::Ledger)), Place::Ledger);
    }

    #[test]
    fn the_focus_ring_is_two_pixels_of_accent_text_inside_the_item() {
        let ring = focus_ring();
        assert!(ring.inset);
        assert_eq!(ring.spread_radius, px(2.));
        assert_eq!(ring.color, theme::COLOR_ACCENT_TEXT.into());
    }

    #[test]
    fn the_current_highlight_is_one_pixel_along_the_top() {
        let highlight = top_highlight();
        assert!(highlight.inset);
        assert_eq!(highlight.offset, point(px(0.), px(1.)));
        assert_eq!(highlight.spread_radius, px(0.));
    }
}
