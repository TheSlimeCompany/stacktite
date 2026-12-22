use gpui::{
    App, BoxShadow, Context, EventEmitter, FocusHandle, Focusable, FontWeight, Hsla, IntoElement,
    KeyBinding, MouseButton, Pixels, SharedString, Subscription, Window, actions, anchored,
    deferred, div, point, prelude::*, px, rgba,
};

use crate::focus;
use crate::icon::Icon;
use crate::theme;

pub const KEY_CONTEXT: &str = "Select";
pub const MENU_KEY_CONTEXT: &str = "SelectMenu";

const CHEVRON: Pixels = px(12.);
const CONTROL_GAP: Pixels = theme::SPACING_1_5;
const CONTROL_LEFT: Pixels = theme::SPACING_2_5;
const CONTROL_RIGHT: Pixels = theme::SPACING_2;

actions!(
    select,
    [OpenMenu, HighlightPrevious, HighlightNext, Pick, CloseMenu,]
);

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys(key_bindings());
}

fn key_bindings() -> Vec<KeyBinding> {
    let closed = Some(KEY_CONTEXT);
    let open = Some(MENU_KEY_CONTEXT);
    vec![
        KeyBinding::new("enter", OpenMenu, closed),
        KeyBinding::new("space", OpenMenu, closed),
        KeyBinding::new("down", OpenMenu, closed),
        KeyBinding::new("up", HighlightPrevious, open),
        KeyBinding::new("down", HighlightNext, open),
        KeyBinding::new("enter", Pick, open),
        KeyBinding::new("space", Pick, open),
        KeyBinding::new("escape", CloseMenu, open),
    ]
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectOption {
    pub label: SharedString,
    pub detail: Option<SharedString>,
    pub faint: bool,
}

impl SelectOption {
    pub fn new(label: impl Into<SharedString>) -> Self {
        SelectOption {
            label: label.into(),
            detail: None,
            faint: false,
        }
    }

    pub fn detail(mut self, detail: impl Into<SharedString>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    pub fn faint(mut self) -> Self {
        self.faint = true;
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Menu {
    highlighted: usize,
}

impl Menu {
    pub fn open(chosen: Option<usize>, len: usize) -> Option<Menu> {
        (len > 0).then(|| Menu {
            highlighted: chosen.filter(|&index| index < len).unwrap_or(0),
        })
    }

    pub fn highlighted(self) -> usize {
        self.highlighted
    }

    pub fn step(self, delta: isize, len: usize) -> Menu {
        Menu {
            highlighted: self
                .highlighted
                .saturating_add_signed(delta)
                .min(len.saturating_sub(1)),
        }
    }

    pub fn hover(self, index: usize, len: usize) -> Menu {
        if index < len {
            Menu { highlighted: index }
        } else {
            self
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct TextWidths {
    label: Pixels,
    detail: Option<Pixels>,
}

impl TextWidths {
    fn total(self) -> Pixels {
        let detail = self
            .detail
            .map_or(px(0.), |detail| CONTROL_GAP + detail.ceil());
        self.label.ceil() + detail
    }
}

fn control_width(texts: impl IntoIterator<Item = TextWidths>, min_width: Pixels) -> Pixels {
    let widest = texts
        .into_iter()
        .map(TextWidths::total)
        .fold(px(0.), Pixels::max);
    (CONTROL_LEFT + widest + CONTROL_GAP + CHEVRON + CONTROL_RIGHT)
        .max(min_width)
        .min(theme::CONTAINER_FIELD)
}

fn text_width(text: &SharedString, weight: FontWeight, window: &Window) -> Pixels {
    let mut style = window.text_style();
    style.font_weight = weight;
    window
        .text_system()
        .layout_line(
            text.clone(),
            theme::TEXT_LABEL,
            &[style.to_run(text.len())],
            None,
        )
        .width
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectEvent {
    Chosen(usize),
}

pub struct Select {
    focus: FocusHandle,
    options: Vec<SelectOption>,
    chosen: Option<usize>,
    placeholder: SharedString,
    menu: Option<Menu>,
    closed_by_press: bool,
    disabled: bool,
    min_width: Pixels,
    regular: bool,
    _blur: Subscription,
}

impl EventEmitter<SelectEvent> for Select {}

impl Focusable for Select {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Select {
    pub fn new(
        placeholder: impl Into<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        let blur = cx.on_blur(&focus, window, |_: &mut Select, window, cx| {
            cx.defer_in(window, |select, _window, cx| select.close(cx));
        });
        Select {
            focus,
            options: Vec::new(),
            chosen: None,
            placeholder: placeholder.into(),
            menu: None,
            closed_by_press: false,
            disabled: false,
            min_width: px(0.),
            regular: false,
            _blur: blur,
        }
    }

    pub fn with_min_width(mut self, min_width: Pixels) -> Self {
        self.min_width = min_width;
        self
    }

    pub fn regular(mut self) -> Self {
        self.regular = true;
        self
    }

    pub fn set_options(
        &mut self,
        options: Vec<SelectOption>,
        chosen: Option<usize>,
        cx: &mut Context<Self>,
    ) {
        self.chosen = chosen.filter(|&index| index < options.len());
        self.options = options;
        self.menu = None;
        cx.notify();
    }

    pub fn chosen(&self) -> Option<usize> {
        self.chosen
    }

    pub fn set_chosen(&mut self, index: Option<usize>, cx: &mut Context<Self>) {
        let index = index.filter(|&index| index < self.options.len());
        if self.chosen != index {
            self.chosen = index;
            cx.notify();
        }
    }

    pub fn set_disabled(&mut self, disabled: bool, cx: &mut Context<Self>) {
        if self.disabled != disabled {
            self.disabled = disabled;
            if disabled {
                self.menu = None;
            }
            cx.notify();
        }
    }

    fn open(&mut self, cx: &mut Context<Self>) {
        if self.disabled || self.menu.is_some() {
            return;
        }
        self.menu = Menu::open(self.chosen, self.options.len());
        cx.notify();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if self.menu.take().is_some() {
            cx.notify();
        }
    }

    fn step(&mut self, delta: isize, cx: &mut Context<Self>) {
        if let Some(menu) = self.menu {
            self.menu = Some(menu.step(delta, self.options.len()));
            cx.notify();
        }
    }

    fn hover(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(menu) = self.menu {
            let hovered = menu.hover(index, self.options.len());
            if hovered != menu {
                self.menu = Some(hovered);
                cx.notify();
            }
        }
    }

    fn choose(&mut self, index: usize, cx: &mut Context<Self>) {
        self.menu = None;
        if index < self.options.len() && self.chosen != Some(index) {
            self.chosen = Some(index);
            cx.emit(SelectEvent::Chosen(index));
        }
        cx.notify();
    }

    fn pick(&mut self, cx: &mut Context<Self>) {
        if let Some(menu) = self.menu {
            self.choose(menu.highlighted(), cx);
        }
    }

    fn weight(&self, option: &SelectOption) -> FontWeight {
        if self.regular || option.faint {
            theme::FONT_WEIGHT_REGULAR
        } else {
            theme::FONT_WEIGHT_MEDIUM
        }
    }

    fn width(&self, window: &Window) -> Pixels {
        let options = self.options.iter().map(|option| TextWidths {
            label: text_width(&option.label, self.weight(option), window),
            detail: option
                .detail
                .as_ref()
                .map(|detail| text_width(detail, theme::FONT_WEIGHT_REGULAR, window)),
        });
        let placeholder = self.chosen.is_none().then(|| TextWidths {
            label: text_width(&self.placeholder, theme::FONT_WEIGHT_REGULAR, window),
            detail: None,
        });
        control_width(options.chain(placeholder), self.min_width)
    }

    fn render_menu(&self, menu: Menu, cx: &mut Context<Self>) -> impl IntoElement {
        let options = self.options.iter().enumerate().map(|(index, option)| {
            let highlighted = index == menu.highlighted();
            let chosen = Some(index) == self.chosen;
            div()
                .id(("select-option", index))
                .h(theme::SPACING_CONTROL)
                .flex_none()
                .flex()
                .items_center()
                .gap(theme::SPACING_2)
                .px(theme::SPACING_2)
                .rounded(theme::RADIUS_SM)
                .cursor_pointer()
                .when(highlighted, |option| option.bg(theme::COLOR_SURFACE_HOVER))
                .on_mouse_move(cx.listener(move |select, _, _window, cx| select.hover(index, cx)))
                .on_click(cx.listener(move |select, _, _window, cx| select.choose(index, cx)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .text_size(theme::TEXT_LABEL)
                        .line_height(theme::LEADING_LABEL)
                        .text_color(if chosen || highlighted {
                            theme::COLOR_INK
                        } else {
                            theme::COLOR_INK_2
                        })
                        .when(chosen, |label| label.font_weight(theme::FONT_WEIGHT_MEDIUM))
                        .child(option.label.clone()),
                )
                .children(option.detail.clone().map(|detail| {
                    div()
                        .flex_none()
                        .text_size(theme::TEXT_META)
                        .line_height(theme::LEADING_LABEL)
                        .text_color(theme::COLOR_FAINT)
                        .child(detail)
                }))
        });
        let hint = div()
            .flex()
            .gap(theme::SPACING_3)
            .mt(theme::SPACING_1)
            .pt(theme::SPACING_2)
            .pb(theme::SPACING_1)
            .px(theme::SPACING_2)
            .border_t_1()
            .border_color(theme::COLOR_HAIRLINE)
            .text_size(theme::TEXT_META)
            .line_height(theme::LEADING_LABEL)
            .text_color(theme::COLOR_FAINT)
            .child("\u{2191}\u{2193} move")
            .child("\u{21b5} pick")
            .child("esc");

        div()
            .id("select-menu")
            .occlude()
            .w(theme::CONTAINER_POPOVER)
            .max_h(px(360.))
            .flex()
            .flex_col()
            .p(theme::SPACING_1)
            .rounded(theme::RADIUS_LG)
            .bg(theme::COLOR_SURFACE)
            .shadow(popover_shadow())
            .on_mouse_down_out(cx.listener(|select, _, _window, cx| {
                select.close(cx);
                select.closed_by_press = true;
                let this = cx.entity().downgrade();
                cx.defer(move |cx| {
                    this.update(cx, |select, _cx| select.closed_by_press = false)
                        .ok();
                });
            }))
            .child(
                div()
                    .id("select-options")
                    .flex()
                    .flex_col()
                    .overflow_y_scroll()
                    .children(options),
            )
            .child(hint)
    }
}

impl Render for Select {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let chosen = self.chosen.and_then(|index| self.options.get(index));
        let (label, detail) = match chosen {
            Some(option) => (option.label.clone(), option.detail.clone()),
            None => (self.placeholder.clone(), None),
        };
        let faint = chosen.is_some_and(|option| option.faint);
        let weight = chosen.map_or(theme::FONT_WEIGHT_REGULAR, |option| self.weight(option));
        let open = self.menu;

        let control = div()
            .id("select-control")
            .key_context(if open.is_some() {
                MENU_KEY_CONTEXT
            } else {
                KEY_CONTEXT
            })
            .track_focus(focus::control(&self.focus, self.disabled))
            .h(theme::SPACING_CONTROL)
            .w(self.width(window))
            .flex_none()
            .flex()
            .items_center()
            .gap(CONTROL_GAP)
            .pl(CONTROL_LEFT)
            .pr(CONTROL_RIGHT)
            .rounded(theme::RADIUS_MD)
            .bg(theme::COLOR_SURFACE)
            .shadow(resting_shadow())
            .text_size(theme::TEXT_LABEL)
            .line_height(theme::LEADING_LABEL)
            .child(
                div()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .font_weight(weight)
                    .when(chosen.is_some(), |label| {
                        label.text_color(if faint {
                            theme::COLOR_FAINT
                        } else {
                            theme::COLOR_INK
                        })
                    })
                    .when(chosen.is_none(), |label| {
                        label.text_color(theme::COLOR_MUTED)
                    })
                    .child(label),
            )
            .children(detail.map(|detail| {
                div()
                    .flex_none()
                    .whitespace_nowrap()
                    .text_color(theme::COLOR_FAINT)
                    .child(detail)
            }))
            .child(
                Icon::ChevronDown
                    .render(CHEVRON, theme::COLOR_MUTED)
                    .ml_auto(),
            );

        let control = if self.disabled {
            control.opacity(theme::OPACITY_DISABLED)
        } else {
            control
                .cursor_pointer()
                .hover(|style| style.bg(theme::COLOR_SURFACE_HOVER))
                .focus_visible(|style| style.shadow(focused_shadow()))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|select, _, window, cx| {
                        window.focus(&select.focus, cx);
                        if !std::mem::take(&mut select.closed_by_press) {
                            select.open(cx);
                        }
                        cx.stop_propagation();
                    }),
                )
                .on_action(cx.listener(|select, _: &OpenMenu, _window, cx| select.open(cx)))
                .on_action(
                    cx.listener(|select, _: &HighlightPrevious, _window, cx| select.step(-1, cx)),
                )
                .on_action(cx.listener(|select, _: &HighlightNext, _window, cx| select.step(1, cx)))
                .on_action(cx.listener(|select, _: &Pick, _window, cx| select.pick(cx)))
                .on_action(cx.listener(|select, _: &CloseMenu, _window, cx| select.close(cx)))
        };

        div()
            .flex_none()
            .flex()
            .flex_col()
            .child(control)
            .when_some(open, |select, menu| {
                select.child(
                    div().relative().h(px(0.)).child(deferred(
                        anchored()
                            .snap_to_window_with_margin(theme::SPACING_2)
                            .child(div().mt(theme::SPACING_1).child(self.render_menu(menu, cx))),
                    )),
                )
            })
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

fn top_highlight() -> BoxShadow {
    BoxShadow {
        offset: point(px(0.), px(1.)),
        ..ring(theme::COLOR_HIGHLIGHT, 0., true)
    }
}

fn resting_shadow() -> Vec<BoxShadow> {
    vec![top_highlight(), ring(theme::COLOR_HAIRLINE, 1., true)]
}

fn focused_shadow() -> Vec<BoxShadow> {
    let mut shadows = vec![
        ring(theme::COLOR_ACCENT_TEXT, 4., false),
        ring(theme::COLOR_GROUND, 2., false),
    ];
    shadows.extend(resting_shadow());
    shadows
}

fn popover_shadow() -> Vec<BoxShadow> {
    vec![
        BoxShadow {
            color: rgba(0x0000008C).into(),
            offset: point(px(0.), px(16.)),
            blur_radius: px(48.),
            spread_radius: px(0.),
            inset: false,
        },
        top_highlight(),
        ring(theme::COLOR_HAIRLINE_STRONG, 1., true),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_key_binding_parses() {
        assert_eq!(key_bindings().len(), 8);
    }

    fn texts(label: f32, detail: Option<f32>) -> TextWidths {
        TextWidths {
            label: px(label),
            detail: detail.map(px),
        }
    }

    #[test]
    fn a_control_holds_its_widest_label_with_padding_and_chevron() {
        let options = [texts(50., None), texts(120., None), texts(30., None)];
        assert_eq!(control_width(options, px(0.)), px(156.));
    }

    #[test]
    fn a_detail_and_its_gap_count_towards_the_widest_option() {
        let options = [texts(70., None), texts(40., Some(60.))];
        assert_eq!(control_width(options, px(0.)), px(142.));
    }

    #[test]
    fn a_fraction_of_a_pixel_rounds_up_so_the_text_still_fits() {
        assert_eq!(
            control_width([texts(40.1, Some(60.2))], px(0.)),
            px(10. + 41. + 6. + 61. + 6. + 12. + 8.)
        );
    }

    #[test]
    fn a_control_keeps_its_least_width_until_an_option_needs_more() {
        assert_eq!(control_width([texts(50., None)], px(112.)), px(112.));
        assert_eq!(control_width([texts(90., None)], px(112.)), px(126.));
        assert_eq!(control_width([], px(112.)), px(112.));
    }

    #[test]
    fn a_control_never_grows_past_a_field() {
        let options = [texts(900., Some(40.))];
        assert_eq!(control_width(options, px(0.)), theme::CONTAINER_FIELD);
    }

    #[test]
    fn a_menu_opens_on_the_chosen_option_or_the_first() {
        assert_eq!(Menu::open(Some(2), 4).map(Menu::highlighted), Some(2));
        assert_eq!(Menu::open(None, 4).map(Menu::highlighted), Some(0));
        assert_eq!(Menu::open(Some(9), 4).map(Menu::highlighted), Some(0));
    }

    #[test]
    fn a_menu_with_nothing_to_choose_does_not_open() {
        assert_eq!(Menu::open(None, 0), None);
        assert_eq!(Menu::open(Some(0), 0), None);
    }

    #[test]
    fn arrows_move_one_option_and_stop_at_the_ends() {
        let menu = Menu::open(Some(1), 3).unwrap();
        assert_eq!(menu.step(1, 3).highlighted(), 2);
        assert_eq!(menu.step(1, 3).step(1, 3).highlighted(), 2);
        assert_eq!(menu.step(-1, 3).highlighted(), 0);
        assert_eq!(menu.step(-1, 3).step(-1, 3).highlighted(), 0);
    }

    #[test]
    fn the_pointer_highlights_only_options_that_exist() {
        let menu = Menu::open(None, 3).unwrap();
        assert_eq!(menu.hover(2, 3).highlighted(), 2);
        assert_eq!(menu.hover(3, 3).highlighted(), 0);
    }

    #[test]
    fn focus_adds_the_buttons_ring_outside_the_resting_edge() {
        let shadows: Vec<_> = focused_shadow()
            .iter()
            .map(|s| (s.color, f32::from(s.spread_radius), s.inset))
            .collect();
        assert_eq!(
            shadows[..2],
            [
                (theme::COLOR_ACCENT_TEXT.into(), 4., false),
                (theme::COLOR_GROUND.into(), 2., false),
            ]
        );
        assert_eq!(focused_shadow()[2..], resting_shadow()[..]);
    }
}
