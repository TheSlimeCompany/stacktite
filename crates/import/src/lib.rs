pub mod csv;
mod fingerprint;
mod text;

pub use fingerprint::fingerprints;
pub use text::{DecodeError, TextEncoding};

use stacktite_core::{Statement, StatementAccount, StatementError, StatementLine};

pub fn build_statement(
    account: StatementAccount,
    lines: Vec<StatementLine>,
) -> Result<Statement, StatementError> {
    let fingerprints = fingerprints(&lines);
    Statement::new(account, lines, fingerprints)
}

#[cfg(test)]
mod tests {
    use stacktite_core::{Currency, Date, Money};

    use super::*;

    fn coffee(code: &str) -> StatementLine {
        StatementLine {
            posted: Date::new(2026, 12, 12).unwrap(),
            amount: Money::from_minor(-450, Currency::new(code).unwrap()),
            payee: "Costa Coffee".to_owned(),
            memo: None,
            bank_transaction_id: None,
        }
    }

    #[test]
    fn builds_a_statement_from_identical_lines_with_a_fingerprint_for_each() {
        let statement = build_statement(
            StatementAccount::default(),
            vec![coffee("GBP"), coffee("GBP")],
        )
        .unwrap();
        let prints: Vec<_> = statement.entries().map(|(_, f)| f.as_str()).collect();
        assert_eq!(
            prints,
            [
                "2026-12-12|-4.50|costa coffee|0",
                "2026-12-12|-4.50|costa coffee|1"
            ]
        );
    }

    #[test]
    fn refuses_lines_in_mixed_currencies() {
        assert!(matches!(
            build_statement(
                StatementAccount::default(),
                vec![coffee("GBP"), coffee("EUR")]
            ),
            Err(StatementError::MixedCurrencies { line: 1, .. })
        ));
    }
}
