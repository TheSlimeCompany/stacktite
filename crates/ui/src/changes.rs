use std::collections::VecDeque;

use gpui::{Context, Entity, EventEmitter, SharedString};
use stacktite_ledger::{Change, Error, Ledger, Result, TransactionId};

use crate::money;
use crate::watch::LedgerWatch;

type Make = Box<dyn FnOnce(&Ledger, &[TransactionId]) -> Result<Change> + Send>;

pub const UNDO_KEY: &str = if cfg!(target_os = "macos") {
    "\u{2318}Z"
} else {
    "Ctrl Z"
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum What {
    CategorySet(SharedString),
    CategoryCleared,
    MarkedTransfer,
    NotTransfer,
    RuleMade(SharedString),
    RuleEdited,
    RuleDeleted,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Deed {
    pub row: Option<SharedString>,
    pub what: What,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Done {
    pub rows: SharedString,
    pub what: SharedString,
}

impl Done {
    fn new(deed: Deed, changed: usize) -> Self {
        let one = deed.row.is_some() || changed == 1;
        let rows: SharedString = match deed.row {
            Some(row) if !row.trim().is_empty() => row,
            _ if one => "1 row".into(),
            _ => counted(changed).into(),
        };
        let what = match deed.what {
            What::CategorySet(name) => format!("set to {name}").into(),
            What::CategoryCleared => "left uncategorised".into(),
            What::MarkedTransfer if one => "marked as a transfer".into(),
            What::MarkedTransfer => "marked as transfers".into(),
            What::NotTransfer if one => "is not a transfer".into(),
            What::NotTransfer => "are not transfers".into(),
            What::RuleEdited => "rule changed".into(),
            What::RuleDeleted => "rule deleted".into(),
            What::RuleMade(name) if changed == 0 => {
                return Done {
                    rows: "Rule made".into(),
                    what: format!("for {name}").into(),
                };
            }
            What::RuleMade(name) => {
                return Done {
                    rows: format!("Rule made \u{b7} {rows}").into(),
                    what: format!("set to {name}").into(),
                };
            }
        };
        Done { rows, what }
    }
}

fn counted(rows: usize) -> String {
    let noun = if rows == 1 { "row" } else { "rows" };
    format!("{} {noun}", money::group(&rows.to_string()))
}

struct Wanted {
    rows: Vec<TransactionId>,
    deed: Deed,
    make: Make,
}

enum Request {
    Make(Wanted),
    Undo,
}

#[derive(Clone)]
struct Last {
    change: Change,
    asked: Vec<TransactionId>,
    what: What,
    done: Done,
}

impl Last {
    fn rows(&self) -> Vec<TransactionId> {
        let changed: Vec<_> = self.change.transactions().collect();
        if changed.is_empty() {
            self.asked.clone()
        } else {
            changed
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChangesEvent {
    Made(Vec<TransactionId>, What),
    NotMade(Vec<TransactionId>, What),
    Undone(Vec<TransactionId>),
}

pub struct Changes {
    watch: Entity<LedgerWatch>,
    waiting: VecDeque<Request>,
    running: bool,
    last: Option<Last>,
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

    pub fn last(&self) -> Option<&Done> {
        self.last.as_ref().map(|last| &last.done)
    }

    pub fn last_rule_change(&self) -> Option<&Done> {
        let last = self.last.as_ref()?;
        matches!(last.what, What::RuleEdited | What::RuleDeleted).then_some(&last.done)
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
        deed: Deed,
        make: impl FnOnce(&Ledger, &[TransactionId]) -> Result<Change> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        if !rows.is_empty() {
            let make = Box::new(make);
            self.request(Request::Make(Wanted { rows, deed, make }), cx);
        }
    }

    pub fn change_rule(
        &mut self,
        words: SharedString,
        what: What,
        make: impl FnOnce(&Ledger) -> Result<Change> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let wanted = Wanted {
            rows: Vec::new(),
            deed: Deed {
                row: Some(words),
                what,
            },
            make: Box::new(move |ledger, _| make(ledger)),
        };
        self.request(Request::Make(wanted), cx);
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
            Written::Made(last) => {
                let made = ChangesEvent::Made(last.asked.clone(), last.what.clone());
                if !last.change.is_empty() {
                    self.last = Some(last);
                }
                cx.emit(made);
            }
            Written::Undone(rows) => {
                self.last = None;
                cx.emit(ChangesEvent::Undone(rows));
            }
            Written::NotMade(rows, what, problem) => {
                self.problem = Some(problem);
                while matches!(self.waiting.front(), Some(Request::Undo)) {
                    self.waiting.pop_front();
                }
                cx.emit(ChangesEvent::NotMade(rows, what));
            }
            Written::NotUndone(error) => {
                if matches!(error, Error::ChangeOutdated) {
                    self.last = None;
                }
                self.problem = Some(undo_problem(&error));
            }
        }
        cx.notify();
    }
}

enum Written {
    Made(Last),
    Undone(Vec<TransactionId>),
    NotMade(Vec<TransactionId>, What, SharedString),
    NotUndone(Error),
}

fn run(ledger: &Ledger, request: Request, last: Option<Last>) -> Written {
    match (request, last) {
        (Request::Make(wanted), _) => match (wanted.make)(ledger, &wanted.rows) {
            Ok(change) => {
                let changed = change.transactions().count();
                Written::Made(Last {
                    what: wanted.deed.what.clone(),
                    done: Done::new(wanted.deed, changed),
                    asked: wanted.rows,
                    change,
                })
            }
            Err(error) => {
                let problem = format!("Nothing was changed: {error}.").into();
                Written::NotMade(wanted.rows, wanted.deed.what, problem)
            }
        },
        (Request::Undo, Some(last)) => match ledger.undo_change(&last.change) {
            Ok(()) => Written::Undone(last.rows()),
            Err(error) => Written::NotUndone(error),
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

    fn deed(row: Option<&'static str>) -> Deed {
        Deed {
            row: row.map(SharedString::from),
            what: What::CategorySet("Bills".into()),
        }
    }

    fn done(changes: &Entity<Changes>, cx: &mut AsyncApp) -> Option<String> {
        changes.read_with(cx, |changes, _| {
            changes
                .last()
                .map(|done| format!("{} {}", done.rows, done.what))
        })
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
                changes.make(
                    ids.clone(),
                    deed(None),
                    move |l, rows| l.set_category(rows, bills),
                    cx,
                );
                changes.make(ids.clone(), deed(None), fails, cx);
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
                changes.make(ids.clone(), deed(None), fails, cx);
                changes.make(
                    ids,
                    deed(None),
                    move |l, rows| l.set_category(rows, bills),
                    cx,
                );
            });
            finish(&changes, cx).await;
            assert!(rows(&ledger).iter().all(|(_, category)| *category == bills));
            assert!(changes.read_with(cx, |changes, _| changes.problem().is_some()));
        });
    }

    #[test]
    fn what_was_last_done_is_told_until_it_is_undone_and_a_failure_leaves_it() {
        with_changes(async |ledger, changes, cx| {
            let ids: Vec<_> = rows(&ledger).iter().map(|(id, _)| *id).collect();
            let bills = Some(ledger.list_categories().unwrap().1[0].id);
            let set = move |l: &Ledger, rows: &[TransactionId]| l.set_category(rows, bills);
            assert_eq!(done(&changes, cx), None);

            changes.update(cx, |changes, cx| {
                changes.make(ids[..1].to_vec(), deed(Some("Corner Shop")), set, cx);
            });
            finish(&changes, cx).await;
            assert_eq!(
                done(&changes, cx).as_deref(),
                Some("Corner Shop set to Bills")
            );

            changes.update(cx, |changes, cx| {
                changes.make(ids.clone(), deed(None), set, cx);
                changes.make(ids.clone(), deed(None), fails, cx);
            });
            finish(&changes, cx).await;
            assert_eq!(done(&changes, cx).as_deref(), Some("1 row set to Bills"));

            changes.update(cx, |changes, cx| changes.undo(cx));
            finish(&changes, cx).await;
            assert_eq!(done(&changes, cx), None);
        });
    }

    #[test]
    fn a_change_that_can_no_longer_be_undone_is_not_offered_again() {
        with_changes(async |ledger, changes, cx| {
            let ids: Vec<_> = rows(&ledger).iter().map(|(id, _)| *id).collect();
            let (_, categories) = ledger.list_categories().unwrap();
            let (bills, other) = (Some(categories[0].id), Some(categories[1].id));
            changes.update(cx, |changes, cx| {
                changes.make(
                    ids.clone(),
                    deed(None),
                    move |l, rows| l.set_category(rows, bills),
                    cx,
                );
            });
            finish(&changes, cx).await;
            ledger.set_category(&ids[..1], other).unwrap();
            changes.update(cx, |changes, cx| changes.undo(cx));
            finish(&changes, cx).await;
            assert_eq!(done(&changes, cx), None);
            let problem = changes.read_with(cx, |changes, _| changes.problem().cloned());
            assert!(problem.unwrap().contains("can\u{2019}t be undone"));
            assert_eq!(rows(&ledger)[1].1, bills);
        });
    }

    #[test]
    fn a_deed_names_its_one_row_or_counts_them() {
        let told = |row: Option<&'static str>, what: What, changed| {
            let row = row.map(SharedString::from);
            let done = Done::new(Deed { row, what }, changed);
            format!("{} {}", done.rows, done.what)
        };
        let set = || What::CategorySet("Eating out".into());
        assert_eq!(told(Some("LANTERN"), set(), 1), "LANTERN set to Eating out");
        assert_eq!(told(Some(" "), set(), 1), "1 row set to Eating out");
        assert_eq!(told(None, set(), 3), "3 rows set to Eating out");
        assert_eq!(told(None, set(), 1), "1 row set to Eating out");
        assert_eq!(
            told(None, What::CategoryCleared, 1_200),
            "1,200 rows left uncategorised"
        );
        assert_eq!(
            told(Some("CARD PAYMENT"), What::MarkedTransfer, 2),
            "CARD PAYMENT marked as a transfer"
        );
        assert_eq!(
            told(Some("CARD PAYMENT"), What::NotTransfer, 0),
            "CARD PAYMENT is not a transfer"
        );
        assert_eq!(told(None, What::NotTransfer, 2), "2 rows are not transfers");
        let rule = |changed| told(None, What::RuleMade("Eating out".into()), changed);
        assert_eq!(rule(7), "Rule made \u{b7} 7 rows set to Eating out");
        assert_eq!(rule(1), "Rule made \u{b7} 1 row set to Eating out");
        assert_eq!(rule(0), "Rule made for Eating out");
    }
}
