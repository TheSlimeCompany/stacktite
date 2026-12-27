use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use gpui::{AsyncApp, WindowHandle, WindowOptions, point};
use stacktite_ledger::Ledger;

use super::*;
use crate::period::Step;
use crate::period::months::tests::range;
use crate::places::Place;
use crate::synthetic::{account, import_on};

struct Following {
    ledger: Ledger,
    period: Entity<AppPeriod>,
    window: WindowHandle<LedgerView>,
}

impl Following {
    fn view<R>(&self, cx: &mut AsyncApp, read: impl FnOnce(&mut LedgerView) -> R) -> R {
        self.window.update(cx, |view, _, _| read(view)).unwrap()
    }

    fn draw(&self, cx: &mut AsyncApp) {
        for _ in 0..2 {
            AnyWindowHandle::from(self.window)
                .update(cx, |_, window, cx| window.draw(cx).clear(cx))
                .unwrap();
        }
    }

    async fn until(&self, cx: &mut AsyncApp, reached: impl Fn(&LedgerView) -> bool) {
        for _ in 0..400 {
            self.draw(cx);
            if self.view(cx, |view| reached(view)) {
                return;
            }
            pause(cx, 10).await;
        }
        panic!("the view never got there");
    }

    async fn settle(&self, cx: &mut AsyncApp) {
        for _ in 0..20 {
            let before = self.view(cx, |view| view.generation);
            pause(cx, 300).await;
            self.draw(cx);
            if self.view(cx, |view| view.generation) == before {
                return;
            }
        }
        panic!("the view never settled");
    }

    fn counts_shown(&self, cx: &mut AsyncApp) -> Rc<RefCell<Vec<Option<usize>>>> {
        let counts = Rc::new(RefCell::new(Vec::new()));
        let seen = counts.clone();
        let view = self.window.entity(cx).unwrap();
        cx.update(|cx| {
            cx.observe(&view, move |view, cx| {
                seen.borrow_mut().push(count(view.read(cx)))
            })
            .detach();
        });
        counts
    }

    fn step(&self, step: Step, cx: &mut AsyncApp) {
        self.period.update(cx, |period, cx| period.step(step, cx));
    }

    fn choose(&self, first: &str, last: &str, cx: &mut AsyncApp) {
        let chosen = ChosenPeriod::Months(range(first, last));
        self.period
            .update(cx, |period, cx| period.choose(chosen, cx));
    }
}

async fn pause(cx: &mut AsyncApp, millis: u64) {
    let wait = Duration::from_millis(millis);
    cx.background_executor().timer(wait).await;
}

fn dates(view: &LedgerView) -> Option<Vec<&str>> {
    match &view.load {
        Load::Loaded(register) => Some(register.rows.iter().map(|row| &*row.date).collect()),
        _ => None,
    }
}

fn count(view: &LedgerView) -> Option<usize> {
    dates(view).map(|dates| dates.len())
}

fn offset(view: &LedgerView) -> Pixels {
    view.scroll.0.borrow().base_handle.offset().y
}

fn showing(
    ledger: Ledger,
    drilled: Option<AccountId>,
    test: impl AsyncFnOnce(Following, &mut AsyncApp) + 'static,
) {
    let watched = ledger.clone();
    following(ledger, watched, drilled, async move |shown, cx| {
        shown.until(cx, |view| dates(view).is_some()).await;
        test(shown, cx).await;
    });
}

fn following(
    ledger: Ledger,
    period_of: Ledger,
    drilled: Option<AccountId>,
    test: impl AsyncFnOnce(Following, &mut AsyncApp) + 'static,
) {
    gpui_platform::headless().run(move |cx| {
        cx.spawn(async move |cx| {
            let watch = cx.new(|cx| LedgerWatch::new(ledger.clone(), cx));
            let period_watch = cx.new(|cx| LedgerWatch::new(period_of, cx));
            let period = cx.new(|cx| AppPeriod::new(period_watch, cx));
            let followed = period.clone();
            let opening = cx.update(|cx| {
                cx.open_window(WindowOptions::default(), move |window, cx| {
                    let picker = cx.new(|cx| PeriodPicker::new(followed.clone(), window, cx));
                    let drill = drilled.map(|account| Drill {
                        filter: TransactionFilter::account(account),
                        name: "Everyday".into(),
                        from: Place::Accounts,
                    });
                    let changes = cx.new(|_| Changes::new(watch.clone()));
                    cx.new(|cx| {
                        LedgerView::showing(drill, watch, followed, picker, changes, window, cx)
                    })
                })
            });
            let shown = Following {
                ledger,
                period,
                window: opening.await.unwrap(),
            };
            test(shown, cx).await;
            cx.update(|cx| cx.quit());
        })
        .detach();
    });
}

fn days_of(month: &str, count: usize) -> Vec<String> {
    (0..count)
        .map(|index| format!("{month}-{:02}", index % 28 + 1))
        .collect()
}

fn import_month(ledger: &Ledger, account: AccountId, month: &str, count: usize) {
    let days = days_of(month, count);
    let days: Vec<_> = days.iter().map(String::as_str).collect();
    import_on(ledger, account, &days);
}

#[test]
fn only_the_transactions_of_the_period_are_listed() {
    let ledger = Ledger::open_in_memory().unwrap();
    let everyday = account(&ledger, "Everyday");
    import_on(
        &ledger,
        everyday,
        &["1999-08-31", "1999-09-01", "1999-09-30", "1999-10-01"],
    );
    showing(ledger, None, async |shown, cx| {
        assert_eq!(
            shown.view(cx, |view| view.generation),
            1,
            "everything was loaded before the period was known"
        );
        let listed = |dates: Vec<&str>, expected: &[&str]| dates == expected;
        shown
            .until(cx, |view| {
                dates(view).is_some_and(|dates| listed(dates, &["1 Oct 1999"]))
            })
            .await;
        shown.step(Step::Back, cx);
        shown
            .until(cx, |view| {
                dates(view).is_some_and(|dates| listed(dates, &["30 Sep 1999", "1 Sep 1999"]))
            })
            .await;
        shown.choose("1999-08", "1999-09", cx);
        shown.until(cx, |view| count(view) == Some(3)).await;
    });
}

#[test]
fn rapid_steps_load_only_the_period_they_end_on_and_keep_the_old_rows_until_then() {
    let ledger = Ledger::open_in_memory().unwrap();
    let everyday = account(&ledger, "Everyday");
    for (month, count) in [("2026-01", 4), ("2026-06", 1), ("2026-12", 2)] {
        import_month(&ledger, everyday, month, count);
    }
    showing(ledger, None, async |shown, cx| {
        shown.settle(cx).await;
        let counts = shown.counts_shown(cx);
        for _ in 0..11 {
            shown.step(Step::Back, cx);
            assert_eq!(shown.view(cx, |view| count(view)), Some(2));
        }
        shown.until(cx, |view| count(view) == Some(4)).await;
        shown.settle(cx).await;
        let counts = counts.borrow();
        assert!(counts.iter().all(|count| *count == Some(4)), "{counts:?}");
        assert!(counts.len() <= 3, "{counts:?}");
    });
}

#[test]
fn a_new_period_starts_at_the_top_and_new_data_keeps_the_place() {
    let ledger = Ledger::open_in_memory().unwrap();
    let everyday = account(&ledger, "Everyday");
    import_month(&ledger, everyday, "2026-11", 300);
    import_month(&ledger, everyday, "2026-12", 200);
    showing(ledger, None, async move |shown, cx| {
        shown.settle(cx).await;
        let scrolled = px(-1_600.);
        let scroll = |cx: &mut AsyncApp| {
            shown.view(cx, |view| {
                let handle = view.scroll.0.borrow().base_handle.clone();
                handle.set_offset(point(px(0.), scrolled));
            });
            shown.draw(cx);
        };
        scroll(cx);
        assert_eq!(shown.view(cx, |view| offset(view)), scrolled);

        import_on(&shown.ledger, everyday, &["2026-01-05"]);
        let loaded = shown.view(cx, |view| view.generation);
        shown.until(cx, |view| view.generation > loaded).await;
        shown.settle(cx).await;
        assert_eq!(shown.view(cx, |view| offset(view)), scrolled);

        shown.step(Step::Back, cx);
        shown.until(cx, |view| count(view) == Some(300)).await;
        shown.draw(cx);
        assert_eq!(shown.view(cx, |view| offset(view)), px(0.));
        scroll(cx);
        shown.settle(cx).await;
        assert_eq!(shown.view(cx, |view| offset(view)), scrolled);
    });
}

#[test]
fn a_month_with_nothing_in_it_says_so_and_all_time_brings_the_rows_back() {
    let ledger = Ledger::open_in_memory().unwrap();
    let everyday = account(&ledger, "Everyday");
    import_on(&ledger, everyday, &["2026-01-05", "2026-12-05"]);
    showing(ledger, None, async |shown, cx| {
        shown.step(Step::Back, cx);
        shown.until(cx, |view| count(view) == Some(0)).await;
        shown.view(cx, |view| {
            let Load::Loaded(register) = &view.load else {
                panic!("nothing is loaded");
            };
            assert!(register.outside_period);
            assert_eq!(register.months(), Some(range("2026-11", "2026-11")));
        });
        shown
            .period
            .update(cx, |period, cx| period.choose(ChosenPeriod::AllTime, cx));
        shown.until(cx, |view| count(view) == Some(2)).await;
    });
}

#[test]
fn an_accounts_money_in_and_out_follow_the_period_and_its_balance_does_not() {
    let ledger = Ledger::open_in_memory().unwrap();
    let everyday = account(&ledger, "Everyday");
    import_on(
        &ledger,
        everyday,
        &["2026-10-05", "2026-10-06", "2026-12-05"],
    );
    let empty = account(&ledger, "Joint saver");
    let figures = |view: &LedgerView| {
        let figures = view.figures()?;
        Some((figures.balance.to_string(), figures.money_out.to_string()))
    };
    let expected = |balance: &str, out: &str| Some((balance.to_owned(), out.to_owned()));
    showing(ledger.clone(), Some(everyday), async move |shown, cx| {
        for (out, rows) in [("£1.00", 1), ("£0.00", 0), ("£2.00", 2)] {
            shown.until(cx, |view| count(view) == Some(rows)).await;
            assert_eq!(
                shown.view(cx, |view| figures(view)),
                expected("\u{2212}£3.00", out)
            );
            shown.step(Step::Back, cx);
        }
    });
    showing(ledger, Some(empty), async |shown, cx| {
        shown.view(cx, |view| {
            let Load::Loaded(register) = &view.load else {
                panic!("nothing is loaded");
            };
            assert!(register.rows.is_empty() && !register.outside_period);
        });
    });
}

#[test]
fn the_first_import_shows_its_newest_month_and_never_everything() {
    let ledger = Ledger::open_in_memory().unwrap();
    let everyday = account(&ledger, "Everyday");
    showing(ledger, None, async move |shown, cx| {
        assert_eq!(shown.view(cx, |view| count(view)), Some(0));
        import_on(
            &shown.ledger,
            everyday,
            &["2026-01-05", "2026-12-05", "2026-12-06"],
        );
        shown.until(cx, |view| count(view) != Some(0)).await;
        assert_eq!(shown.view(cx, |view| count(view)), Some(2));
    });
}

#[test]
fn rows_read_before_the_period_knows_of_them_are_not_shown() {
    let ledger = Ledger::open_in_memory().unwrap();
    let everyday = account(&ledger, "Everyday");
    import_on(&ledger, everyday, &["2026-01-05", "2026-12-05"]);
    let behind = Ledger::open_in_memory().unwrap();
    following(ledger, behind, None, async |shown, cx| {
        shown.settle(cx).await;
        assert_eq!(
            shown.view(cx, |view| view.wanted),
            Some(Shown::NoTransactions)
        );
        assert_eq!(shown.view(cx, |view| count(view)), None);
    });
}
