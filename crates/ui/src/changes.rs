use std::collections::VecDeque;

use gpui::{Context, Entity, EventEmitter, SharedString};
use stacktite_ledger::{Change, Error, Ledger, Result, TransactionId};

use crate::watch::LedgerWatch;

type Make = Box<dyn FnOnce(&Ledger, &[TransactionId]) -> Result<Change> + Send>;

enum Request {
    Make(Vec<TransactionId>, Make),
    Undo,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChangesEvent {
    Made(Vec<TransactionId>),
    Undone(Vec<TransactionId>),
}

pub struct Changes {
    watch: Entity<LedgerWatch>,
    waiting: VecDeque<Request>,
    running: bool,
    last: Option<Change>,
    problem: Option<SharedString>,
}

impl EventEmitter<ChangesEvent> for Changes {}

impl Changes {
    pub fn new(watch: Entity<LedgerWatch>) -> Self {
        Changes {
            watch,
            waiting: VecDeque::new(),
            running: false,
            last: None,
            problem: None,
        }
    }

    pub fn problem(&self) -> Option<&SharedString> {
        self.problem.as_ref()
    }

    pub fn clear_problem(&mut self, cx: &mut Context<Self>) {
        if self.problem.take().is_some() {
            cx.notify();
        }
    }

    pub fn make(
        &mut self,
        rows: Vec<TransactionId>,
        make: impl FnOnce(&Ledger, &[TransactionId]) -> Result<Change> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        if !rows.is_empty() {
            self.request(Request::Make(rows, Box::new(make)), cx);
        }
    }

    pub fn undo(&mut self, cx: &mut Context<Self>) {
        self.request(Request::Undo, cx);
    }

    fn request(&mut self, request: Request, cx: &mut Context<Self>) {
        self.clear_problem(cx);
        self.waiting.push_back(request);
        self.run_next(cx);
    }

    fn run_next(&mut self, cx: &mut Context<Self>) {
        if self.running {
            return;
        }
        let Some(request) = self.waiting.pop_front() else {
            return;
        };
        let last = self.last.clone();
        if matches!(request, Request::Undo) && last.is_none() {
            return self.run_next(cx);
        }
        self.running = true;
        let written = self.watch.update(cx, |watch, cx| {
            watch.write(move |ledger| run(ledger, request, last), cx)
        });
        cx.spawn(async move |this, cx| {
            let written = written.await;
            this.update(cx, |changes, cx| {
                changes.running = false;
                changes.finished(written, cx);
                changes.run_next(cx);
            })
            .ok();
        })
        .detach();
    }

    fn finished(&mut self, written: Written, cx: &mut Context<Self>) {
        match written {
            Written::Made(rows, change) => {
                if !change.is_empty() {
                    self.last = Some(change);
                }
                cx.emit(ChangesEvent::Made(rows));
            }
            Written::Undone(rows) => {
                self.last = None;
                cx.emit(ChangesEvent::Undone(rows));
            }
            Written::NotMade(problem) => {
                self.problem = Some(problem);
                while matches!(self.waiting.front(), Some(Request::Undo)) {
                    self.waiting.pop_front();
                }
            }
            Written::NotUndone(problem) => self.problem = Some(problem),
        }
        cx.notify();
    }
}

enum Written {
    Made(Vec<TransactionId>, Change),
    Undone(Vec<TransactionId>),
    NotMade(SharedString),
    NotUndone(SharedString),
}

fn run(ledger: &Ledger, request: Request, last: Option<Change>) -> Written {
    match (request, last) {
        (Request::Make(rows, make), _) => match make(ledger, &rows) {
            Ok(change) => Written::Made(rows, change),
            Err(error) => Written::NotMade(format!("Nothing was changed: {error}.").into()),
        },
        (Request::Undo, Some(change)) => match ledger.undo_change(&change) {
            Ok(()) => Written::Undone(change.transactions().collect()),
            Err(error) => Written::NotUndone(undo_problem(&error)),
        },
        (Request::Undo, None) => Written::Undone(Vec::new()),
    }
}

fn undo_problem(error: &Error) -> SharedString {
    match error {
        Error::ChangeOutdated => {
            "The last change can\u{2019}t be undone, because it was changed again somewhere else."
                .into()
        }
        error => format!("Nothing was undone: {error}.").into(),
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use std::time::Duration;

    use gpui::{AsyncApp, prelude::*};
    use stacktite_ledger::{CategoryId, TransactionFilter};

    use super::*;
    use crate::synthetic::{account, import_on};

    fn with_changes(test: impl AsyncFnOnce(Ledger, Entity<Changes>, &mut AsyncApp) + 'static) {
        gpui_platform::headless().run(move |cx| {
            let ledger = Ledger::open_in_memory().unwrap();
            let everyday = account(&ledger, "Everyday");
            import_on(&ledger, everyday, &["2026-12-01", "2026-12-02"]);
            let watch = cx.new(|cx| LedgerWatch::new(ledger.clone(), cx));
            let changes = cx.new(|_| Changes::new(watch));
            cx.spawn(async move |cx| {
                test(ledger, changes, cx).await;
                cx.update(|cx| cx.quit());
            })
            .detach();
        });
    }

    async fn finish(changes: &Entity<Changes>, cx: &mut AsyncApp) {
        for _ in 0..400 {
            if changes.read_with(cx, |changes, _| {
                !changes.running && changes.waiting.is_empty()
            }) {
                return;
            }
            let wait = Duration::from_millis(5);
            cx.background_executor().timer(wait).await;
        }
        panic!("the changes never finished");
    }

    fn rows(ledger: &Ledger) -> Vec<(TransactionId, Option<CategoryId>)> {
        let everything = TransactionFilter::everything();
        let (_, page) = ledger.list_transactions(&everything, None, 10).unwrap();
        let rows = page.transactions.iter();
        rows.map(|row| (row.id, row.category)).collect()
    }

    fn fails(_: &Ledger, _: &[TransactionId]) -> Result<Change> {
        Err(Error::NotATransfer)
    }

    #[test]
    fn an_undo_asked_for_before_a_change_failed_does_not_reach_the_one_before() {
        with_changes(async |ledger, changes, cx| {
            let ids: Vec<_> = rows(&ledger).iter().map(|(id, _)| *id).collect();
            let bills = Some(ledger.list_categories().unwrap().1[0].id);
            changes.update(cx, |changes, cx| {
                changes.make(ids.clone(), move |l, rows| l.set_category(rows, bills), cx);
                changes.make(ids.clone(), fails, cx);
                changes.undo(cx);
            });
            finish(&changes, cx).await;
            assert!(rows(&ledger).iter().all(|(_, category)| *category == bills));
            let problem = changes.read_with(cx, |changes, _| changes.problem().cloned());
            assert_eq!(
                problem.as_deref(),
                Some("Nothing was changed: this transaction isn't marked as a transfer.")
            );

            changes.update(cx, |changes, cx| changes.undo(cx));
            finish(&changes, cx).await;
            assert!(rows(&ledger).iter().all(|(_, category)| category.is_none()));
            assert_eq!(
                changes.read_with(cx, |changes, _| changes.problem().cloned()),
                None
            );
        });
    }

    #[test]
    fn a_failure_is_still_shown_after_the_change_queued_behind_it_is_made() {
        with_changes(async |ledger, changes, cx| {
            let ids: Vec<_> = rows(&ledger).iter().map(|(id, _)| *id).collect();
            let bills = Some(ledger.list_categories().unwrap().1[0].id);
            changes.update(cx, |changes, cx| {
                changes.make(ids.clone(), fails, cx);
                changes.make(ids, move |l, rows| l.set_category(rows, bills), cx);
            });
            finish(&changes, cx).await;
            assert!(rows(&ledger).iter().all(|(_, category)| *category == bills));
            assert!(changes.read_with(cx, |changes, _| changes.problem().is_some()));
        });
    }
}
