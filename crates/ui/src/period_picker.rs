// https://app.paper.design/file/01M9KXSZTZJCSFPMXKHQN434RN/p-1-0

mod calendar;

use gpui::{
    App, BoxShadow, Context, Div, ElementId, Entity, FocusHandle, Focusable, IntoElement,
    KeyBinding, MouseButton, Pixels, SharedString, Stateful, Subscription, Window, actions,
    anchored, deferred, div, prelude::*, px,
};
use stacktite_core::{Month, MonthRange};
use stacktite_ledger::ChosenPeriod;

use crate::focus;
use crate::icon::Icon;
use crate::period::months::{self, Months, Shortcut, Step};
use crate::period::{AppPeriod, Shown};
use crate::places::ledger::current_month;
use crate::popover::{self, ring, top_highlight};
use crate::theme;
use calendar::{Arrow, Calendar, Highlight};

pub const KEY_CONTEXT: &str = "PeriodPicker";
pub const OPEN_KEY_CONTEXT: &str = "PeriodCalendar";

const CHEVRON: Pixels = px(12.);
const COLUMNS: usize = 4;

actions!(
    period_picker,
    [
        StepBack,
        StepForward,
        OpenCalendar,
        HighlightLeft,
        HighlightRight,
        HighlightUp,
        HighlightDown,
        Pick,
        PickRange,
        CloseCalendar,
    ]
);

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys(key_bindings());
}

fn key_bindings() -> Vec<KeyBinding> {
    let closed = Some(KEY_CONTEXT);
    let open = Some(OPEN_KEY_CONTEXT);
    vec![
        KeyBinding::new("left", StepBack, closed),
        KeyBinding::new("right", StepForward, closed),
        KeyBinding::new("enter", OpenCalendar, closed),
        KeyBinding::new("space", OpenCalendar, closed),
        KeyBinding::new("down", OpenCalendar, closed),
        KeyBinding::new("left", HighlightLeft, open),
        KeyBinding::new("right", HighlightRight, open),
        KeyBinding::new("up", HighlightUp, open),
        KeyBinding::new("down", HighlightDown, open),
        KeyBinding::new("enter", Pick, open),
        KeyBinding::new("space", Pick, open),
        KeyBinding::new("shift-enter", PickRange, open),
        KeyBinding::new("escape", CloseCalendar, open),
    ]
}

pub struct PeriodPicker {
    focus: FocusHandle,
    period: Entity<AppPeriod>,
    calendar: Option<Calendar>,
    picked: Option<Month>,
    closed_by_press: bool,
    _subscriptions: [Subscription; 2],
}

impl Focusable for PeriodPicker {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl PeriodPicker {
    pub fn new(period: Entity<AppPeriod>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        let subscriptions = [
            cx.observe(&period, |picker: &mut Self, period, cx| {
                if picker.calendar.is_some() {
                    picker.calendar = period.read(cx).months().map(Calendar::open);
                }
                cx.notify();
            }),
            cx.on_blur(&focus, window, |_: &mut Self, window, cx| {
                cx.defer_in(window, |picker, _window, cx| picker.close(cx));
            }),
        ];
        PeriodPicker {
            focus,
            period,
            calendar: None,
            picked: None,
            closed_by_press: false,
            _subscriptions: subscriptions,
        }
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        if self.calendar.take().is_some() {
            cx.notify();
        }
    }

    fn open(&mut self, cx: &mut Context<Self>) {
        if self.calendar.is_none() {
            self.calendar = self.period.read(cx).months().map(Calendar::open);
            cx.notify();
        }
    }

    fn step(&self, step: Step, cx: &mut Context<Self>) {
        self.period.update(cx, |period, cx| period.step(step, cx));
    }

    fn show(&mut self, calendar: Calendar, cx: &mut Context<Self>) {
        if self.calendar.is_some_and(|shown| shown != calendar) {
            self.calendar = Some(calendar);
            cx.notify();
        }
    }

    fn move_highlight(&mut self, arrow: Arrow, cx: &mut Context<Self>) {
        if let (Some(calendar), Some(months)) = (self.calendar, self.period.read(cx).months()) {
            self.show(calendar.moved(arrow, months, current_month()), cx);
        }
    }

    fn point_at(&mut self, highlight: Highlight, cx: &mut Context<Self>) {
        if let Some(calendar) = self.calendar {
            self.show(calendar.point_at(highlight), cx);
        }
    }

    fn pick_highlighted(&mut self, extend: bool, cx: &mut Context<Self>) {
        if let Some(calendar) = self.calendar {
            self.pick(calendar.highlight(), extend, cx);
        }
    }

    fn pick(&mut self, highlight: Highlight, extend: bool, cx: &mut Context<Self>) {
        let Some(months) = self.period.read(cx).months() else {
            return;
        };
        let chosen = match highlight {
            Highlight::Month(month) if extend => {
                let shown = months.shown();
                let anchor = self
                    .picked
                    .filter(|picked| [shown.first(), shown.last()].contains(picked))
                    .unwrap_or(shown.first());
                ChosenPeriod::Months(MonthRange::between(anchor, month))
            }
            Highlight::Month(month) => {
                self.picked = Some(month);
                ChosenPeriod::Months(MonthRange::one(month))
            }
            Highlight::Shortcut(shortcut) => {
                match shortcut.period(months.covered(), current_month()) {
                    Some(chosen) => chosen,
                    None => return,
                }
            }
        };
        self.close(cx);
        self.period
            .update(cx, |period, cx| period.choose(chosen, cx));
    }

    fn render_control(&self, shown: Shown, cx: &mut Context<Self>) -> impl IntoElement {
        let months = self.period.read(cx).months();
        let steps = |step| months.is_some_and(|months| months.stepped(step).is_some());
        let (back, forward) = (steps(Step::Back), steps(Step::Forward));
        div()
            .id("period-control")
            .key_context(if self.calendar.is_some() {
                OPEN_KEY_CONTEXT
            } else {
                KEY_CONTEXT
            })
            .track_focus(focus::control(&self.focus, months.is_none()))
            .occlude()
            .h(theme::SPACING_CONTROL)
            .flex_none()
            .flex()
            .items_center()
            .rounded(theme::RADIUS_MD)
            .bg(theme::COLOR_SURFACE)
            .shadow(resting_shadow())
            .text_size(theme::TEXT_LABEL)
            .line_height(theme::LEADING_LABEL)
            .font_weight(theme::FONT_WEIGHT_MEDIUM)
            .whitespace_nowrap()
            .child(self.render_step(Step::Back, back, cx))
            .child(divider())
            .child(self.render_label(shown, cx))
            .child(divider())
            .child(self.render_step(Step::Forward, forward, cx))
            .when(months.is_some(), |control| {
                control
                    .focus_visible(|style| style.shadow(focused_shadow()))
                    .on_action(
                        cx.listener(|picker, _: &StepBack, _, cx| picker.step(Step::Back, cx)),
                    )
                    .on_action(
                        cx.listener(|picker, _: &StepForward, _, cx| {
                            picker.step(Step::Forward, cx)
                        }),
                    )
                    .on_action(cx.listener(|picker, _: &OpenCalendar, _, cx| picker.open(cx)))
                    .on_action(cx.listener(|picker, _: &HighlightLeft, _, cx| {
                        picker.move_highlight(Arrow::Left, cx)
                    }))
                    .on_action(cx.listener(|picker, _: &HighlightRight, _, cx| {
                        picker.move_highlight(Arrow::Right, cx)
                    }))
                    .on_action(cx.listener(|picker, _: &HighlightUp, _, cx| {
                        picker.move_highlight(Arrow::Up, cx)
                    }))
                    .on_action(cx.listener(|picker, _: &HighlightDown, _, cx| {
                        picker.move_highlight(Arrow::Down, cx)
                    }))
                    .on_action(
                        cx.listener(|picker, _: &Pick, _, cx| picker.pick_highlighted(false, cx)),
                    )
                    .on_action(
                        cx.listener(|picker, _: &PickRange, _, cx| {
                            picker.pick_highlighted(true, cx)
                        }),
                    )
                    .on_action(cx.listener(|picker, _: &CloseCalendar, _, cx| picker.close(cx)))
            })
    }

    fn render_step(&self, step: Step, enabled: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let (id, button) = match step {
            Step::Back => ("period-back", div().rounded_l(theme::RADIUS_MD)),
            Step::Forward => ("period-forward", div().rounded_r(theme::RADIUS_MD)),
        };
        let button = button
            .w(theme::SPACING_ICON_BUTTON)
            .h(theme::SPACING_CONTROL);
        chevron_button(id, button, step, enabled).when(enabled, |button| {
            button.on_click(cx.listener(move |picker, _, _, cx| picker.step(step, cx)))
        })
    }

    fn render_label(&self, shown: Shown, cx: &mut Context<Self>) -> Stateful<Div> {
        const ID: &str = "period-label";
        let label = div()
            .id(ID)
            .h(theme::SPACING_CONTROL)
            .flex_none()
            .flex()
            .items_center()
            .gap(theme::SPACING_1_5)
            .px(theme::SPACING_2_5);
        let Shown::Months(months) = shown else {
            return label
                .text_color(theme::COLOR_MUTED)
                .child("No transactions");
        };
        label
            .group(ID)
            .text_color(theme::COLOR_INK)
            .cursor_pointer()
            .hover(|style| style.bg(theme::COLOR_SURFACE_HOVER))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|picker, _, window, cx| {
                    window.focus(&picker.focus, cx);
                    if !std::mem::take(&mut picker.closed_by_press) {
                        picker.open(cx);
                    }
                    cx.stop_propagation();
                }),
            )
            .child(SharedString::from(months::label(months)))
            .child(
                Icon::ChevronDown
                    .render(CHEVRON, theme::COLOR_MUTED)
                    .group_hover(ID, |style| style.text_color(theme::COLOR_INK)),
            )
    }

    fn render_calendar(
        &self,
        calendar: Calendar,
        months: Months,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let today = current_month();
        let cells: Vec<_> = calendar
            .months()
            .map(|month| self.render_month(month, months, calendar, today, cx))
            .collect();
        let mut cells = cells.into_iter();
        let rows = std::iter::from_fn(|| {
            let row: Vec<_> = cells.by_ref().take(COLUMNS).collect();
            (!row.is_empty()).then(|| div().flex().gap(theme::SPACING_0_5).children(row))
        });
        let grid = div()
            .flex()
            .flex_col()
            .gap(theme::SPACING_0_5)
            .pb(theme::SPACING_1)
            .children(rows);
        let shortcuts = div()
            .flex()
            .flex_col()
            .pt(theme::SPACING_1)
            .border_t_1()
            .border_color(theme::COLOR_HAIRLINE)
            .children(
                Shortcut::ALL
                    .map(|shortcut| self.render_shortcut(shortcut, months, calendar, today, cx)),
            );

        popover::panel("period-calendar")
            .on_mouse_down_out(cx.listener(|picker, _, _window, cx| {
                picker.close(cx);
                picker.closed_by_press = true;
                let this = cx.entity().downgrade();
                cx.defer(move |cx| {
                    this.update(cx, |picker, _cx| picker.closed_by_press = false)
                        .ok();
                });
            }))
            .child(self.render_year(calendar, months, cx))
            .child(grid)
            .child(shortcuts)
            .child(popover::hint([
                "\u{21b5} pick",
                "\u{21e7} click for a range",
                "esc",
            ]))
    }

    fn render_year(&self, calendar: Calendar, months: Months, cx: &mut Context<Self>) -> Div {
        let turn = |id: &'static str, step| {
            let turned = calendar.turned(step, months);
            let button = div().size(theme::SPACING_6).rounded(theme::RADIUS_SM);
            chevron_button(id, button, step, turned.is_some()).when_some(
                turned,
                |button, turned| {
                    button.on_click(cx.listener(move |picker, _, _, cx| picker.show(turned, cx)))
                },
            )
        };
        div()
            .h(theme::SPACING_CONTROL)
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .px(theme::SPACING_1)
            .child(turn("previous-year", Step::Back))
            .child(
                div()
                    .font_weight(theme::FONT_WEIGHT_MEDIUM)
                    .text_color(theme::COLOR_INK)
                    .child(calendar.year().to_string()),
            )
            .child(turn("next-year", Step::Forward))
    }

    fn render_month(
        &self,
        month: Month,
        months: Months,
        calendar: Calendar,
        today: Month,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let shown = months.shown();
        let highlighted = calendar.highlight() == Highlight::Month(month);
        let end = month == shown.first() || month == shown.last();
        let between = !end && shown.contains(month);
        let background = match (highlighted, end, between) {
            (true, true, _) => Some(theme::COLOR_ACCENT_HOVER),
            (false, true, _) => Some(theme::COLOR_ACCENT),
            (true, false, _) => Some(theme::COLOR_SURFACE_HOVER),
            (false, false, true) => Some(theme::COLOR_ACCENT_TINT),
            (false, false, false) => None,
        };
        let colour = if end {
            theme::COLOR_ON_ACCENT
        } else if between || highlighted {
            theme::COLOR_INK
        } else {
            theme::COLOR_INK_2
        };
        let cell = div()
            .id(("period-month", usize::from(month.number())))
            .flex_1()
            .min_w_0()
            .h(theme::SPACING_CONTROL)
            .flex()
            .items_center()
            .justify_center()
            .rounded(theme::RADIUS_SM)
            .text_color(colour)
            .when_some(background, |cell, background| cell.bg(background))
            .when(end, |cell| cell.font_weight(theme::FONT_WEIGHT_MEDIUM))
            .when(month == today, |cell| {
                cell.shadow(vec![ring(theme::COLOR_HAIRLINE_STRONG, 1., true)])
            })
            .child(months::short_name(month));
        if !months.covered().contains(month) {
            return cell.opacity(theme::OPACITY_DISABLED);
        }
        self.pickable(cell, Highlight::Month(month), cx)
    }

    fn render_shortcut(
        &self,
        shortcut: Shortcut,
        months: Months,
        calendar: Calendar,
        today: Month,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let covered = months.covered();
        let highlighted = calendar.highlight() == Highlight::Shortcut(shortcut);
        let colour = if highlighted {
            theme::COLOR_INK
        } else {
            theme::COLOR_INK_2
        };
        let option = popover::option(ElementId::from(shortcut.label()), highlighted)
            .child(popover::label(colour).child(shortcut.label()))
            .child(popover::detail().child(shortcut.detail(covered, today)));
        if shortcut.period(covered, today).is_none() {
            return option.cursor_default().opacity(theme::OPACITY_DISABLED);
        }
        self.pickable(option, Highlight::Shortcut(shortcut), cx)
    }

    fn pickable(
        &self,
        element: Stateful<Div>,
        highlight: Highlight,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        element
            .cursor_pointer()
            .on_mouse_move(cx.listener(move |picker, _, _, cx| picker.point_at(highlight, cx)))
            .on_click(cx.listener(move |picker, event: &gpui::ClickEvent, _, cx| {
                picker.pick(highlight, event.modifiers().shift, cx)
            }))
    }
}

impl Render for PeriodPicker {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (shown, months) = {
            let period = self.period.read(cx);
            (period.shown(), period.months())
        };
        let calendar = self.calendar.zip(months);
        div()
            .flex_none()
            .flex()
            .flex_col()
            .children(shown.map(|shown| self.render_control(shown, cx)))
            .when_some(calendar, |picker, (calendar, months)| {
                picker.child(
                    div()
                        .relative()
                        .h(px(0.))
                        .font_weight(theme::FONT_WEIGHT_REGULAR)
                        .text_size(theme::TEXT_LABEL)
                        .line_height(theme::LEADING_LABEL)
                        .child(deferred(
                            anchored()
                                .snap_to_window_with_margin(theme::SPACING_2)
                                .child(
                                    div()
                                        .mt(theme::SPACING_1)
                                        .child(self.render_calendar(calendar, months, cx)),
                                ),
                        )),
                )
            })
    }
}

fn chevron_button(id: &'static str, button: Div, step: Step, enabled: bool) -> Stateful<Div> {
    let icon = match step {
        Step::Back => Icon::ChevronLeft,
        Step::Forward => Icon::ChevronRight,
    };
    let icon = icon.render(CHEVRON, theme::COLOR_MUTED);
    let button = button
        .id(id)
        .flex_none()
        .flex()
        .items_center()
        .justify_center();
    if !enabled {
        return button.opacity(theme::OPACITY_DISABLED).child(icon);
    }
    button
        .group(id)
        .cursor_pointer()
        .hover(|style| style.bg(theme::COLOR_SURFACE_HOVER))
        .child(icon.group_hover(id, |style| style.text_color(theme::COLOR_INK)))
}

fn divider() -> Div {
    div()
        .w(px(1.))
        .h(theme::SPACING_4)
        .flex_none()
        .bg(theme::COLOR_HAIRLINE)
}

fn resting_shadow() -> Vec<BoxShadow> {
    vec![top_highlight(), ring(theme::COLOR_HAIRLINE, 1., true)]
}

fn focused_shadow() -> Vec<BoxShadow> {
    vec![ring(theme::COLOR_ACCENT_TEXT, 2., true)]
}

#[cfg(all(test, target_os = "linux"))]
mod tests;
