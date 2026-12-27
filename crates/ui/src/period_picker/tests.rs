use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    AnyWindowHandle, AsyncApp, Keystroke, Modifiers, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    PlatformInput, Point, WindowOptions, point,
};
use stacktite_ledger::{Ledger, TransactionFilter};

use super::*;
use crate::category_combobox::{CategoryCombobox, FieldSize};
use crate::places;
use crate::places::Place;
use crate::places::ledger::Drill;
use crate::synthetic::{account, import_on};
use crate::tests::{Open, in_a_window_over};
use crate::watch::LedgerWatch;

const LEFT: Pixels = px(300.);
const TOP: Pixels = px(20.);
const OUTSIDE: Point<Pixels> = point(px(5.), px(5.));

struct Stage {
    picker: Entity<PeriodPicker>,
    after: FocusHandle,
}

impl Render for Stage {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .relative()
            .on_action(|_: &crate::FocusNext, window, cx| window.focus_next(cx))
            .child(
                div()
                    .absolute()
                    .left(LEFT)
                    .top(TOP)
                    .child(self.picker.clone()),
            )
            .child(
                div()
                    .id("after")
                    .track_focus(&self.after.clone().tab_stop(true)),
            )
    }
}

struct Staged {
    picker: Entity<PeriodPicker>,
    after: FocusHandle,
    window: AnyWindowHandle,
}

impl Staged {
    fn draw(&self, cx: &mut AsyncApp) {
        for _ in 0..2 {
            self.window
                .update(cx, |_, window, cx| window.draw(cx).clear(cx))
                .unwrap();
        }
    }

    fn press(&self, keys: &'static str, cx: &mut AsyncApp) {
        for key in keys.split(' ') {
            let keystroke = Keystroke::parse(key).unwrap();
            self.window
                .update(cx, |_, window, cx| window.dispatch_keystroke(keystroke, cx))
                .unwrap();
            self.draw(cx);
        }
    }

    fn click(&self, position: Point<Pixels>, modifiers: Modifiers, cx: &mut AsyncApp) {
        for input in [
            PlatformInput::MouseMove(MouseMoveEvent {
                position,
                modifiers,
                ..MouseMoveEvent::default()
            }),
            PlatformInput::MouseDown(MouseDownEvent {
                position,
                modifiers,
                click_count: 1,
                ..MouseDownEvent::default()
            }),
            PlatformInput::MouseUp(MouseUpEvent {
                position,
                modifiers,
                click_count: 1,
                ..MouseUpEvent::default()
            }),
        ] {
            self.window
                .update(cx, |_, window, cx| {
                    window.dispatch_event(input, cx);
                })
                .unwrap();
            self.draw(cx);
        }
    }

    fn click_label(&self, cx: &mut AsyncApp) {
        let label = point(LEFT + px(50.), TOP + px(15.));
        self.click(label, Modifiers::default(), cx);
    }

    fn click_month(&self, number: u8, modifiers: Modifiers, cx: &mut AsyncApp) {
        let (row, column) = ((number - 1) / 4, (number - 1) % 4);
        let grid = point(LEFT + px(4.), TOP + px(30. + 4. + 4. + 30.));
        let cell = point(
            px(66.5 * f32::from(column) + 32.),
            px(32. * f32::from(row) + 15.),
        );
        self.click(grid + cell, modifiers, cx);
    }

    fn pick_with(&self, number: u8, modifiers: Modifiers, cx: &mut AsyncApp) -> String {
        self.click_label(cx);
        assert!(self.is_open(cx));
        self.click_month(number, modifiers, cx);
        self.shown(cx)
    }

    fn shown(&self, cx: &mut AsyncApp) -> String {
        self.picker.read_with(cx, |picker, cx| {
            months::label(picker.period.read(cx).months().unwrap().shown())
        })
    }

    fn is_open(&self, cx: &mut AsyncApp) -> bool {
        self.picker
            .read_with(cx, |picker, _| picker.calendar.is_some())
    }

    fn is_focused(&self, cx: &mut AsyncApp) -> bool {
        let focus = self.picker.read_with(cx, |picker, _| picker.focus.clone());
        self.window
            .update(cx, |_, window, _| focus.is_focused(window))
            .unwrap()
    }
}

fn on_a_stage(posted: &[&str], test: impl AsyncFnOnce(Staged, &mut AsyncApp) + 'static) {
    let ledger = ledger_on(posted);
    gpui_platform::headless().run(move |cx| {
        crate::bind_all_keys(cx);
        cx.spawn(async move |cx| {
            let opening = cx.update(|cx| {
                cx.open_window(WindowOptions::default(), |window, cx| {
                    let watch = cx.new(|cx| LedgerWatch::new(ledger, cx));
                    let period = cx.new(|cx| AppPeriod::new(watch, cx));
                    let picker = cx.new(|cx| PeriodPicker::new(period, window, cx));
                    let focus = picker.focus_handle(cx);
                    window.focus(&focus, cx);
                    let after = cx.focus_handle();
                    cx.new(|_| Stage { picker, after })
                })
            });
            let window = opening.await.unwrap();
            let staged = window
                .update(cx, |stage, _, _| Staged {
                    picker: stage.picker.clone(),
                    after: stage.after.clone(),
                    window: window.into(),
                })
                .unwrap();
            for _ in 0..300 {
                let known = staged
                    .picker
                    .read_with(cx, |picker, cx| picker.period.read(cx).shown().is_some());
                if known {
                    break;
                }
                pause(cx).await;
            }
            staged.draw(cx);
            test(staged, cx).await;
            cx.update(|cx| cx.quit());
        })
        .detach();
    });
}

fn ledger_on(posted: &[&str]) -> Ledger {
    let ledger = Ledger::open_in_memory().unwrap();
    let everyday = account(&ledger, "Everyday");
    if !posted.is_empty() {
        import_on(&ledger, everyday, posted);
    }
    ledger
}

async fn pause(cx: &mut AsyncApp) {
    let wait = Duration::from_millis(10);
    cx.background_executor().timer(wait).await;
}

const POSTED: [&str; 2] = ["2024-03-02", "2026-10-28"];

#[test]
fn every_key_binding_parses() {
    assert_eq!(key_bindings().len(), 13);
}

#[test]
fn a_click_on_a_month_picks_it_and_closes_the_calendar() {
    on_a_stage(&POSTED, async |staged, cx| {
        assert_eq!(staged.shown(cx), "October 2026");
        assert_eq!(staged.pick_with(4, Modifiers::default(), cx), "April 2026");
        assert!(!staged.is_open(cx));
        assert!(staged.is_focused(cx));
    });
}

#[test]
fn a_shift_click_makes_a_range_from_the_month_last_picked() {
    on_a_stage(&POSTED, async |staged, cx| {
        staged.pick_with(6, Modifiers::default(), cx);
        assert_eq!(
            staged.pick_with(9, Modifiers::shift(), cx),
            "Jun \u{2013} Sep 2026"
        );
        assert!(!staged.is_open(cx));
        assert_eq!(
            staged.pick_with(2, Modifiers::shift(), cx),
            "Feb \u{2013} Jun 2026"
        );
    });
}

#[test]
fn a_shift_click_after_stepping_away_starts_from_the_month_now_shown() {
    on_a_stage(&POSTED, async |staged, cx| {
        staged.pick_with(6, Modifiers::default(), cx);
        staged.press("right right", cx);
        assert_eq!(staged.shown(cx), "August 2026");
        assert_eq!(
            staged.pick_with(9, Modifiers::shift(), cx),
            "Aug \u{2013} Sep 2026"
        );
    });
}

#[test]
fn a_shift_click_with_no_month_picked_starts_from_the_first_one_shown() {
    on_a_stage(&POSTED, async |staged, cx| {
        assert_eq!(
            staged.pick_with(8, Modifiers::shift(), cx),
            "Aug \u{2013} Oct 2026"
        );
        assert_eq!(
            staged.pick_with(10, Modifiers::shift(), cx),
            "Aug \u{2013} Oct 2026"
        );
    });
}

#[test]
fn a_month_without_transactions_past_the_newest_cannot_be_clicked() {
    on_a_stage(&POSTED, async |staged, cx| {
        assert_eq!(
            staged.pick_with(11, Modifiers::default(), cx),
            "October 2026"
        );
        assert!(staged.is_open(cx));
    });
}

#[test]
fn a_press_on_the_label_or_outside_closes_the_calendar_without_reopening_it() {
    on_a_stage(&POSTED, async |staged, cx| {
        staged.click_label(cx);
        assert!(staged.is_open(cx));
        staged.click_label(cx);
        assert!(!staged.is_open(cx));
        staged.click_label(cx);
        assert!(staged.is_open(cx));
        staged.click(OUTSIDE, Modifiers::default(), cx);
        assert!(!staged.is_open(cx));
        staged.click_label(cx);
        assert!(staged.is_open(cx));
    });
}

#[test]
fn a_click_on_a_step_moves_the_period_and_stops_at_the_oldest_month() {
    on_a_stage(&["2026-09-01", "2026-10-28"], async |staged, cx| {
        let back = point(LEFT + px(14.), TOP + px(15.));
        for _ in 0..3 {
            staged.click(back, Modifiers::default(), cx);
            assert_eq!(staged.shown(cx), "September 2026");
        }
        assert!(!staged.is_open(cx));
    });
}

#[test]
fn a_click_on_an_arrow_turns_the_year() {
    on_a_stage(&POSTED, async |staged, cx| {
        staged.click_label(cx);
        let previous = point(LEFT + px(20.), TOP + px(30. + 4. + 4. + 15.));
        staged.click(previous, Modifiers::default(), cx);
        assert!(staged.is_open(cx));
        staged.click_month(12, Modifiers::default(), cx);
        assert_eq!(staged.shown(cx), "December 2025");
    });
}

#[test]
fn the_calendar_works_from_the_keyboard() {
    on_a_stage(&POSTED, async |staged, cx| {
        staged.press("left", cx);
        assert_eq!(staged.shown(cx), "September 2026");
        staged.press("right right", cx);
        assert_eq!(staged.shown(cx), "October 2026");

        staged.press("down up left", cx);
        assert!(staged.is_open(cx));
        assert_eq!(staged.shown(cx), "October 2026");
        staged.press("enter", cx);
        assert!(!staged.is_open(cx));
        assert_eq!(staged.shown(cx), "May 2026");

        staged.press("enter right right shift-enter", cx);
        assert!(!staged.is_open(cx));
        assert_eq!(staged.shown(cx), "May \u{2013} Jul 2026");

        staged.press("enter down down down down down down enter", cx);
        assert_eq!(staged.shown(cx), "Mar 2024 \u{2013} Oct 2026");
    });
}

#[test]
fn escape_closes_the_calendar_and_leaves_the_focus_on_the_control() {
    on_a_stage(&POSTED, async |staged, cx| {
        staged.press("enter left escape", cx);
        assert!(!staged.is_open(cx));
        assert!(staged.is_focused(cx));
        assert_eq!(staged.shown(cx), "October 2026");
    });
}

#[test]
fn tab_moves_on_from_an_open_calendar() {
    on_a_stage(&POSTED, async |staged, cx| {
        staged.press("enter tab", cx);
        let after = staged.after.clone();
        let moved_on = staged
            .window
            .update(cx, |_, window, _| after.is_focused(window))
            .unwrap();
        assert!(moved_on);
    });
}

#[test]
fn with_no_transactions_the_control_does_nothing_and_tab_passes_it() {
    on_a_stage(&[], async |staged, cx| {
        staged.click_label(cx);
        staged.press("enter", cx);
        assert!(!staged.is_open(cx));
        for _ in 0..3 {
            staged.press("tab", cx);
            assert!(!staged.is_focused(cx));
        }
    });
}

fn over(posted: &[&str], test: impl AsyncFnOnce(Open, &mut AsyncApp) + 'static) {
    in_a_window_over(ledger_on(posted), async |open, cx| {
        for _ in 0..300 {
            if period_of(&open, cx).is_some() {
                break;
            }
            pause(cx).await;
        }
        open.draw(cx);
        test(open, cx).await;
    });
}

fn period_of(open: &Open, cx: &mut AsyncApp) -> Option<String> {
    let period = open.shell.read_with(cx, |shell, _| shell.period.clone());
    period.read_with(cx, |period, _| {
        Some(months::label(period.months()?.shown()))
    })
}

fn assert_shows(open: &Open, label: &str, cx: &mut AsyncApp) {
    assert_eq!(period_of(open, cx).as_deref(), Some(label));
}

#[test]
fn the_brackets_step_the_one_period_from_every_place() {
    over(&POSTED, async |open, cx| {
        for (place, back) in [
            ("ctrl-1", "September 2026"),
            ("ctrl-2", "August 2026"),
            ("ctrl-3", "July 2026"),
            ("ctrl-4", "June 2026"),
        ] {
            open.press(place, cx);
            open.press("[", cx);
            assert_shows(&open, back, cx);
        }
        open.press("]", cx);
        assert_shows(&open, "July 2026", cx);

        for _ in 0..12 {
            open.press("tab", cx);
            open.press("[", cx);
            open.press("]", cx);
            assert_shows(&open, "July 2026", cx);
        }
    });
}

#[test]
fn the_bracket_with_the_platform_modifier_goes_back_to_the_period_before() {
    over(&POSTED, async |open, cx| {
        let account = open.ledger.list_accounts().unwrap().1.remove(0).id;
        let drill = Drill {
            filter: TransactionFilter::account(account),
            name: "Everyday".into(),
            from: Place::Accounts,
        };
        open.window
            .update(cx, |_, window, cx| {
                open.shell
                    .update(cx, |shell, cx| shell.drill(drill, window, cx))
            })
            .unwrap();
        open.draw(cx);
        open.press("[", cx);
        assert_shows(&open, "September 2026", cx);
        assert!(open.shell.read_with(cx, |shell, _| shell.drilled.is_some()));

        open.press("ctrl-[", cx);
        assert_shows(&open, "October 2026", cx);
        assert!(open.shell.read_with(cx, |shell, _| shell.drilled.is_none()));
    });
}

struct WithCombobox {
    combobox: Entity<CategoryCombobox<u32>>,
    steps: Rc<Cell<usize>>,
}

impl Render for WithCombobox {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let steps = self.steps.clone();
        div()
            .size_full()
            .key_context(places::KEY_CONTEXT)
            .on_action(move |_: &StepBack, _, _| steps.set(steps.get() + 1))
            .child(self.combobox.clone())
    }
}

#[test]
fn a_bracket_typed_in_a_category_combobox_does_not_step() {
    gpui_platform::headless().run(|cx| {
        crate::bind_all_keys(cx);
        cx.spawn(async move |cx| {
            let steps = Rc::new(Cell::new(0));
            let counted = steps.clone();
            let opening = cx.update(|cx| {
                cx.open_window(WindowOptions::default(), |window, cx| {
                    let combobox = cx.new(|cx| {
                        CategoryCombobox::new(FieldSize::LedgerCell, Vec::new(), None, window, cx)
                    });
                    cx.new(|_| WithCombobox { combobox, steps })
                })
            });
            let window = opening.await.unwrap();
            let press = |cx: &mut AsyncApp| {
                AnyWindowHandle::from(window)
                    .update(cx, |_, window, cx| {
                        window.draw(cx).clear(cx);
                        window.dispatch_keystroke(Keystroke::parse("[").unwrap(), cx);
                    })
                    .unwrap();
            };
            window
                .update(cx, |view, window, cx| {
                    let focus = view.combobox.focus_handle(cx);
                    window.focus(&focus, cx);
                })
                .unwrap();
            press(cx);
            assert_eq!(counted.get(), 1);
            window
                .update(cx, |view, window, cx| {
                    view.combobox
                        .update(cx, |combobox, cx| combobox.open(window, cx))
                })
                .unwrap();
            press(cx);
            assert_eq!(counted.get(), 1);
            cx.update(|cx| cx.quit());
        })
        .detach();
    });
}

#[test]
fn the_brackets_do_nothing_while_something_covers_the_place() {
    over(&POSTED, async |open, cx| {
        open.open_settings(cx);
        open.press("[", cx);
        assert_shows(&open, "October 2026", cx);
        open.press("escape", cx);
        open.press("[", cx);
        assert_shows(&open, "September 2026", cx);

        open.open_sheet(cx);
        open.press("[", cx);
        assert_shows(&open, "September 2026", cx);

        open.upgrade_and_refuse_one_read();
        open.draw(cx);
        open.press("[", cx);
        assert_shows(&open, "September 2026", cx);
    });
}

#[test]
fn going_to_another_place_closes_the_calendar() {
    over(&POSTED, async |open, cx| {
        let picker = open
            .shell
            .read_with(cx, |shell, _| shell.period_picker.clone());
        let focus = picker.read_with(cx, |picker, _| picker.focus.clone());
        open.window
            .update(cx, |_, window, cx| window.focus(&focus, cx))
            .unwrap();
        open.press("enter", cx);
        let is_open =
            |cx: &mut AsyncApp| picker.read_with(cx, |picker, _| picker.calendar.is_some());
        assert!(is_open(cx));
        open.press("ctrl-2", cx);
        assert!(!is_open(cx));
    });
}
