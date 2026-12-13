//! Transactions: money moving in or out of one account on one day.
//!
//! A [`Transaction`] holds what the ledger keeps about one posted
//! transaction. The account it belongs to is named by the ledger's own id,
//! which this crate doesn't know, so the ledger pairs the two when it stores
//! or reads a transaction. This module only holds the data: it stores
//! nothing and checks nothing against an account.

use crate::{Date, Fingerprint, Money, StatementLine};

/// One posted transaction.
///
/// Only posted transactions exist in Stacktite: importers skip lines a file
/// marks as pending. The amount is signed from the account's point of view,
/// so money out of the account is negative and money in is positive.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Transaction {
    /// The day the transaction posted to the account.
    pub posted: Date,
    /// Signed from the account's point of view: money out is negative. Always
    /// in the account's own currency; the ledger refuses any other.
    pub amount: Money,
    /// Who was paid or who paid, as the bank wrote it. May be empty.
    pub payee: String,
    /// Any further description the bank gave, such as a reference.
    pub memo: Option<String>,
    /// The dedupe fingerprint (ADR-0003). Unique within an account. Usually
    /// the one the importer computed for the line; for a possible duplicate
    /// the ledger raises the occurrence index to the next free one.
    pub fingerprint: Fingerprint,
    /// The bank's own id for the transaction, when the file had one (OFX
    /// `FITID`, or a CSV file's transaction id column). An import matches lines on it before the fingerprint
    /// (ADR-0003).
    pub bank_transaction_id: Option<String>,
}

impl Transaction {
    /// The transaction a statement line becomes when it is imported, with the
    /// fingerprint the importer computed for it.
    pub fn from_statement_line(line: &StatementLine, fingerprint: &Fingerprint) -> Self {
        Self {
            posted: line.posted,
            amount: line.amount,
            payee: line.payee.clone(),
            memo: line.memo.clone(),
            fingerprint: fingerprint.clone(),
            bank_transaction_id: line.bank_transaction_id.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Currency;

    #[test]
    fn a_statement_line_becomes_a_transaction_with_every_detail_kept() {
        let line = StatementLine {
            posted: Date::new(2026, 12, 12).unwrap(),
            amount: Money::from_minor(-450, Currency::new("GBP").unwrap()),
            payee: "Costa Coffee".to_owned(),
            memo: Some("Card 1234".to_owned()),
            bank_transaction_id: Some("FIT-1".to_owned()),
        };
        let print = Fingerprint::from_text("2026-12-12|-4.50|costa coffee|0".to_owned());

        let transaction = Transaction::from_statement_line(&line, &print);

        assert_eq!(
            transaction,
            Transaction {
                posted: line.posted,
                amount: line.amount,
                payee: line.payee.clone(),
                memo: line.memo.clone(),
                fingerprint: print,
                bank_transaction_id: line.bank_transaction_id.clone(),
            }
        );
    }
}
