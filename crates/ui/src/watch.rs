//! Noticing that the ledger has changed, so open views can reload.
//!
//! [`LedgerWatch`] is the app's one watcher. It asks [`Ledger::revision`] once
//! a second on the background executor and notifies its observers only when
//! the revision has moved, whether this process or another one (such as an MCP
//! server) committed. The app's own writes go through [`LedgerWatch::write`],
//! which checks straight after the write instead of waiting for the next tick.
//! Polling is the designed mechanism (ADR-0001): no file watchers, lock files
//! or IPC.
//!
//! A view observes the watch and keeps a [`Freshness`], which holds the
//! revision its data was read at and decides when to load again. Views don't
//! poll the ledger themselves.

use std::mem;
use std::time::Duration;

use gpui::{Context, Task, prelude::*};
use stacktite_ledger::{Ledger, Revision};

/// How often the watch asks the ledger whether anything has changed. Asking is
/// cheap, and nothing reloads or redraws unless the answer has moved.
pub const CHECK_EVERY: Duration = Duration::from_secs(1);

/// The app's watcher on the ledger. Create one with `cx.new`, hand its entity
/// to each view, and have views observe it with `cx.observe`.
///
/// It notifies when the revision it last saw changes, including the first time
/// it sees one, and at no other time. Each observer compares
/// [`revision`](Self::revision) with what it shows, through [`Freshness`].
pub struct LedgerWatch {
    ledger: Ledger,
    /// The latest revision a check returned, or `None` before the first.
    revision: Option<Revision>,
    /// True while a check runs, so checks never overlap.
    checking: bool,
    /// Set when a check is asked for while one runs: the running one may have
    /// read before the change that prompted the request.
    check_again: bool,
    _poll: Task<()>,
}

impl LedgerWatch {
    /// Starts watching `ledger`. The first check runs one [`CHECK_EVERY`] from
    /// now; views load their own data when they open.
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
            _poll: poll,
        }
    }

    /// The ledger being watched. Views clone it to read on the background
    /// executor; writes go through [`write`](Self::write) instead.
    pub fn ledger(&self) -> &Ledger {
        &self.ledger
    }

    /// The latest revision a check returned, or `None` before the first.
    pub fn revision(&self) -> Option<Revision> {
        self.revision
    }

    /// Runs `write` against the ledger on the background executor, then checks
    /// the revision at once, so every view shows the change without waiting
    /// for the next tick. A write that fails changes no revision, so the check
    /// finds nothing and nothing reloads.
    ///
    /// The returned task resolves to `write`'s result. Await it or detach it:
    /// as with any GPUI task, dropping it may cancel the write before it runs.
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

    /// Reads the revision on the background executor and notifies if it has
    /// moved. If a check is already running, another follows it.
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
                // A failed check changes nothing; the next one tries again.
                if let Ok(revision) = revision
                    && watch.revision != Some(revision)
                {
                    watch.revision = Some(revision);
                    cx.notify();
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

/// How current a view's data is, and when the view should load it again: the
/// view-side half of [`LedgerWatch`].
///
/// A view keeps one, asks [`start`](Self::start) before its first load, asks
/// [`changed`](Self::changed) whenever the watch notifies, and reports each
/// finished load to [`loaded`](Self::loaded). Each returns true when the view
/// should start a load now. One load runs at a time, and a change that lands
/// while one runs is never lost: the view loads again when it finishes.
///
/// It holds no GPUI state, so its rules are tested without a window.
#[derive(Debug, Default)]
pub struct Freshness {
    /// The revision the shown data, or the shown error, was read at.
    shown: Option<Revision>,
    /// True while a load runs.
    loading: bool,
    /// The newest revision the watch reported while a load ran, if any. The
    /// load may have read before it.
    missed: Option<Revision>,
}

impl Freshness {
    /// For a view's first load, or one it wants regardless of the revision.
    /// False only if a load is already running.
    pub fn start(&mut self) -> bool {
        !mem::replace(&mut self.loading, true)
    }

    /// The watch reports `latest`. True if what the view shows was read at
    /// another revision and no load is running. If one is, it notes `latest`
    /// and [`loaded`](Self::loaded) decides.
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

    /// A load finished, having read at `read_at`: the revision its use case
    /// returned, or for a failed read the revision taken just before it, so a
    /// failure isn't retried until the data moves on. `None` means the
    /// revision itself couldn't be read, and the next change loads again.
    ///
    /// True if the watch reported a change while the load ran that the load
    /// may not have seen; the view should load again at once.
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

    /// A ledger and a way to move its revision on.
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

        /// Commits a change and returns the revision after it.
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

    /// A view that has finished its first load at `at`.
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
        // The load reads at `read_at`; then another commit lands and the
        // watch reports it before the load finishes.
        assert!(!freshness.changed(ledger.commit()));
        assert!(freshness.loaded(Some(read_at)));
        // The second load is the running one: nothing else starts.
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
}
