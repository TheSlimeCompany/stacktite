use gpui::{
    App, BoxShadow, Div, FocusHandle, IntoElement, KeyBinding, Pixels, RenderOnce, SharedString,
    Window, actions, div, point, prelude::*, px,
};

use crate::button;
use crate::focus;
use crate::icon::Icon;
use crate::money;
use crate::places::Place;
use crate::theme;
use crate::window_frame;
use crate::{IMPORT_KEY, ImportFile, OpenReview, OpenSettings, SETTINGS_KEY};

pub const KEY_CONTEXT: &str = "Nav";

const MARK: Pixels = px(18.);
const STATUS_ICON: Pixels = px(13.);

actions!(nav, [FocusAbove, FocusBelow, OpenFocused,]);

pub fn bind_keys(cx: &mut App) {
    let context = Some(KEY_CONTEXT);
    cx.bind_keys([
        KeyBinding::new("up", FocusAbove, context),
        KeyBinding::new("down", FocusBelow, context),
        KeyBinding::new("enter", OpenFocused, context),
    ]);
}

#[derive(IntoElement)]
pub struct Sidebar {
    current: Place,
    focus: [FocusHandle; 4],
    review: FocusHandle,
    to_review: usize,
    import: FocusHandle,
    import_failure: Option<SharedString>,
    settings: FocusHandle,
}

impl Sidebar {
    pub fn new(
        current: Place,
        focus: [FocusHandle; 4],
        review: FocusHandle,
        import: FocusHandle,
        settings: FocusHandle,
    ) -> Self {
        Sidebar {
            current,
            focus,
            review,
            to_review: 0,
            import,
            import_failure: None,
            settings,
        }
    }

    pub fn to_review(mut self, count: usize) -> Self {
        self.to_review = count;
        self
    }

    pub fn import_failure(mut self, failure: Option<SharedString>) -> Self {
        self.import_failure = failure;
        self
    }
}

fn focused_place(focus: &[FocusHandle; 4], window: &Window) -> Option<Place> {
    Place::ALL
        .into_iter()
        .zip(focus)
        .find_map(|(place, handle)| handle.is_focused(window).then_some(place))
}

fn tab_stops(current: Place, focused: Option<Place>) -> [bool; 4] {
    let stop = focused.unwrap_or(current);
    Place::ALL.map(|place| place == stop)
}

impl RenderOnce for Sidebar {
    fn render(self, window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let focused = focused_place(&self.focus, window);
        let stops = tab_stops(self.current, focused);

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

        let items = Place::ALL
            .into_iter()
            .zip(&self.focus)
            .zip(stops)
            .map(|((place, handle), stop)| item(place, place == self.current, stop, handle));
        let nav = div()
            .key_context(KEY_CONTEXT)
            .on_action(move |_: &FocusAbove, window, cx| focus_above(window, cx))
            .on_action(move |_: &FocusBelow, window, cx| focus_below(window, cx))
            .on_action(move |_: &OpenFocused, window, cx| open_focused(window, cx))
            .flex()
            .flex_col()
            .gap(theme::SPACING_0_5)
            .children(items);

        let corners = window_frame::corners(window);
        div()
            .w(theme::CONTAINER_SIDEBAR)
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .gap(theme::SPACING_6)
            .py(theme::SPACING_4)
            .px(theme::SPACING_3)
            .rounded_tl(corners.top_left)
            .rounded_bl(corners.bottom_left)
            .bg(theme::COLOR_SIDEBAR)
            .border_r_1()
            .border_color(theme::COLOR_HAIRLINE)
            .child(div().h(window_frame::CONTROLS_HEIGHT).flex_none())
            .child(wordmark())
            .child(nav)
            .child(foot(&self))
    }
}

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

fn item(place: Place, current: bool, tab_stop: bool, handle: &FocusHandle) -> impl IntoElement {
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
        .track_focus(focus::tab_stop(handle, tab_stop))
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
}

fn foot(sidebar: &Sidebar) -> impl IntoElement + use<> {
    let actions = div()
        .flex()
        .flex_col()
        .gap(theme::SPACING_0_5)
        .child(action(
            "open-review",
            Icon::Review,
            "Review",
            review_count(sidebar.to_review),
            &sidebar.review,
            |window, cx| window.dispatch_action(Box::new(OpenReview), cx),
        ))
        .child(action(
            "import-a-file",
            Icon::Import,
            "Import a file",
            Some(key_label(IMPORT_KEY)),
            &sidebar.import,
            |window, cx| window.dispatch_action(Box::new(ImportFile), cx),
        ))
        .children(sidebar.import_failure.clone().map(|failure| {
            div()
                .px(theme::SPACING_2)
                .pb(theme::SPACING_2)
                .text_size(theme::TEXT_META)
                .line_height(theme::LEADING_LABEL)
                .text_color(theme::COLOR_BROKEN)
                .child(failure)
        }))
        .child(action(
            "open-settings",
            Icon::Settings,
            "Settings",
            Some(key_label(SETTINGS_KEY)),
            &sidebar.settings,
            |window, cx| window.dispatch_action(Box::new(OpenSettings), cx),
        ));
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

fn action<Run: Fn(&mut Window, &mut App) + 'static>(
    id: &'static str,
    icon: Icon,
    label: &'static str,
    aside: Option<Div>,
    handle: &FocusHandle,
    run: Run,
) -> impl IntoElement + use<Run> {
    let run = std::rc::Rc::new(run);
    let on_key = run.clone();
    div()
        .id(id)
        .group(id)
        .key_context(button::KEY_CONTEXT)
        .track_focus(focus::tab_stop(handle, true))
        .h(theme::SPACING_ROW)
        .flex_none()
        .flex()
        .items_center()
        .gap(theme::SPACING_2_5)
        .px(theme::SPACING_2)
        .rounded(theme::RADIUS_MD)
        .cursor_pointer()
        .hover(|style| style.bg(theme::COLOR_SURFACE))
        .focus_visible(|style| style.shadow(vec![focus_ring()]))
        .on_click(move |_, window, cx| run(window, cx))
        .on_action(move |_: &button::Press, window, cx| on_key(window, cx))
        .child(
            icon.render(theme::SPACING_ICON, theme::COLOR_MUTED)
                .group_hover(id, |style| style.text_color(theme::COLOR_INK)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(theme::TEXT_BODY)
                .line_height(theme::LEADING_BODY)
                .text_color(theme::COLOR_INK_2)
                .group_hover(id, |style| style.text_color(theme::COLOR_INK))
                .child(label),
        )
        .children(aside)
}

fn aside() -> Div {
    div()
        .flex_none()
        .text_size(theme::TEXT_META)
        .line_height(theme::LEADING_LABEL)
}

fn key_label(key: &'static str) -> Div {
    aside().text_color(theme::COLOR_FAINT).child(key)
}

fn review_count(count: usize) -> Option<Div> {
    (count > 0).then(|| {
        aside()
            .font_weight(theme::FONT_WEIGHT_MEDIUM)
            .text_color(theme::COLOR_ATTENTION)
            .child(money::group(&count.to_string()))
    })
}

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

fn top_highlight() -> BoxShadow {
    BoxShadow {
        color: theme::COLOR_HIGHLIGHT.into(),
        offset: point(px(0.), px(1.)),
        blur_radius: px(0.),
        spread_radius: px(0.),
        inset: true,
    }
}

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
        assert_eq!(tab_stops(Place::Trends, None), [false, false, true, false]);
        assert_eq!(
            tab_stops(Place::Trends, Some(Place::Ledger)),
            [false, true, false, false]
        );
    }

    #[test]
    fn the_nav_is_always_exactly_one_tab_stop() {
        for current in Place::ALL {
            for focused in Place::ALL.map(Some).into_iter().chain([None]) {
                let stops = tab_stops(current, focused);
                assert_eq!(stops.iter().filter(|stop| **stop).count(), 1);
            }
        }
    }

    #[test]
    fn nothing_to_review_shows_no_count() {
        assert!(review_count(0).is_none());
        assert!(review_count(1).is_some());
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
