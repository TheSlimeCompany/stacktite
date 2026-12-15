//! Statements: what one bank file says about one account, normalised so every
//! importer produces the same shape.
//!
//! `stacktite-import` builds a [`Statement`] from CSV, OFX or QFX bytes, and
//! `stacktite-ledger` previews and commits it. Each line arrives with the
//! dedupe [`Fingerprint`] the importer computed for it (ADR-0003), because
//! the ledger matches lines on it but must not depend on the importer. This
//! module only holds and checks the data: it parses nothing and computes no
//! fingerprints.

use std::collections::HashMap;
use std::fmt;

use crate::{Currency, Date, Money};

/// What a file says about the account its lines belong to. Each field is
/// `None` when the file doesn't say.
///
/// These are the bank's own details, as written in the file. They can help
/// match the statement to a Stacktite account, but they are not that
/// account.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StatementAccount {
    /// The account's currency, when the file states one (OFX `CURDEF`).
    pub currency: Option<Currency>,
    /// The bank's account number (OFX `ACCTID`).
    pub account_number: Option<String>,
    /// The sort code, or the bank's equivalent branch code outside the UK
    /// (OFX `BANKID`).
    pub sort_code: Option<String>,
}

/// One transaction as a statement gives it.
///
/// A line holds what the file says, after the importer has read the bank's
/// own date and amount formats: nothing here is matched, categorised or
/// tidied for display.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatementLine {
    /// The day the transaction posted to the account.
    pub posted: Date,
    /// Signed from the account's point of view: money out is negative.
    pub amount: Money,
    /// Who was paid or who paid, as the bank wrote it. May be empty.
    pub payee: String,
    /// Any further description the bank gives, such as a reference.
    pub memo: Option<String>,
    /// The bank's own id for the transaction, when the file has one (OFX
    /// `FITID`, or a CSV file's transaction id column). Not part of the fingerprint, but the ledger matches on it
    /// before the fingerprint when importing (ADR-0003), so it is kept as
    /// the file wrote it.
    pub bank_transaction_id: Option<String>,
}

/// The dedupe fingerprint of a statement line: readable canonical text such
/// as `2026-12-12|-4.50|costa coffee|0`.
///
/// A line whose fingerprint its account already holds is already imported,
/// unless the line and the stored transaction both have a bank transaction
/// id and the ids differ: then the ledger imports it as a possible
/// duplicate. A matching bank transaction id settles it first, whatever the
/// fingerprint says. `stacktite-import` computes
/// fingerprints; the format and its guarantees are in ADR-0003. This type
/// only carries the text, so the ledger can store it and compare it.
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Fingerprint(String);

impl Fingerprint {
    /// Wraps fingerprint text, such as text the ledger read back from
    /// storage. It is not checked: only `stacktite-import` should build new
    /// fingerprints.
    pub fn from_text(text: String) -> Self {
        Self(text)
    }

    /// The fingerprint's canonical text, exactly as it was built or stored,
    /// for the ledger to store and compare.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for Fingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl fmt::Debug for Fingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Fingerprint({:?})", self.0)
    }
}

/// The lines of one file for one account, each with its fingerprint.
///
/// Construction guarantees that:
///
/// - every line is in one currency, which is the account's stated currency
///   when the file gives one;
/// - every line has exactly one fingerprint;
/// - no two lines share a fingerprint, so the ledger can commit the lines
///   without tripping over its own unique index.
///
/// A file that holds several accounts becomes several statements.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Statement {
    account: StatementAccount,
    lines: Vec<StatementLine>,
    fingerprints: Vec<Fingerprint>,
}

/// Why a [`Statement`] could not be built.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum StatementError {
    /// The lines and fingerprints were not one to one.
    #[error("{lines} lines were given {fingerprints} fingerprints")]
    FingerprintCount {
        /// How many lines were given.
        lines: usize,
        /// How many fingerprints were given.
        fingerprints: usize,
    },
    /// A line is not in the statement's currency.
    #[error("line {line} is in {found}, but the statement is in {expected}")]
    MixedCurrencies {
        /// The index of the first line in the wrong currency.
        line: usize,
        /// The account's stated currency, or the first line's when none is
        /// stated.
        expected: Currency,
        /// The currency of the line at `line`.
        found: Currency,
    },
    /// Two lines were given the same fingerprint, so the ledger could not
    /// tell them apart. Fingerprints built by `stacktite-import` never do
    /// this, because identical lines get different occurrence indices.
    #[error("lines {first} and {repeat} have the same fingerprint")]
    RepeatedFingerprint {
        /// The index of the first line with the fingerprint.
        first: usize,
        /// The index of the first later line that repeats it.
        repeat: usize,
    },
}

impl Statement {
    /// Builds a statement from its lines, in file order, and the fingerprint
    /// of each line, in the same order.
    ///
    /// Fails if the counts differ, if any line's currency differs from the
    /// account's stated currency or, when none is stated, from the first
    /// line's, or if two lines have the same fingerprint. A statement with no
    /// lines is allowed: a file may cover a period with no transactions.
    pub fn new(
        account: StatementAccount,
        lines: Vec<StatementLine>,
        fingerprints: Vec<Fingerprint>,
    ) -> Result<Self, StatementError> {
        if lines.len() != fingerprints.len() {
            return Err(StatementError::FingerprintCount {
                lines: lines.len(),
                fingerprints: fingerprints.len(),
            });
        }
        let expected = account
            .currency
            .or_else(|| lines.first().map(|l| l.amount.currency()));
        if let Some(expected) = expected
            && let Some((line, found)) = lines
                .iter()
                .map(|l| l.amount.currency())
                .enumerate()
                .find(|(_, c)| *c != expected)
        {
            return Err(StatementError::MixedCurrencies {
                line,
                expected,
                found,
            });
        }
        let mut seen = HashMap::with_capacity(fingerprints.len());
        for (repeat, print) in fingerprints.iter().enumerate() {
            if let Some(&first) = seen.get(print) {
                return Err(StatementError::RepeatedFingerprint { first, repeat });
            }
            seen.insert(print, repeat);
        }
        Ok(Self {
            account,
            lines,
            fingerprints,
        })
    }

    /// What the file says about the account, as the importer read it.
    pub fn account(&self) -> &StatementAccount {
        &self.account
    }

    /// The lines in file order.
    pub fn lines(&self) -> &[StatementLine] {
        &self.lines
    }

    /// The fingerprints, one per line, in the same order as [`Statement::lines`].
    pub fn fingerprints(&self) -> &[Fingerprint] {
        &self.fingerprints
    }

    /// Each line with its fingerprint, in file order.
    pub fn entries(&self) -> impl ExactSizeIterator<Item = (&StatementLine, &Fingerprint)> {
        self.lines.iter().zip(&self.fingerprints)
    }

    /// Each line with its fingerprint, oldest first, whichever direction the
    /// file was written in.
    ///
    /// The direction is read from the dates: if the first line's posted date
    /// is later than the last line's, the file is newest first and this
    /// reverses it; if the first is earlier, the file is oldest first and
    /// this keeps file order. When the first and last lines are on the same
    /// day the dates cannot tell, so the file is taken to be newest first, as
    /// bank exports more often are, and is reversed. This is an assumption to
    /// revisit if a real bank's file disproves it.
    ///
    /// The ledger lists a day's transactions by id, highest first, so it
    /// inserts a statement's lines in this order for each day to list newest
    /// first. Each line stays paired with the fingerprint it was given:
    /// fingerprints are counted in file order (ADR-0003) and are never
    /// recomputed or reassigned here. An empty statement yields nothing.
    pub fn entries_oldest_first(
        &self,
    ) -> impl DoubleEndedIterator<Item = (&StatementLine, &Fingerprint)> + ExactSizeIterator {
        self.indices_oldest_first()
            .map(|index| (&self.lines[index], &self.fingerprints[index]))
    }

    /// The file-order index of each line, oldest first: the order
    /// [`Statement::entries_oldest_first`] yields the lines in, for a caller
    /// that also needs to know where each line sits in the file.
    pub fn indices_oldest_first(
        &self,
    ) -> impl DoubleEndedIterator<Item = usize> + ExactSizeIterator + use<> {
        let count = self.lines.len();
        let newest_first = match (self.lines.first(), self.lines.last()) {
            (Some(first), Some(last)) => first.posted >= last.posted,
            _ => false,
        };
        (0..count).map(move |position| {
            if newest_first {
                count - 1 - position
            } else {
                position
            }
        })
    }

    /// The currency every line is in, or the stated currency of a statement
    /// with no lines. `None` only for an empty statement from a file that
    /// states no currency.
    pub fn currency(&self) -> Option<Currency> {
        self.account
            .currency
            .or_else(|| self.lines.first().map(|l| l.amount.currency()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cur(code: &str) -> Currency {
        Currency::new(code).unwrap()
    }

    fn line(amount_minor: i64, code: &str) -> StatementLine {
        StatementLine {
            posted: Date::new(2026, 12, 12).unwrap(),
            amount: Money::from_minor(amount_minor, cur(code)),
            payee: "Costa Coffee".to_owned(),
            memo: None,
            bank_transaction_id: None,
        }
    }

    fn line_on(day: u8, amount_minor: i64) -> StatementLine {
        StatementLine {
            posted: Date::new(2026, 12, day).unwrap(),
            ..line(amount_minor, "GBP")
        }
    }

    fn statement_of(lines: Vec<StatementLine>) -> Statement {
        let count = lines.len();
        Statement::new(StatementAccount::default(), lines, prints(count)).unwrap()
    }

    fn amounts_oldest_first(statement: &Statement) -> Vec<(i64, String)> {
        statement
            .entries_oldest_first()
            .map(|(line, print)| (line.amount.minor(), print.to_string()))
            .collect()
    }

    fn prints(n: usize) -> Vec<Fingerprint> {
        (0..n)
            .map(|i| Fingerprint::from_text(format!("print {i}")))
            .collect()
    }

    #[test]
    fn pairs_each_line_with_its_fingerprint_in_file_order() {
        let lines = vec![line(-450, "GBP"), line(-300, "GBP")];
        let statement =
            Statement::new(StatementAccount::default(), lines.clone(), prints(2)).unwrap();
        let entries: Vec<_> = statement.entries().collect();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0], (&lines[0], &prints(2)[0]));
        assert_eq!(entries[1], (&lines[1], &prints(2)[1]));
        assert_eq!(statement.lines(), lines.as_slice());
        assert_eq!(statement.fingerprints(), prints(2).as_slice());
    }

    #[test]
    fn refuses_a_fingerprint_count_that_does_not_match_the_lines() {
        let lines = vec![line(-450, "GBP"), line(-300, "GBP")];
        assert_eq!(
            Statement::new(StatementAccount::default(), lines, prints(1)),
            Err(StatementError::FingerprintCount {
                lines: 2,
                fingerprints: 1
            })
        );
    }

    #[test]
    fn refuses_lines_in_different_currencies() {
        let lines = vec![line(-450, "GBP"), line(-300, "GBP"), line(-500, "EUR")];
        assert_eq!(
            Statement::new(StatementAccount::default(), lines, prints(3)),
            Err(StatementError::MixedCurrencies {
                line: 2,
                expected: cur("GBP"),
                found: cur("EUR"),
            })
        );
    }

    #[test]
    fn refuses_lines_in_a_currency_other_than_the_stated_one() {
        let account = StatementAccount {
            currency: Some(cur("EUR")),
            ..StatementAccount::default()
        };
        assert_eq!(
            Statement::new(account, vec![line(-450, "GBP")], prints(1)),
            Err(StatementError::MixedCurrencies {
                line: 0,
                expected: cur("EUR"),
                found: cur("GBP"),
            })
        );
    }

    #[test]
    fn refuses_two_lines_with_the_same_fingerprint() {
        let lines = vec![
            line(-450, "GBP"),
            line(-300, "GBP"),
            line(-200, "GBP"),
            line(-450, "GBP"),
        ];
        let mut fingerprints = prints(4);
        fingerprints[3] = fingerprints[1].clone();
        assert_eq!(
            Statement::new(StatementAccount::default(), lines, fingerprints),
            Err(StatementError::RepeatedFingerprint {
                first: 1,
                repeat: 3,
            })
        );
    }

    #[test]
    fn knows_its_currency_from_its_lines_or_the_file() {
        let from_lines =
            Statement::new(StatementAccount::default(), vec![line(1, "JPY")], prints(1)).unwrap();
        assert_eq!(from_lines.currency(), Some(cur("JPY")));

        let stated = StatementAccount {
            currency: Some(cur("GBP")),
            ..StatementAccount::default()
        };
        let empty = Statement::new(stated.clone(), Vec::new(), Vec::new()).unwrap();
        assert_eq!(empty.currency(), Some(cur("GBP")));
        assert_eq!(empty.account(), &stated);
    }

    #[test]
    fn allows_an_empty_statement_that_states_no_currency() {
        let empty = Statement::new(StatementAccount::default(), Vec::new(), Vec::new()).unwrap();
        assert_eq!(empty.currency(), None);
        assert_eq!(empty.entries().len(), 0);
    }

    #[test]
    fn reverses_a_newest_first_file_to_oldest_first() {
        let statement = statement_of(vec![line_on(12, -3), line_on(11, -2), line_on(10, -1)]);
        assert_eq!(
            amounts_oldest_first(&statement),
            [
                (-1, "print 2".to_owned()),
                (-2, "print 1".to_owned()),
                (-3, "print 0".to_owned())
            ]
        );
    }

    #[test]
    fn keeps_an_oldest_first_file_as_it_is() {
        let statement = statement_of(vec![line_on(10, -1), line_on(11, -2), line_on(12, -3)]);
        assert_eq!(
            amounts_oldest_first(&statement),
            [
                (-1, "print 0".to_owned()),
                (-2, "print 1".to_owned()),
                (-3, "print 2".to_owned())
            ]
        );
    }

    #[test]
    fn yields_the_same_lines_whichever_direction_the_file_was_written_in() {
        let newest_first = statement_of(vec![line_on(12, -3), line_on(11, -2), line_on(10, -1)]);
        let oldest_first = statement_of(vec![line_on(10, -1), line_on(11, -2), line_on(12, -3)]);
        let lines = |statement: &Statement| -> Vec<StatementLine> {
            statement
                .entries_oldest_first()
                .map(|(line, _)| line.clone())
                .collect()
        };
        assert_eq!(lines(&newest_first), lines(&oldest_first));
    }

    #[test]
    fn takes_a_one_day_file_to_be_newest_first() {
        let statement = statement_of(vec![line_on(12, -1), line_on(12, -2), line_on(12, -3)]);
        assert_eq!(
            amounts_oldest_first(&statement),
            [
                (-3, "print 2".to_owned()),
                (-2, "print 1".to_owned()),
                (-1, "print 0".to_owned())
            ]
        );
    }

    #[test]
    fn reads_direction_from_the_first_and_last_lines_only() {
        let statement = statement_of(vec![line_on(10, -1), line_on(12, -2), line_on(11, -3)]);
        let order: Vec<i64> = statement
            .entries_oldest_first()
            .map(|(line, _)| line.amount.minor())
            .collect();
        assert_eq!(order, [-1, -2, -3]);
    }

    #[test]
    fn gives_the_file_index_of_each_line_oldest_first() {
        let newest_first = statement_of(vec![line_on(12, -3), line_on(11, -2), line_on(10, -1)]);
        let oldest_first = statement_of(vec![line_on(10, -1), line_on(11, -2), line_on(12, -3)]);
        assert_eq!(
            newest_first.indices_oldest_first().collect::<Vec<_>>(),
            [2, 1, 0]
        );
        assert_eq!(
            oldest_first.indices_oldest_first().collect::<Vec<_>>(),
            [0, 1, 2]
        );
        assert_eq!(statement_of(Vec::new()).indices_oldest_first().len(), 0);
    }

    #[test]
    fn orders_empty_and_single_line_statements() {
        let empty = statement_of(Vec::new());
        assert_eq!(empty.entries_oldest_first().len(), 0);

        let single = statement_of(vec![line_on(12, -1)]);
        assert_eq!(amounts_oldest_first(&single), [(-1, "print 0".to_owned())]);
    }

    #[test]
    fn leaves_the_file_order_accessors_unchanged_when_ordering_oldest_first() {
        let lines = vec![line_on(12, -2), line_on(11, -1)];
        let statement = statement_of(lines.clone());
        let _ = statement.entries_oldest_first().count();
        assert_eq!(statement.lines(), lines.as_slice());
        assert_eq!(statement.fingerprints(), prints(2).as_slice());
    }

    #[test]
    fn fingerprint_shows_its_text() {
        let print = Fingerprint::from_text("2026-12-12|-4.50|costa coffee|0".to_owned());
        assert_eq!(print.as_str(), "2026-12-12|-4.50|costa coffee|0");
        assert_eq!(print.to_string(), "2026-12-12|-4.50|costa coffee|0");
        assert_eq!(
            format!("{print:?}"),
            r#"Fingerprint("2026-12-12|-4.50|costa coffee|0")"#
        );
    }
}
