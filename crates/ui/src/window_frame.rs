// https://app.paper.design/file/01M9KXSZTZJCSFPMXKHQN434RN/PaC/aGRD

use std::time::{Duration, Instant};

use gpui::{
    AccessibleAction, AnyElement, App, Bounds, BoxShadow, Corners, CursorStyle, Decorations, Div,
    IntoElement, MouseButton, Pixels, RenderOnce, ResizeEdge, Role, Stateful, Tiling,
    TitlebarOptions, Window, WindowBounds, WindowControlArea, WindowControls, WindowDecorations,
    WindowOptions, div, point, prelude::*, px, rgba,
};

use crate::icon::Icon;
use crate::theme;

pub(crate) const CONTROLS_HEIGHT: Pixels = px(14.);

const DOT: Pixels = px(12.);
const MARGIN: Pixels = theme::SPACING_2_5;
const CORNER_GRIP: Pixels = theme::SPACING_TICK;
const FIRST_PRESS_LASTS: Duration = Duration::from_secs(1);
const CONTROLS: &str = "window-controls";

pub(crate) fn options(bounds: Bounds<Pixels>) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions {
            appears_transparent: true,
            ..Default::default()
        }),
        app_owns_titlebar_drag: true,
        window_decorations: Some(WindowDecorations::Client),
        ..Default::default()
    }
}

#[cfg(target_os = "macos")]
pub(crate) fn hide_system_controls(window: &Window) {
    window.set_native_titlebar_visibility(false);
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn hide_system_controls(_window: &Window) {}

pub(crate) fn corners(window: &Window) -> Corners<Pixels> {
    match window.window_decorations() {
        Decorations::Server => Corners::default(),
        Decorations::Client { tiling } => corner_radii(tiling),
    }
}

fn corner_radii(tiling: Tiling) -> Corners<Pixels> {
    let radius = |tiled: bool| {
        if tiled { px(0.) } else { theme::RADIUS_WINDOW }
    };
    Corners {
        top_left: radius(tiling.top || tiling.left),
        top_right: radius(tiling.top || tiling.right),
        bottom_right: radius(tiling.bottom || tiling.right),
        bottom_left: radius(tiling.bottom || tiling.left),
    }
}

pub(crate) fn round<E: Styled>(element: E, radii: Corners<Pixels>) -> E {
    element
        .rounded_tl(radii.top_left)
        .rounded_tr(radii.top_right)
        .rounded_br(radii.bottom_right)
        .rounded_bl(radii.bottom_left)
}

pub(crate) fn frame(content: Div, window: &mut Window) -> AnyElement {
    let Decorations::Client { tiling } = window.window_decorations() else {
        return content.into_any_element();
    };
    window.set_client_inset(MARGIN);
    let radii = corner_radii(tiling);
    let outline = round(div(), radii)
        .absolute()
        .inset_0()
        .border_color(theme::COLOR_HAIRLINE_STRONG)
        .when(!tiling.top, |outline| outline.border_t_1())
        .when(!tiling.right, |outline| outline.border_r_1())
        .when(!tiling.bottom, |outline| outline.border_b_1())
        .when(!tiling.left, |outline| outline.border_l_1());

    div()
        .size_full()
        .relative()
        .when(!tiling.top, |frame| frame.pt(MARGIN))
        .when(!tiling.right, |frame| frame.pr(MARGIN))
        .when(!tiling.bottom, |frame| frame.pb(MARGIN))
        .when(!tiling.left, |frame| frame.pl(MARGIN))
        .child(
            round(content, radii)
                .overflow_hidden()
                .shadow(vec![window_shadow()])
                .child(outline),
        )
        .children(
            EDGES
                .into_iter()
                .filter(|edge| can_resize(*edge, tiling))
                .map(grip),
        )
        .into_any_element()
}

const EDGES: [ResizeEdge; 8] = [
    ResizeEdge::Top,
    ResizeEdge::Right,
    ResizeEdge::Bottom,
    ResizeEdge::Left,
    ResizeEdge::TopLeft,
    ResizeEdge::TopRight,
    ResizeEdge::BottomRight,
    ResizeEdge::BottomLeft,
];

fn can_resize(edge: ResizeEdge, tiling: Tiling) -> bool {
    match edge {
        ResizeEdge::Top => !tiling.top,
        ResizeEdge::Right => !tiling.right,
        ResizeEdge::Bottom => !tiling.bottom,
        ResizeEdge::Left => !tiling.left,
        ResizeEdge::TopLeft => !(tiling.top || tiling.left),
        ResizeEdge::TopRight => !(tiling.top || tiling.right),
        ResizeEdge::BottomRight => !(tiling.bottom || tiling.right),
        ResizeEdge::BottomLeft => !(tiling.bottom || tiling.left),
    }
}

fn grip(edge: ResizeEdge) -> impl IntoElement {
    let grip = div().absolute().occlude();
    let grip = match edge {
        ResizeEdge::Top => grip.top_0().left_0().right_0().h(MARGIN),
        ResizeEdge::Right => grip.top_0().bottom_0().right_0().w(MARGIN),
        ResizeEdge::Bottom => grip.bottom_0().left_0().right_0().h(MARGIN),
        ResizeEdge::Left => grip.top_0().bottom_0().left_0().w(MARGIN),
        ResizeEdge::TopLeft => grip.top_0().left_0().size(CORNER_GRIP),
        ResizeEdge::TopRight => grip.top_0().right_0().size(CORNER_GRIP),
        ResizeEdge::BottomRight => grip.bottom_0().right_0().size(CORNER_GRIP),
        ResizeEdge::BottomLeft => grip.bottom_0().left_0().size(CORNER_GRIP),
    };
    let cursor = match edge {
        ResizeEdge::Top | ResizeEdge::Bottom => CursorStyle::ResizeUpDown,
        ResizeEdge::Left | ResizeEdge::Right => CursorStyle::ResizeLeftRight,
        ResizeEdge::TopLeft | ResizeEdge::BottomRight => CursorStyle::ResizeUpLeftDownRight,
        ResizeEdge::TopRight | ResizeEdge::BottomLeft => CursorStyle::ResizeUpRightDownLeft,
    };
    grip.cursor(cursor)
        .on_mouse_down(MouseButton::Left, move |_, window, _| {
            window.start_window_resize(edge)
        })
}

fn window_shadow() -> BoxShadow {
    BoxShadow {
        color: rgba(0x00000066).into(),
        offset: point(px(0.), px(0.)),
        blur_radius: MARGIN / 2.,
        spread_radius: px(0.),
        inset: false,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Control {
    Close,
    Minimise,
    Maximise,
}

impl Control {
    const ALL: [Control; 3] = [Control::Close, Control::Minimise, Control::Maximise];

    fn works_with(self, controls: WindowControls) -> bool {
        match self {
            Control::Close => true,
            Control::Minimise => controls.minimize,
            Control::Maximise => controls.maximize,
        }
    }

    fn id(self) -> &'static str {
        match self {
            Control::Close => "window-close",
            Control::Minimise => "window-minimise",
            Control::Maximise => "window-maximise",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Control::Close => "Close window",
            Control::Minimise => "Minimise window",
            Control::Maximise => "Maximise window",
        }
    }

    fn icon(self) -> Icon {
        match self {
            Control::Close => Icon::WindowClose,
            Control::Minimise => Icon::WindowMinimise,
            Control::Maximise => Icon::WindowMaximise,
        }
    }

    fn area(self) -> WindowControlArea {
        match self {
            Control::Close => WindowControlArea::Close,
            Control::Minimise => WindowControlArea::Min,
            Control::Maximise => WindowControlArea::Max,
        }
    }

    fn run(self, window: &mut Window) {
        match self {
            Control::Close => window.remove_window(),
            Control::Minimise => window.minimize_window(),
            Control::Maximise if cfg!(target_os = "macos") || window.is_fullscreen() => {
                window.toggle_fullscreen()
            }
            Control::Maximise => window.zoom_window(),
        }
    }
}

#[derive(IntoElement)]
pub(crate) struct TitleStrip {
    sheet_top: Option<Pixels>,
}

impl TitleStrip {
    pub(crate) fn new() -> Self {
        TitleStrip { sheet_top: None }
    }

    pub(crate) fn above_sheet(mut self, sheet_top: Option<Pixels>) -> Self {
        self.sheet_top = sheet_top;
        self
    }
}

impl RenderOnce for TitleStrip {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let strip = div()
            .id("title-strip")
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .h(self.sheet_top.unwrap_or(theme::SPACING_TITLE_AREA))
            .window_control_area(WindowControlArea::Drag);
        if cfg!(target_os = "windows") {
            strip
        } else {
            drags_the_window(strip, window, cx)
        }
    }
}

fn double_clicked(click_count: usize, first_press: Option<Instant>, now: Instant) -> bool {
    click_count == 2
        && first_press.is_some_and(|first| now.duration_since(first) < FIRST_PRESS_LASTS)
}

fn drags_the_window(strip: Stateful<Div>, window: &mut Window, cx: &mut App) -> Stateful<Div> {
    let pressed = window.use_keyed_state("title-strip-pressed", cx, |_, _| false);
    let first_press = window.use_keyed_state("title-strip-first-press", cx, |_, _| None);
    let record_first_press = first_press.clone();
    let set_pressed = |value: bool| {
        let pressed = pressed.clone();
        move |cx: &mut App| pressed.update(cx, |pressed, _| *pressed = value)
    };
    let (press, release, release_outside) =
        (set_pressed(true), set_pressed(false), set_pressed(false));
    strip
        .on_mouse_down(MouseButton::Left, move |event, _, cx| {
            press(cx);
            if event.click_count == 1 {
                record_first_press.update(cx, |first, _| *first = Some(Instant::now()));
            }
        })
        .on_mouse_up(MouseButton::Left, move |_, _, cx| release(cx))
        .on_mouse_up_out(MouseButton::Left, move |_, _, cx| release_outside(cx))
        .on_mouse_move(move |event, window, cx| {
            let pressed = pressed.update(cx, |pressed, _| std::mem::take(pressed));
            if pressed && event.pressed_button == Some(MouseButton::Left) {
                window.start_window_move();
            }
        })
        .on_click(move |event, window, cx| {
            let first_press = *first_press.read(cx);
            if !double_clicked(event.click_count(), first_press, Instant::now()) {
                return;
            }
            if cfg!(target_os = "macos") {
                window.titlebar_double_click();
            } else if window.window_controls().maximize && !window.is_fullscreen() {
                window.zoom_window();
            }
        })
        .on_mouse_down(MouseButton::Right, |event, window, _| {
            if window.window_controls().window_menu {
                window.show_window_menu(event.position);
            }
        })
}

pub(crate) fn controls(under_scrim: bool, supported: WindowControls) -> impl IntoElement {
    div()
        .id(CONTROLS)
        .group(CONTROLS)
        .occlude()
        .absolute()
        .top(theme::SPACING_3)
        .left(theme::SPACING_4)
        .flex()
        .when(under_scrim, |controls| {
            controls
                .opacity(1. - theme::COLOR_SCRIM.a)
                .hover(|style| style.opacity(1.))
        })
        .children(
            Control::ALL
                .into_iter()
                .filter(|control| control.works_with(supported))
                .map(button),
        )
}

fn button(control: Control) -> impl IntoElement {
    let id = control.id();
    div()
        .id(id)
        .group(id)
        .role(Role::Button)
        .aria_label(control.label())
        .window_control_area(control.area())
        .w(DOT + theme::SPACING_2)
        .h(theme::SPACING_6)
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .when(!cfg!(target_os = "windows"), |button| {
            button.on_click(move |_, window, _| control.run(window))
        })
        .on_a11y_action(AccessibleAction::Click, move |_, window, _| {
            control.run(window)
        })
        .child(
            div()
                .size(DOT)
                .flex_none()
                .rounded(theme::RADIUS_FULL)
                .bg(theme::COLOR_WINDOW_CONTROL)
                .group_hover(id, |style| style.bg(theme::COLOR_INDICATOR))
                .child(
                    control
                        .icon()
                        .render(DOT, theme::COLOR_INK)
                        .opacity(0.)
                        .group_hover(CONTROLS, |style| style.opacity(1.)),
                ),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    const SNAPPED_LEFT: Tiling = Tiling {
        top: true,
        left: true,
        right: false,
        bottom: true,
    };

    fn offered(controls: WindowControls) -> Vec<Control> {
        Control::ALL
            .into_iter()
            .filter(|control| control.works_with(controls))
            .collect()
    }

    fn resizable(tiling: Tiling) -> Vec<ResizeEdge> {
        EDGES
            .into_iter()
            .filter(|edge| can_resize(*edge, tiling))
            .collect()
    }

    #[test]
    fn the_app_draws_its_own_frame_on_every_system() {
        let options = options(Bounds::default());
        assert!(options.titlebar.unwrap().appears_transparent);
        assert!(options.app_owns_titlebar_drag);
        assert_eq!(options.window_decorations, Some(WindowDecorations::Client));
    }

    #[test]
    fn close_comes_first_then_minimise_then_maximise() {
        assert_eq!(
            offered(WindowControls::default()),
            [Control::Close, Control::Minimise, Control::Maximise]
        );
    }

    #[test]
    fn a_control_the_desktop_cannot_carry_out_is_left_out_but_close_never_is() {
        let none = WindowControls {
            fullscreen: false,
            maximize: false,
            minimize: false,
            window_menu: false,
        };
        assert_eq!(offered(none), [Control::Close]);
        assert_eq!(
            offered(WindowControls {
                maximize: true,
                ..none
            }),
            [Control::Close, Control::Maximise]
        );
    }

    #[test]
    fn a_floating_window_is_rounded_and_resizes_from_every_edge() {
        let floating = Tiling::default();
        assert_eq!(corner_radii(floating), Corners::all(theme::RADIUS_WINDOW));
        assert_eq!(resizable(floating), EDGES);
    }

    #[test]
    fn a_maximised_window_is_square_and_has_no_grips() {
        let maximised = Tiling::tiled();
        assert_eq!(corner_radii(maximised), Corners::default());
        assert!(resizable(maximised).is_empty());
    }

    #[test]
    fn a_window_snapped_to_one_side_resizes_only_from_its_free_edge() {
        assert_eq!(corner_radii(SNAPPED_LEFT), Corners::default());
        assert_eq!(resizable(SNAPPED_LEFT), [ResizeEdge::Right]);
    }

    #[test]
    fn a_double_click_counts_only_when_the_strip_took_its_first_press() {
        let now = Instant::now();
        assert!(double_clicked(2, Some(now), now));
        assert!(!double_clicked(1, Some(now), now));
        assert!(!double_clicked(2, None, now));
        assert!(!double_clicked(2, Some(now), now + FIRST_PRESS_LASTS));
    }
}
