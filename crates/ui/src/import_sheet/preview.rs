use std::mem;

use gpui::SharedString;
use stacktite_ledger::Error as LedgerError;

use super::model::{Prepared, Summary, Target};
use crate::places::accounts::form;

#[derive(Default)]
pub struct Preview {
    phase: Phase,
    preparations: u64,
}

enum Phase {
    Waiting {
        add_failure: Option<SharedString>,
    },
    Preparing {
        preparation: Preparation,
        earlier: Option<Shown>,
        add_failure: Option<SharedString>,
    },
    Failed {
        message: SharedString,
        add_failure: Option<SharedString>,
    },
    Ready {
        shown: Shown,
        add_failure: Option<SharedString>,
    },
    Adding {
        shown: Shown,
        prepare_after: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Preparation {
    number: u64,
    pub target: Target,
}

struct Shown {
    prepared: Box<Prepared>,
    marked_at: usize,
    show_skipped: bool,
}

impl Default for Phase {
    fn default() -> Self {
        Phase::Waiting { add_failure: None }
    }
}

impl Shown {
    fn new(mut prepared: Prepared, earlier: Option<Shown>) -> Shown {
        let Some(earlier) = earlier else {
            return Shown {
                prepared: Box::new(prepared),
                marked_at: 0,
                show_skipped: false,
            };
        };
        prepared.keep_choices_from(&earlier.prepared);
        let marked_at = earlier
            .prepared
            .summary
            .marked_row(earlier.marked_at)
            .and_then(|(line, _)| prepared.summary.marked_at_line(line))
            .unwrap_or(0);
        Shown {
            prepared: Box::new(prepared),
            marked_at,
            show_skipped: earlier.show_skipped,
        }
    }
}

impl Preview {
    pub fn prepare(&mut self, target: Option<Target>) -> Option<Preparation> {
        let (earlier, add_failure) = match mem::take(&mut self.phase) {
            Phase::Adding { shown, .. } => {
                self.phase = Phase::Adding {
                    shown,
                    prepare_after: true,
                };
                return None;
            }
            Phase::Waiting { add_failure } | Phase::Failed { add_failure, .. } => {
                (None, add_failure)
            }
            Phase::Preparing {
                earlier,
                add_failure,
                ..
            } => (earlier, add_failure),
            Phase::Ready { shown, add_failure } => (Some(shown), add_failure),
        };
        let Some(target) = target else {
            self.phase = Phase::Waiting { add_failure };
            return None;
        };
        self.preparations += 1;
        let preparation = Preparation {
            number: self.preparations,
            target,
        };
        self.phase = Phase::Preparing {
            preparation,
            earlier: earlier.filter(|shown| shown.prepared.target == target),
            add_failure,
        };
        Some(preparation)
    }

    pub fn finish(&mut self, finished: Preparation, result: Result<Prepared, String>) -> bool {
        match mem::take(&mut self.phase) {
            Phase::Preparing {
                preparation,
                earlier,
                add_failure,
            } if preparation == finished => {
                self.phase = match result {
                    Ok(prepared) => Phase::Ready {
                        shown: Shown::new(prepared, earlier),
                        add_failure,
                    },
                    Err(message) => Phase::Failed {
                        message: message.into(),
                        add_failure,
                    },
                };
                true
            }
            phase => {
                self.phase = phase;
                false
            }
        }
    }

    pub fn reset(&mut self) -> bool {
        if self.is_adding() {
            return false;
        }
        self.phase = Phase::default();
        true
    }

    pub fn start_adding(&mut self) -> bool {
        match mem::take(&mut self.phase) {
            Phase::Ready { shown, .. } if shown.prepared.summary.to_add > 0 => {
                self.phase = Phase::Adding {
                    shown,
                    prepare_after: false,
                };
                true
            }
            phase => {
                self.phase = phase;
                false
            }
        }
    }

    pub fn add_failed(&mut self, error: &LedgerError) -> bool {
        match mem::take(&mut self.phase) {
            Phase::Adding {
                shown,
                prepare_after,
            } => {
                self.phase = Phase::Ready {
                    shown,
                    add_failure: add_failure_message(error),
                };
                prepare_after || matches!(error, LedgerError::ImportPreviewOutdated)
            }
            phase => {
                self.phase = phase;
                false
            }
        }
    }

    fn change_left_out(&mut self, change: impl FnOnce(&mut Prepared)) -> bool {
        match &mut self.phase {
            Phase::Preparing {
                earlier: Some(shown),
                add_failure,
                ..
            }
            | Phase::Ready { shown, add_failure } => {
                change(&mut shown.prepared);
                *add_failure = None;
                true
            }
            _ => false,
        }
    }

    pub fn toggle_left_out(&mut self, marked: usize) -> bool {
        if let Some(shown) = self.shown_mut() {
            shown.marked_at = marked;
        }
        self.change_left_out(|prepared| prepared.toggle_left_out(marked))
    }

    pub fn set_all_left_out(&mut self, left_out: bool) -> bool {
        self.change_left_out(|prepared| prepared.set_all_left_out(left_out))
    }

    pub fn move_marked(&mut self, forward: bool) {
        if let Some(shown) = self.shown_mut() {
            let count = shown.prepared.summary.marked.len();
            shown.marked_at = step(shown.marked_at, count, forward);
        }
    }

    pub fn toggle_skipped(&mut self) {
        if let Some(shown) = self.shown_mut() {
            shown.show_skipped = !shown.show_skipped;
        }
    }

    fn shown(&self) -> Option<&Shown> {
        match &self.phase {
            Phase::Waiting { .. } | Phase::Failed { .. } => None,
            Phase::Preparing { earlier, .. } => earlier.as_ref(),
            Phase::Ready { shown, .. } | Phase::Adding { shown, .. } => Some(shown),
        }
    }

    fn shown_mut(&mut self) -> Option<&mut Shown> {
        match &mut self.phase {
            Phase::Waiting { .. } | Phase::Failed { .. } => None,
            Phase::Preparing { earlier, .. } => earlier.as_mut(),
            Phase::Ready { shown, .. } | Phase::Adding { shown, .. } => Some(shown),
        }
    }

    pub fn prepared(&self) -> Option<&Prepared> {
        self.shown().map(|shown| &*shown.prepared)
    }

    pub fn summary(&self) -> Option<&Summary> {
        self.prepared().map(|prepared| &prepared.summary)
    }

    pub fn target(&self) -> Option<Target> {
        self.prepared().map(|prepared| prepared.target)
    }

    pub fn marked_at(&self) -> usize {
        self.shown().map_or(0, |shown| shown.marked_at)
    }

    pub fn marked_row(&self) -> Option<usize> {
        self.summary()?.marked.get(self.marked_at()).copied()
    }

    pub fn shows_skipped(&self) -> bool {
        self.shown().is_some_and(|shown| shown.show_skipped)
    }

    pub fn is_adding(&self) -> bool {
        matches!(self.phase, Phase::Adding { .. })
    }

    pub fn can_add(&self) -> bool {
        matches!(&self.phase, Phase::Ready { shown, .. } if shown.prepared.summary.to_add > 0)
    }

    pub fn nothing_new(&self) -> bool {
        self.summary().is_some_and(Summary::nothing_new)
    }

    pub fn failure(&self) -> Option<&SharedString> {
        match &self.phase {
            Phase::Failed { message, .. } => Some(message),
            _ => None,
        }
    }

    pub fn add_failure(&self) -> Option<&SharedString> {
        match &self.phase {
            Phase::Waiting { add_failure }
            | Phase::Preparing { add_failure, .. }
            | Phase::Failed { add_failure, .. }
            | Phase::Ready { add_failure, .. } => add_failure.as_ref(),
            Phase::Adding { .. } => None,
        }
    }
}

fn add_failure_message(error: &LedgerError) -> Option<SharedString> {
    if form::duplicate_name_message(error).is_some() {
        return None;
    }
    Some(if matches!(error, LedgerError::ImportPreviewOutdated) {
        "The account changed while the sheet was open, so nothing was added. Check the rows again."
            .into()
    } else {
        format!("Stacktite couldn\u{2019}t import the file, so nothing was added: {error}.").into()
    })
}

fn step(at: usize, len: usize, forward: bool) -> usize {
    if forward {
        (at + 1).min(len.saturating_sub(1))
    } else {
        at.saturating_sub(1)
    }
}

#[cfg(test)]
mod tests {
    use stacktite_core::{
        Account, AccountKind, AmountColumns, CsvDelimiter, CsvMapping, Currency, DateOrder,
        DecimalSeparator, MoneyOut,
    };
    use stacktite_ledger::{AccountId, Ledger};

    use super::super::model::{self, Mark};
    use super::*;

    const HELD: &[u8] = b"Date,Payee,Amount,Id\n\
        28/11/2026,TOWN HALL CAR PARK,-4.50,A1\n\
        29/11/2026,GREENWAY SUPERMARKET,-61.40,A2\n\
        30/11/2026,HILLSIDE PHARMACY,-14.20,A3\n";

    const REISSUED: &[u8] = b"Date,Payee,Amount,Id\n\
        28/11/2026,TOWN HALL CAR PARK,-4.50,B1\n\
        29/11/2026,GREENWAY SUPERMARKET,-61.40,B2\n\
        30/11/2026,HILLSIDE PHARMACY,-14.20,A3\n\
        01/12/2026,CORNER SHOP,-2.00,B4\n";

    const LATER: &[u8] = b"Date,Payee,Amount,Id\n01/12/2026,CORNER SHOP,-2.00,C1\n";

    fn gbp() -> Currency {
        Currency::new("GBP").unwrap()
    }

    fn named(name: &str) -> Account {
        Account::new(name, AccountKind::Current, gbp(), None).unwrap()
    }

    fn existing(id: AccountId) -> Target {
        Target::Existing {
            id,
            currency: gbp(),
        }
    }

    fn read(ledger: &Ledger, target: Target, file: &[u8]) -> Prepared {
        let mapping = CsvMapping {
            delimiter: CsvDelimiter::Comma,
            header_rows: 1,
            date_column: 0,
            date_order: DateOrder::DayMonthYear,
            amount: AmountColumns::Signed(2),
            money_out: MoneyOut::Negative,
            decimal_separator: DecimalSeparator::Point,
            payee_column: 1,
            memo_column: None,
            pending: None,
            transaction_id_column: Some(3),
        };
        model::prepare(ledger, file, &mapping, target, "dec.csv", 2026).unwrap()
    }

    fn holding() -> (Ledger, Target) {
        let ledger = Ledger::open_in_memory().unwrap();
        let target = existing(ledger.create_account(&named("Everyday")).unwrap());
        model::commit(&ledger, &read(&ledger, target, HELD)).unwrap();
        (ledger, target)
    }

    fn finish(preview: &mut Preview, ledger: &Ledger, preparation: Preparation) {
        let prepared = read(ledger, preparation.target, REISSUED);
        assert!(preview.finish(preparation, Ok(prepared)));
    }

    fn ready(ledger: &Ledger, target: Target) -> Preview {
        let mut preview = Preview::default();
        let preparation = preview.prepare(Some(target)).unwrap();
        finish(&mut preview, ledger, preparation);
        assert!(preview.can_add());
        preview
    }

    fn adding(ledger: &Ledger, target: Target) -> Preview {
        let mut preview = ready(ledger, target);
        assert!(preview.start_adding());
        preview
    }

    fn marks(preview: &Preview) -> Vec<Mark> {
        let summary = preview.summary().unwrap();
        (0..summary.marked.len())
            .map(|marked| summary.marked_row(marked).unwrap().1)
            .collect()
    }

    fn refused(ledger: &Ledger, prepared: &Prepared) -> LedgerError {
        model::commit(ledger, prepared).unwrap_err()
    }

    #[test]
    fn a_result_from_an_earlier_preparation_is_ignored() {
        let (ledger, target) = holding();
        let mut preview = Preview::default();
        let earlier = preview.prepare(Some(target)).unwrap();
        let latest = preview.prepare(Some(target)).unwrap();

        assert!(!preview.finish(earlier, Ok(read(&ledger, target, LATER))));
        assert!(preview.summary().is_none());
        assert!(!preview.finish(earlier, Err("late".to_owned())));
        assert!(preview.failure().is_none());

        finish(&mut preview, &ledger, latest);
        assert!(!preview.finish(earlier, Err("later still".to_owned())));
        assert!(preview.can_add());
    }

    #[test]
    fn preparing_again_for_the_same_account_keeps_the_rows_and_the_choices() {
        let (ledger, target) = holding();
        let mut preview = ready(&ledger, target);
        assert_eq!(marks(&preview), [Mark::Kept, Mark::Kept]);
        assert!(preview.toggle_left_out(1));
        preview.toggle_skipped();

        let preparation = preview.prepare(Some(target)).unwrap();
        assert_eq!(marks(&preview), [Mark::Kept, Mark::LeftOut]);
        assert!(!preview.can_add(), "the rows shown are out of date");

        finish(&mut preview, &ledger, preparation);
        assert_eq!(marks(&preview), [Mark::Kept, Mark::LeftOut]);
        assert_eq!(preview.marked_at(), 1);
        assert!(preview.shows_skipped());
        assert!(preview.can_add());
    }

    #[test]
    fn a_choice_made_while_preparing_again_is_kept() {
        let (ledger, target) = holding();
        let mut preview = ready(&ledger, target);
        let preparation = preview.prepare(Some(target)).unwrap();

        assert!(preview.set_all_left_out(true));
        finish(&mut preview, &ledger, preparation);

        assert_eq!(marks(&preview), [Mark::LeftOut, Mark::LeftOut]);
    }

    #[test]
    fn a_changed_account_drops_the_rows_and_the_choices() {
        let (ledger, target) = holding();
        let other = existing(ledger.create_account(&named("Joint")).unwrap());
        let mut preview = ready(&ledger, target);
        preview.toggle_left_out(1);
        preview.toggle_skipped();

        let preparation = preview.prepare(Some(other)).unwrap();
        assert!(preview.summary().is_none());
        finish(&mut preview, &ledger, preparation);

        assert_eq!(preview.target(), Some(other));
        assert_eq!(preview.marked_at(), 0);
        assert!(!preview.shows_skipped());
    }

    #[test]
    fn without_an_account_nothing_is_prepared_or_shown() {
        let (ledger, target) = holding();
        let mut preview = ready(&ledger, target);
        let preparation = preview.prepare(Some(target)).unwrap();

        assert_eq!(preview.prepare(None), None);

        assert!(preview.summary().is_none());
        assert!(!preview.can_add());
        assert!(!preview.finish(preparation, Ok(read(&ledger, target, REISSUED))));
    }

    #[test]
    fn a_failed_preparation_replaces_the_rows_until_the_next_one() {
        let (ledger, target) = holding();
        let mut preview = ready(&ledger, target);
        let preparation = preview.prepare(Some(target)).unwrap();

        assert!(preview.finish(preparation, Err("No.".to_owned())));
        assert_eq!(preview.failure().unwrap(), "No.");
        assert!(preview.summary().is_none());
        assert!(!preview.start_adding());

        let preparation = preview.prepare(Some(target)).unwrap();
        assert!(preview.failure().is_none());
        finish(&mut preview, &ledger, preparation);
        assert!(preview.can_add());
    }

    #[test]
    fn going_back_to_the_columns_forgets_the_preview() {
        let (ledger, target) = holding();
        let mut preview = adding(&ledger, target);
        let outdated = LedgerError::ImportPreviewOutdated;
        assert!(preview.add_failed(&outdated));
        let preparation = preview.prepare(Some(target)).unwrap();

        assert!(preview.reset());
        assert!(preview.summary().is_none());
        assert!(preview.add_failure().is_none());

        let next = preview.prepare(Some(target)).unwrap();
        assert!(!preview.finish(preparation, Ok(read(&ledger, target, LATER))));
        finish(&mut preview, &ledger, next);
    }

    #[test]
    fn a_failed_add_keeps_the_rows_and_says_why_until_they_change() {
        let ledger = Ledger::open_in_memory().unwrap();
        let mut preview = adding(&ledger, Target::New { currency: gbp() });
        let error = refused(&ledger, preview.prepared().unwrap());

        assert!(!preview.add_failed(&error));
        let failure = preview.add_failure().unwrap();
        assert!(failure.contains("nothing was added"), "{failure}");
        assert!(preview.can_add());

        assert!(preview.start_adding());
        assert!(preview.add_failure().is_none());
        preview.add_failed(&error);
        assert!(preview.set_all_left_out(false));
        assert!(preview.add_failure().is_none());
    }

    #[test]
    fn a_taken_name_is_left_to_the_name_field() {
        let (ledger, _) = holding();
        let mut preview = adding(&ledger, Target::New { currency: gbp() });
        let mut prepared = preview.prepared().unwrap().clone();
        prepared.preview.set_new_account(named("Everyday")).unwrap();
        let error = refused(&ledger, &prepared);
        assert!(form::duplicate_name_message(&error).is_some(), "{error}");

        assert!(!preview.add_failed(&error));

        assert!(preview.add_failure().is_none());
        assert!(preview.can_add());
    }

    #[test]
    fn an_outdated_preview_is_prepared_again_and_still_says_why() {
        let (ledger, target) = holding();
        let mut preview = adding(&ledger, target);
        model::commit(&ledger, &read(&ledger, target, LATER)).unwrap();
        let error = refused(&ledger, preview.prepared().unwrap());

        assert!(preview.add_failed(&error));
        let preparation = preview.prepare(Some(target)).unwrap();
        assert!(preview.add_failure().is_some());
        assert!(preview.summary().is_some());
        finish(&mut preview, &ledger, preparation);

        let failure = preview.add_failure().unwrap();
        assert!(failure.contains("Check the rows again"), "{failure}");
        assert!(preview.can_add());
    }

    #[test]
    fn a_ledger_change_while_adding_waits_for_the_add_to_fail() {
        let (ledger, target) = holding();
        let mut preview = adding(&ledger, target);

        assert_eq!(preview.prepare(Some(target)), None);
        assert_eq!(preview.prepare(None), None);
        assert!(preview.is_adding());
        assert!(preview.summary().is_some());

        let prepared = read(&ledger, Target::New { currency: gbp() }, HELD);
        let error = refused(&ledger, &prepared);
        assert!(preview.add_failed(&error), "the change was missed");
        assert!(preview.start_adding());
        assert!(!preview.add_failed(&error), "nothing changed this time");
    }

    #[test]
    fn nothing_is_left_out_or_forgotten_while_adding() {
        let (ledger, target) = holding();
        let mut preview = adding(&ledger, target);

        assert!(!preview.toggle_left_out(0));
        assert!(!preview.set_all_left_out(true));
        assert!(!preview.reset());
        assert!(!preview.start_adding());

        assert!(preview.is_adding());
        assert_eq!(marks(&preview), [Mark::Kept, Mark::Kept]);
    }

    #[test]
    fn arrows_move_one_marked_row_and_stop_at_the_ends() {
        assert_eq!(step(0, 3, true), 1);
        assert_eq!(step(2, 3, true), 2);
        assert_eq!(step(2, 3, false), 1);
        assert_eq!(step(0, 3, false), 0);
        assert_eq!(step(0, 0, true), 0);
    }
}
