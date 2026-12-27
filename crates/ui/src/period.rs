pub(crate) mod months;

use gpui::{Context, Entity, SharedString, Subscription, prelude::*};
use stacktite_core::MonthRange;
use stacktite_ledger::{ChosenPeriod, LedgerPeriod};

use crate::watch::{Freshness, LedgerWatch};
pub use months::{Months, Step};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shown {
    NoTransactions,
    Months(MonthRange),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Choice(Option<ChosenPeriod>);

#[derive(Debug, PartialEq, Eq)]
enum State {
    Reading,
    Unreadable(SharedString),
    Read(LedgerPeriod),
}

pub struct AppPeriod {
    watch: Entity<LedgerWatch>,
    freshness: Freshness,
    state: State,
    saving: bool,
    _watch: Subscription,
}

impl AppPeriod {
    pub fn new(watch: Entity<LedgerWatch>, cx: &mut Context<Self>) -> Self {
        let subscription = cx.observe(&watch, |period: &mut Self, watch, cx| {
            if let Some(latest) = watch.read(cx).revision()
                && period.freshness.changed(latest)
            {
                period.load(cx);
            }
        });
        let mut period = AppPeriod {
            watch,
            freshness: Freshness::default(),
            state: State::Reading,
            saving: false,
            _watch: subscription,
        };
        if period.freshness.start() {
            period.load(cx);
        }
        period
    }

    pub fn months(&self) -> Option<Months> {
        match &self.state {
            State::Read(period) => Months::new(*period),
            _ => None,
        }
    }

    pub fn shown(&self) -> Option<Shown> {
        match &self.state {
            State::Read(period) => Some(match Months::new(*period) {
                Some(months) => Shown::Months(months.shown()),
                None => Shown::NoTransactions,
            }),
            _ => None,
        }
    }

    pub fn is_all_time(&self) -> bool {
        self.chosen() == Some(ChosenPeriod::AllTime)
    }

    pub fn problem(&self) -> Option<&SharedString> {
        match &self.state {
            State::Unreadable(message) => Some(message),
            _ => None,
        }
    }

    pub fn step(&mut self, step: Step, cx: &mut Context<Self>) {
        if let Some(months) = self.months().and_then(|months| months.stepped(step)) {
            self.choose(ChosenPeriod::Months(months), cx);
        }
    }

    pub fn choose(&mut self, chosen: ChosenPeriod, cx: &mut Context<Self>) {
        self.set(Some(chosen), cx);
    }

    pub fn choice(&self) -> Option<Choice> {
        match &self.state {
            State::Read(period) => Some(Choice(period.chosen)),
            _ => None,
        }
    }

    pub fn return_to(&mut self, choice: Choice, cx: &mut Context<Self>) {
        self.set(choice.0, cx);
    }

    fn set(&mut self, chosen: Option<ChosenPeriod>, cx: &mut Context<Self>) {
        if let State::Read(period) = &mut self.state
            && period.chosen != chosen
        {
            period.chosen = chosen;
            cx.notify();
            self.save(cx);
        }
    }

    pub fn chosen(&self) -> Option<ChosenPeriod> {
        self.choice()?.0
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        let chosen = self.chosen();
        self.saving = true;
        let write = self.watch.update(cx, |watch, cx| {
            watch.write(
                move |ledger| match chosen {
                    Some(chosen) => ledger.choose_period(chosen),
                    None => ledger.forget_period(),
                },
                cx,
            )
        });
        cx.spawn(async move |this, cx| {
            if let Err(error) = write.await {
                eprintln!("stacktite: could not remember the period: {error}");
            }
            this.update(cx, |period, cx| {
                period.saving = false;
                if period.chosen() != chosen {
                    period.save(cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let ledger = self.watch.read(cx).ledger().clone();
        cx.spawn(async move |this, cx| {
            let (before, result) = cx
                .background_spawn(async move { (ledger.revision().ok(), ledger.period()) })
                .await;
            this.update(cx, |period, cx| {
                let (read_at, state) = match (result, &period.state) {
                    (Ok((revision, read)), State::Read(shown)) => (
                        Some(revision),
                        Some(State::Read(LedgerPeriod {
                            covered: read.covered,
                            chosen: shown.chosen,
                        })),
                    ),
                    (Ok((revision, read)), _) => (Some(revision), Some(State::Read(read))),
                    (Err(_), State::Read(_)) => (before, None),
                    (Err(error), _) => (before, Some(State::Unreadable(error.to_string().into()))),
                };
                let again = period.freshness.loaded(read_at);
                if let Some(state) = state.filter(|state| *state != period.state) {
                    period.state = state;
                    cx.notify();
                }
                if again {
                    period.load(cx);
                }
            })
            .ok();
        })
        .detach();
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;
    use std::time::Duration;

    use gpui::AsyncApp;
    use stacktite_ledger::Ledger;

    use super::months::tests::range;
    use super::*;
    use crate::synthetic::{account, import_on};

    fn months(first: &str, last: &str) -> Option<Shown> {
        Some(Shown::Months(range(first, last)))
    }

    fn with_a_period(
        ledger: Ledger,
        test: impl AsyncFnOnce(Entity<AppPeriod>, &mut AsyncApp) + 'static,
    ) {
        gpui_platform::headless().run(move |cx| {
            let watch = cx.new(|cx| LedgerWatch::new(ledger, cx));
            let period = cx.new(|cx| AppPeriod::new(watch, cx));
            cx.spawn(async move |cx| {
                until(&period, cx, |period| period.shown().is_some()).await;
                test(period, cx).await;
                cx.update(|cx| cx.quit());
            })
            .detach();
        });
    }

    async fn until(
        period: &Entity<AppPeriod>,
        cx: &mut AsyncApp,
        reached: impl Fn(&AppPeriod) -> bool,
    ) {
        for _ in 0..400 {
            if period.read_with(cx, |period, _| reached(period)) {
                return;
            }
            let wait = Duration::from_millis(10);
            cx.background_executor().timer(wait).await;
        }
        panic!("the period never got there");
    }

    #[test]
    fn an_import_that_reaches_a_later_month_moves_the_period_until_one_is_chosen() {
        let ledger = Ledger::open_in_memory().unwrap();
        let everyday = account(&ledger, "Everyday");
        let writer = ledger.clone();
        with_a_period(ledger, async move |period, cx| {
            assert_eq!(
                period.read_with(cx, |period, _| period.shown()),
                Some(Shown::NoTransactions)
            );

            import_on(&writer, everyday, &["2026-10-03", "2026-11-04"]);
            let november = months("2026-11", "2026-11");
            until(&period, cx, |period| period.shown() == november).await;

            import_on(&writer, everyday, &["2026-12-05"]);
            let december = months("2026-12", "2026-12");
            until(&period, cx, |period| period.shown() == december).await;

            period.update(cx, |period, cx| period.step(Step::Back, cx));
            import_on(&writer, everyday, &["2027-01-06"]);
            let january = range("2027-01", "2027-01").last();
            until(&period, cx, |period| {
                period.months().unwrap().covered().last() == january
            })
            .await;
            assert_eq!(period.read_with(cx, |period, _| period.shown()), november);
        });
    }

    #[test]
    fn months_taken_away_by_an_undo_bring_the_choice_back_when_they_return() {
        let ledger = Ledger::open_in_memory().unwrap();
        let everyday = account(&ledger, "Everyday");
        import_on(&ledger, everyday, &["2026-10-03"]);
        import_on(&ledger, everyday, &["2026-12-05"]);
        let writer = ledger.clone();
        with_a_period(ledger, async move |period, cx| {
            let december = months("2026-12", "2026-12");
            let chosen = ChosenPeriod::Months(range("2026-12", "2026-12"));
            period.update(cx, |period, cx| period.choose(chosen, cx));

            let newest = writer.list_imports(everyday).unwrap().1.imports.remove(0);
            writer.undo_import(newest.id, &newest.undo).unwrap();
            let october = months("2026-10", "2026-10");
            until(&period, cx, |period| period.shown() == october).await;

            import_on(&writer, everyday, &["2026-12-05"]);
            until(&period, cx, |period| period.shown() == december).await;
        });
    }

    #[test]
    fn choices_made_while_one_is_being_saved_leave_the_latest_saved() {
        let ledger = Ledger::open_in_memory().unwrap();
        let everyday = account(&ledger, "Everyday");
        import_on(&ledger, everyday, &["2026-01-03", "2026-12-05"]);
        let saved = ledger.clone();
        with_a_period(ledger, async move |period, cx| {
            for _ in 0..5 {
                period.update(cx, |period, cx| period.step(Step::Back, cx));
            }
            let july = range("2026-07", "2026-07");
            assert_eq!(
                period.read_with(cx, |period, _| period.shown()),
                Some(Shown::Months(july))
            );
            until(&period, cx, |period| !period.saving).await;
            assert_eq!(
                saved.period().unwrap().1.chosen,
                Some(ChosenPeriod::Months(july))
            );
        });
    }

    #[test]
    fn the_period_survives_a_restart() {
        let ledger = Ledger::open_in_memory().unwrap();
        let everyday = account(&ledger, "Everyday");
        import_on(&ledger, everyday, &["2026-01-03", "2026-12-05"]);
        let again = ledger.clone();
        with_a_period(ledger, async |period, cx| {
            period.update(cx, |period, cx| period.step(Step::Back, cx));
            until(&period, cx, |period| !period.saving).await;
        });
        with_a_period(again, async |period, cx| {
            assert_eq!(
                period.read_with(cx, |period, _| period.shown()),
                months("2026-11", "2026-11")
            );
        });
    }

    #[test]
    fn saving_a_choice_tells_the_places_once() {
        let ledger = Ledger::open_in_memory().unwrap();
        let everyday = account(&ledger, "Everyday");
        import_on(&ledger, everyday, &["2026-01-03", "2026-12-05"]);
        with_a_period(ledger, async |period, cx| {
            let told = Rc::new(Cell::new(0));
            let count = told.clone();
            cx.update(|cx| {
                cx.observe(&period, move |_, _| count.set(count.get() + 1))
                    .detach();
            });
            period.update(cx, |period, cx| period.step(Step::Back, cx));
            until(&period, cx, |period| !period.saving).await;
            let wait = Duration::from_millis(300);
            cx.background_executor().timer(wait).await;
            assert_eq!(told.get(), 1);
        });
    }

    #[test]
    fn a_choice_that_cannot_be_saved_is_still_shown() {
        let ledger = Ledger::open_in_memory().unwrap();
        let everyday = account(&ledger, "Everyday");
        import_on(&ledger, everyday, &["2026-01-03", "2026-12-05"]);
        let newer = ledger.clone();
        with_a_period(ledger, async move |period, cx| {
            newer.upgrade_as_a_newer_build_would().unwrap();
            period.update(cx, |period, cx| period.step(Step::Back, cx));
            until(&period, cx, |period| !period.saving).await;
            assert_eq!(
                period.read_with(cx, |period, _| period.shown()),
                months("2026-11", "2026-11")
            );
        });
    }
}
