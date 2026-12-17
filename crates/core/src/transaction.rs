use crate::{Date, Fingerprint, Money, StatementLine};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Transaction {
    pub posted: Date,
    pub amount: Money,
    pub payee: String,
    pub memo: Option<String>,
    pub fingerprint: Fingerprint,
    pub bank_transaction_id: Option<String>,
}

impl Transaction {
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
