use std::mem;
use std::time::Duration;

use gpui::{Context, Task, prelude::*};
use stacktite_ledger::{Ledger, Revision};

pub const CHECK_EVERY: Duration = Duration::from_secs(1);

pub struct LedgerWatch {
    ledger: Ledger,
    revision: Option<Revision>,
    checking: bool,
    check_again: bool,
    poll: Option<Task<()>>,
}

impl LedgerWatch {
    pub fn new(ledger: Ledger, cx: &mut Context<Self>) -> Self {
        let poll = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(CHECK_EVERY).await;
                if this.update(cx, |watch, cx| watch.check(cx)).is_err() {
                    break;
                }
            }
        });
        LedgerWatch {
            ledger,
            revision: None,
            checking: false,
            check_again: false,
            poll: Some(poll),
        }
    }

    pub fn ledger(&self) -> &Ledger {
        &self.ledger
    }

    pub fn revision(&self) -> Option<Revision> {
        self.revision
    }

    pub fn is_outdated(&self) -> bool {
        self.ledger.is_outdated()
    }

    pub fn write<T: Send + 'static>(
        &self,
        write: impl FnOnce(&Ledger) -> T + Send + 'static,
        cx: &mut Context<Self>,
    ) -> Task<T> {
        let ledger = self.ledger.clone();
        let written = cx.background_spawn(async move { write(&ledger) });
        cx.spawn(async move |this, cx| {
            let value = written.await;
            this.update(cx, |watch, cx| watch.check(cx)).ok();
            value
        })
    }

    fn check(&mut self, cx: &mut Context<Self>) {
        if self.checking {
            self.check_again = true;
            return;
        }
        self.checking = true;
        let ledger = self.ledger.clone();
        cx.spawn(async move |this, cx| {
            let revision = cx.background_spawn(async move { ledger.revision() }).await;
            this.update(cx, |watch, cx| {
                watch.checking = false;
                if let Ok(revision) = revision
                    && watch.revision != Some(revision)
                {
                    watch.revision = Some(revision);
                    cx.notify();
                }
                if watch.is_outdated() {
                    if watch.poll.take().is_some() {
                        cx.notify();
                    }
                    return;
                }
                if mem::take(&mut watch.check_again) {
                    watch.check(cx);
                }
            })
            .ok();
        })
        .detach();
    }
}

#[derive(Debug, Default)]
pub struct Freshness {
    shown: Option<Revision>,
    loading: bool,
    missed: Option<Revision>,
}

impl Freshness {
    pub fn start(&mut self) -> bool {
        !mem::replace(&mut self.loading, true)
    }

    pub fn changed(&mut self, latest: Revision) -> bool {
        if self.shown == Some(latest) {
            return false;
        }
        if self.loading {
            self.missed = Some(latest);
            return false;
        }
        self.loading = true;
        true
    }

    pub fn loaded(&mut self, read_at: Option<Revision>) -> bool {
        self.shown = read_at;
        match self.missed.take() {
            Some(missed) if Some(missed) != read_at => true,
            _ => {
                self.loading = false;
                false
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use stacktite_core::{Account, AccountKind, Currency};

    use super::*;

    struct Moving {
        ledger: Ledger,
        accounts: usize,
    }

    impl Moving {
        fn new() -> Self {
            Moving {
                ledger: Ledger::open_in_memory().unwrap(),
                accounts: 0,
            }
        }

        fn now(&self) -> Revision {
            self.ledger.revision().unwrap()
        }

        fn commit(&mut self) -> Revision {
            self.accounts += 1;
            let account = Account::new(
                &format!("Account {}", self.accounts),
                AccountKind::Current,
                Currency::new("GBP").unwrap(),
                None,
            )
            .unwrap();
            self.ledger.create_account(&account).unwrap();
            self.now()
        }
    }

    fn shown_at(at: Revision) -> Freshness {
        let mut freshness = Freshness::default();
        assert!(freshness.start());
        assert!(!freshness.loaded(Some(at)));
        freshness
    }

    #[test]
    fn the_first_load_starts_once() {
        let mut freshness = Freshness::default();
        assert!(freshness.start());
        assert!(!freshness.start());
    }

    #[test]
    fn a_change_past_what_is_shown_loads() {
        let mut ledger = Moving::new();
        let mut freshness = shown_at(ledger.now());
        assert!(freshness.changed(ledger.commit()));
    }

    #[test]
    fn the_revision_already_shown_loads_nothing() {
        let ledger = Moving::new();
        let mut freshness = shown_at(ledger.now());
        assert!(!freshness.changed(ledger.now()));
    }

    #[test]
    fn a_second_load_never_starts_while_one_runs() {
        let mut ledger = Moving::new();
        let mut freshness = shown_at(ledger.now());
        assert!(freshness.changed(ledger.commit()));
        assert!(!freshness.changed(ledger.commit()));
        assert!(!freshness.start());
    }

    #[test]
    fn a_change_while_loading_loads_again_when_the_load_read_before_it() {
        let mut ledger = Moving::new();
        let mut freshness = shown_at(ledger.now());
        let read_at = ledger.commit();
        assert!(freshness.changed(read_at));
        assert!(!freshness.changed(ledger.commit()));
        assert!(freshness.loaded(Some(read_at)));
        assert!(!freshness.start());
        let latest = ledger.now();
        assert!(!freshness.loaded(Some(latest)));
        assert!(!freshness.changed(latest));
    }

    #[test]
    fn a_change_the_running_load_already_read_loads_nothing_more() {
        let mut ledger = Moving::new();
        let mut freshness = shown_at(ledger.now());
        let latest = ledger.commit();
        assert!(freshness.changed(latest));
        assert!(!freshness.changed(latest));
        assert!(!freshness.loaded(Some(latest)));
        assert!(freshness.start(), "the load should have finished");
    }

    #[test]
    fn a_failed_read_is_retried_only_once_the_data_moves_on() {
        let mut ledger = Moving::new();
        let mut freshness = shown_at(ledger.now());
        let failed_at = ledger.commit();
        assert!(freshness.changed(failed_at));
        assert!(!freshness.loaded(Some(failed_at)));
        assert!(!freshness.changed(failed_at));
        assert!(freshness.changed(ledger.commit()));
    }

    #[test]
    fn an_unreadable_revision_loads_again_on_the_next_change() {
        let mut ledger = Moving::new();
        let mut freshness = shown_at(ledger.now());
        assert!(freshness.changed(ledger.commit()));
        assert!(!freshness.loaded(None));
        assert!(freshness.changed(ledger.now()));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn an_outdated_ledger_is_reported_and_ends_the_checks() {
        gpui_platform::headless().run(|cx| {
            let ledger = Ledger::open_in_memory().unwrap();
            let watch = cx.new(|cx| LedgerWatch::new(ledger.clone(), cx));
            let reported = std::rc::Rc::new(std::cell::Cell::new(false));
            let report = reported.clone();
            cx.observe(&watch, move |watch, cx| {
                report.set(watch.read(cx).is_outdated())
            })
            .detach();
            cx.spawn(async move |cx| {
                cx.background_executor().timer(CHECK_EVERY * 3 / 2).await;
                assert!(watch.read_with(cx, |watch, _| watch.poll.is_some()));
                assert!(!reported.get());

                ledger.upgrade_as_a_newer_build_would().unwrap();
                ledger.list_accounts().unwrap_err();
                cx.background_executor().timer(CHECK_EVERY * 3 / 2).await;

                assert!(reported.get());
                assert!(watch.read_with(cx, |watch, _| watch.poll.is_none()));
                cx.update(|cx| cx.quit());
            })
            .detach();
        });
    }
}
