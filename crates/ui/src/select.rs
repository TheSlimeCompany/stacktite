//! A select: a control showing one choice from a list, which opens a menu of
//! the others, such as the account the import sheet imports into.
//!
//! The control is drawn to the import sheet's "Into" picker: a surface fill
//! with a top highlight and a hairline edge, [`theme::SPACING_CONTROL`] tall,
//! the choice in ink 13/500, its detail in faint and a chevron. The menu is
//! drawn to the period picker's popover: 272px wide, 4px under the control
//! with left edges aligned, its options 30px tall with the detail at the
//! right in faint, and a hint line under them. Paper has no board for a
//! select of its own, so the highlighted option takes the surface-hover fill
//! of a hovered item.
//!
//! Keys follow the sidebar's: ↵, space or ↓ open the menu on the chosen
//! option; ↑ and ↓ move through it, stopping at the ends; ↵ picks; esc
//! closes it without choosing. A click outside the menu, or focus leaving
//! the control, closes it too. While the menu is closed esc is left to
//! whatever is around the control, such as a sheet that closes. Keyboard
//! focus draws the buttons' ring. Call [`bind_keys`] once at start-up.
//!
//! The rules for moving through the menu live in [`Menu`], apart from GPUI,
//! so they are tested without a window. The view that owns a select hears
//! about a choice through [`SelectEvent`].

use gpui::{
    App, BoxShadow, Context, EventEmitter, FocusHandle, Focusable, Hsla, IntoElement, KeyBinding,
    MouseButton, Pixels, SharedString, Subscription, Window, actions, anchored, deferred, div,
    point, prelude::*, px, rgba,
};

use crate::icon::Icon;
use crate::theme;

/// The key context of a select whose menu is closed.
pub const KEY_CONTEXT: &str = "Select";
/// The key context of a select whose menu is open, so esc closes the menu
/// rather than whatever holds the select.
pub const MENU_KEY_CONTEXT: &str = "SelectMenu";

/// Size of the chevron, from the "Into" picker.
const CHEVRON: gpui::Pixels = px(12.);

actions!(
    select,
    [
        /// Opens the menu on the chosen option.
        OpenMenu,
        /// Highlights the option above.
        HighlightPrevious,
        /// Highlights the option below.
        HighlightNext,
        /// Chooses the highlighted option and closes the menu.
        Pick,
        /// Closes the menu without choosing.
        CloseMenu,
    ]
);

/// Registers the select's keys. Call it once at start-up.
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

/// One choice in a select.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectOption {
    /// What the option is called, in the control and the menu.
    pub label: SharedString,
    /// A little more about it in faint, such as an account's currency.
    pub detail: Option<SharedString>,
    /// Whether the control shows the option, once chosen, in faint regular
    /// rather than ink: a choice that means "nothing", such as a CSV
    /// column's Ignore.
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

    /// Shows the option in faint in the control once chosen.
    pub fn faint(mut self) -> Self {
        self.faint = true;
        self
    }
}

/// The open menu: which option the keyboard or the pointer has highlighted.
/// It holds no GPUI state, so its rules are tested without a window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Menu {
    highlighted: usize,
}

impl Menu {
    /// A menu of `len` options opened on `chosen`, or on the first option
    /// when nothing is chosen yet. `None` when there is nothing to choose.
    pub fn open(chosen: Option<usize>, len: usize) -> Option<Menu> {
        (len > 0).then(|| Menu {
            highlighted: chosen.filter(|&index| index < len).unwrap_or(0),
        })
    }

    pub fn highlighted(self) -> usize {
        self.highlighted
    }

    /// Moves the highlight `delta` options, stopping at the ends of the
    /// `len` options, as the sidebar does.
    pub fn step(self, delta: isize, len: usize) -> Menu {
        Menu {
            highlighted: self
                .highlighted
                .saturating_add_signed(delta)
                .min(len.saturating_sub(1)),
        }
    }

    /// Highlights `index`, as the pointer moving over an option does.
    pub fn hover(self, index: usize, len: usize) -> Menu {
        if index < len {
            Menu { highlighted: index }
        } else {
            self
        }
    }
}

/// What a [`Select`] tells the view that owns it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectEvent {
    /// The user chose the option at this index, which differs from the one
    /// chosen before.
    Chosen(usize),
}

/// A select. Create it with `cx.new`, give it options with
/// [`set_options`](Self::set_options), and subscribe to its
/// [`SelectEvent`]s.
pub struct Select {
    focus: FocusHandle,
    options: Vec<SelectOption>,
    chosen: Option<usize>,
    /// What the control says while nothing is chosen.
    placeholder: SharedString,
    /// The menu, while it is open.
    menu: Option<Menu>,
    /// Set while the press that closed the menu from outside it is still
    /// being handled, so a press on the control itself closes the menu
    /// rather than closing and opening it again.
    closed_by_press: bool,
    disabled: bool,
    /// A fixed width, with the chevron at the right edge, or `None` to fit
    /// the choice.
    width: Option<Pixels>,
    /// Whether the chosen label is regular rather than medium, as a format
    /// setting's is beside the account it goes into.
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
        let blur = cx.on_blur(&focus, window, |select: &mut Select, _window, cx| {
            select.close(cx);
        });
        Select {
            focus,
            options: Vec::new(),
            chosen: None,
            placeholder: placeholder.into(),
            menu: None,
            closed_by_press: false,
            disabled: false,
            width: None,
            regular: false,
            _blur: blur,
        }
    }

    /// Gives the control a fixed width, with the chevron at its right edge,
    /// so a column of selects lines up whatever each one shows.
    pub fn with_width(mut self, width: Pixels) -> Self {
        self.width = Some(width);
        self
    }

    /// Shows the chosen label in regular weight rather than medium.
    pub fn regular(mut self) -> Self {
        self.regular = true;
        self
    }

    /// Replaces the options and which one is chosen. An open menu closes,
    /// because the option it highlights may have moved.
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

    /// The index of the chosen option, if any.
    pub fn chosen(&self) -> Option<usize> {
        self.chosen
    }

    /// Chooses the option at `index` without telling the owner, which
    /// already knows.
    pub fn set_chosen(&mut self, index: Option<usize>, cx: &mut Context<Self>) {
        let index = index.filter(|&index| index < self.options.len());
        if self.chosen != index {
            self.chosen = index;
            cx.notify();
        }
    }

    /// A disabled select shows at [`theme::OPACITY_DISABLED`] and doesn't
    /// open.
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

    /// Chooses `index`, closes the menu and, if the choice changed, tells
    /// the owner.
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
                // The press reaches the control after this, if it landed
                // there; forget it once the press is handled.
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
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let chosen = self.chosen.and_then(|index| self.options.get(index));
        let (label, detail) = match chosen {
            Some(option) => (option.label.clone(), option.detail.clone()),
            None => (self.placeholder.clone(), None),
        };
        let faint = chosen.is_some_and(|option| option.faint);
        let weight = if self.regular || faint {
            theme::FONT_WEIGHT_REGULAR
        } else {
            theme::FONT_WEIGHT_MEDIUM
        };
        let open = self.menu;

        let control = div()
            .id("select-control")
            .key_context(if open.is_some() {
                MENU_KEY_CONTEXT
            } else {
                KEY_CONTEXT
            })
            .track_focus(&self.focus)
            .h(theme::SPACING_CONTROL)
            .max_w(theme::CONTAINER_FIELD)
            .when_some(self.width, |control, width| control.w(width))
            .flex_none()
            .flex()
            .items_center()
            .gap(theme::SPACING_1_5)
            .pl(theme::SPACING_2_5)
            .pr(theme::SPACING_2)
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
                    .when(chosen.is_some(), |label| {
                        label
                            .text_color(if faint {
                                theme::COLOR_FAINT
                            } else {
                                theme::COLOR_INK
                            })
                            .font_weight(weight)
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
            // With a fixed width the room left goes before the chevron, so
            // it sits at the right edge.
            .when(self.width.is_some(), |control| {
                control.child(div().flex_1().min_w_0())
            })
            .child(Icon::ChevronDown.render(CHEVRON, theme::COLOR_MUTED));

        let control = if self.disabled {
            control.opacity(theme::OPACITY_DISABLED)
        } else {
            control
                .tab_index(0)
                .cursor_pointer()
                .hover(|style| style.bg(theme::COLOR_SURFACE_HOVER))
                .focus_visible(|style| style.shadow(focused_shadow()))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|select, _, window, cx| {
                        window.focus(&select.focus, cx);
                        // A press that just closed the menu leaves it closed.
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

        // The menu hangs from a zero-height box under the control, so it opens
        // 4px below with left edges aligned, and is drawn above everything
        // else in the window.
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

/// The 1px highlight along a raised surface's top edge.
fn top_highlight() -> BoxShadow {
    BoxShadow {
        offset: point(px(0.), px(1.)),
        ..ring(theme::COLOR_HIGHLIGHT, 0., true)
    }
}

/// The control at rest: the top highlight and a hairline edge.
fn resting_shadow() -> Vec<BoxShadow> {
    vec![top_highlight(), ring(theme::COLOR_HAIRLINE, 1., true)]
}

/// The control with keyboard focus: the buttons' 2px accent-text ring
/// outside a 2px gap, then its resting edge. GPUI paints later shadows on
/// top, so the ring comes first.
fn focused_shadow() -> Vec<BoxShadow> {
    let mut shadows = vec![
        ring(theme::COLOR_ACCENT_TEXT, 4., false),
        ring(theme::COLOR_GROUND, 2., false),
    ];
    shadows.extend(resting_shadow());
    shadows
}

/// The popover's edges and its drop shadow, from the period picker.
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

    #[test]
    fn a_menu_opens_on_the_chosen_option_or_the_first() {
        assert_eq!(Menu::open(Some(2), 4).map(Menu::highlighted), Some(2));
        assert_eq!(Menu::open(None, 4).map(Menu::highlighted), Some(0));
        // A choice past the end, after the options shrank, starts at the top.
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
