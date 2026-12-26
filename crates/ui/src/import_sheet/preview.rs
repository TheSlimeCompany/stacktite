use gpui::SharedString;
use stacktite_ledger::Error as LedgerError;

use super::model::{Prepared, Summary, Target};
use crate::places::accounts::form;

#[derive(Default)]
pub struct Preview {
    prepared: Option<Box<Prepared>>,
    preparing: bool,
    failure: Option<SharedString>,
    preparations: u64,
    show_skipped: bool,
    marked_at: usize,
    adding: bool,
    add_failure: Option<SharedString>,
}

impl Preview {
    pub fn prepare(&mut self, target: Option<Target>, fresh: bool) -> Option<u64> {
        if fresh || self.target() != target {
            self.prepared = None;
            self.show_skipped = false;
            self.marked_at = 0;
        }
        self.failure = None;
        self.preparations += 1;
        self.preparing = target.is_some();
        self.preparing.then_some(self.preparations)
    }

    pub fn finish(&mut self, preparation: u64, result: Result<Prepared, String>) -> bool {
        if preparation != self.preparations {
            return false;
        }
        self.preparing = false;
        match result {
            Ok(prepared) => self.show(prepared),
            Err(message) => {
                self.prepared = None;
                self.failure = Some(message.into());
            }
        }
        true
    }

    fn show(&mut self, mut prepared: Prepared) {
        if let Some(earlier) = &self.prepared {
            prepared.keep_choices_from(earlier);
            self.marked_at = earlier
                .summary
                .marked_row(self.marked_at)
                .and_then(|(line, _)| prepared.summary.marked_at_line(line))
                .unwrap_or(0);
        }
        self.prepared = Some(Box::new(prepared));
    }

    pub fn reset(&mut self) {
        self.preparations += 1;
        self.preparing = false;
        self.prepared = None;
        self.failure = None;
        self.show_skipped = false;
        self.add_failure = None;
    }

    pub fn start_adding(&mut self) {
        self.adding = true;
        self.add_failure = None;
    }

    pub fn added(&mut self) {
        self.adding = false;
    }

    pub fn add_failed(&mut self, error: &LedgerError) -> bool {
        self.adding = false;
        if form::duplicate_name_message(error).is_some() {
            return false;
        }
        self.add_failure = Some(add_failure_message(error));
        matches!(error, LedgerError::ImportPreviewOutdated)
    }

    pub fn clear_add_failure(&mut self) {
        self.add_failure = None;
    }

    fn change_left_out(&mut self, change: impl FnOnce(&mut Prepared)) -> bool {
        if self.adding {
            return false;
        }
        let Some(prepared) = &mut self.prepared else {
            return false;
        };
        change(prepared);
        self.add_failure = None;
        true
    }

    pub fn toggle_left_out(&mut self, marked: usize) -> bool {
        self.marked_at = marked;
        self.change_left_out(|prepared| prepared.toggle_left_out(marked))
    }

    pub fn set_all_left_out(&mut self, left_out: bool) -> bool {
        self.change_left_out(|prepared| prepared.set_all_left_out(left_out))
    }

    pub fn move_marked(&mut self, forward: bool) {
        let count = self.summary().map_or(0, |summary| summary.marked.len());
        self.marked_at = step(self.marked_at, count, forward);
    }

    pub fn toggle_skipped(&mut self) {
        self.show_skipped = !self.show_skipped;
    }

    pub fn prepared(&self) -> Option<&Prepared> {
        self.prepared.as_deref()
    }

    pub fn summary(&self) -> Option<&Summary> {
        self.prepared().map(|prepared| &prepared.summary)
    }

    pub fn target(&self) -> Option<Target> {
        self.prepared().map(|prepared| prepared.target)
    }

    pub fn marked_at(&self) -> usize {
        self.marked_at
    }

    pub fn marked_row(&self) -> Option<usize> {
        self.summary()?.marked.get(self.marked_at).copied()
    }

    pub fn shows_skipped(&self) -> bool {
        self.show_skipped
    }

    pub fn is_adding(&self) -> bool {
        self.adding
    }

    pub fn can_add(&self) -> bool {
        !self.adding && !self.preparing && self.summary().is_some_and(|summary| summary.to_add > 0)
    }

    pub fn nothing_new(&self) -> bool {
        self.summary().is_some_and(Summary::nothing_new)
    }

    pub fn failure(&self) -> Option<&SharedString> {
        self.failure.as_ref()
    }

    pub fn add_failure(&self) -> Option<&SharedString> {
        self.add_failure.as_ref()
    }
}

fn add_failure_message(error: &LedgerError) -> SharedString {
    if matches!(error, LedgerError::ImportPreviewOutdated) {
        "The account changed while the sheet was open, so nothing was added. Check the rows again."
            .into()
    } else {
        format!("Stacktite couldn\u{2019}t import the file, so nothing was added: {error}.").into()
    }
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
    use super::*;

    #[test]
    fn arrows_move_one_marked_row_and_stop_at_the_ends() {
        assert_eq!(step(0, 3, true), 1);
        assert_eq!(step(2, 3, true), 2);
        assert_eq!(step(2, 3, false), 1);
        assert_eq!(step(0, 3, false), 0);
        assert_eq!(step(0, 0, true), 0);
    }
}
