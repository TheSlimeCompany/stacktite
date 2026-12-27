use rusqlite::{Connection, OptionalExtension};
use stacktite_core::{Date, Month, MonthRange};

use crate::{Ledger, Result, Revision};

const PERIOD: &str = "period";

const ALL_TIME: &str = "all";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChosenPeriod {
    Months(MonthRange),
    AllTime,
}

impl ChosenPeriod {
    fn to_text(self) -> String {
        match self {
            ChosenPeriod::Months(months) => format!("{}_{}", months.first(), months.last()),
            ChosenPeriod::AllTime => ALL_TIME.to_owned(),
        }
    }

    fn from_text(text: &str) -> Option<Self> {
        if text == ALL_TIME {
            return Some(ChosenPeriod::AllTime);
        }
        let (first, last) = text.split_once('_')?;
        let (first, last) = (Month::from_iso(first).ok()?, Month::from_iso(last).ok()?);
        (first <= last).then(|| ChosenPeriod::Months(MonthRange::between(first, last)))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LedgerPeriod {
    pub covered: Option<MonthRange>,
    pub chosen: Option<ChosenPeriod>,
}

impl Ledger {
    pub fn period(&self) -> Result<(Revision, LedgerPeriod)> {
        self.read_with_revision(|conn| {
            Ok(LedgerPeriod {
                covered: covered(conn)?,
                chosen: setting(conn, PERIOD)?
                    .as_deref()
                    .and_then(ChosenPeriod::from_text),
            })
        })
    }

    pub fn choose_period(&self, chosen: ChosenPeriod) -> Result<()> {
        self.write(|tx| {
            tx.execute(
                "INSERT INTO app_settings (name, value) VALUES (?1, ?2)
                 ON CONFLICT (name) DO UPDATE SET value = excluded.value",
                [PERIOD, &chosen.to_text()],
            )?;
            Ok(())
        })
    }

    pub fn forget_period(&self) -> Result<()> {
        self.write(|tx| {
            tx.execute("DELETE FROM app_settings WHERE name = ?1", [PERIOD])?;
            Ok(())
        })
    }
}

fn covered(conn: &Connection) -> Result<Option<MonthRange>> {
    let month = |row: &rusqlite::Row<'_>, column: usize| {
        let posted: Option<String> = row.get(column)?;
        posted
            .map(|posted| Date::from_iso(&posted).map(Month::from))
            .transpose()
            .map_err(|e| {
                rusqlite::Error::FromSqlConversionFailure(
                    column,
                    rusqlite::types::Type::Text,
                    e.into(),
                )
            })
    };
    let ends = conn.query_row(
        "SELECT (SELECT min(posted) FROM transactions), (SELECT max(posted) FROM transactions)",
        [],
        |row| Ok((month(row, 0)?, month(row, 1)?)),
    )?;
    Ok(match ends {
        (Some(oldest), Some(newest)) => Some(MonthRange::between(oldest, newest)),
        _ => None,
    })
}

fn setting(conn: &Connection, name: &str) -> Result<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT value FROM app_settings WHERE name = ?1",
            [name],
            |row| row.get(0),
        )
        .optional()?)
}

#[cfg(test)]
mod tests {
    use stacktite_core::{Account, AccountKind, Currency, Fingerprint, Money, Transaction};

    use super::*;
    use crate::TempLedger;
    use crate::transactions::insert_transactions;

    fn months(first: &str, last: &str) -> MonthRange {
        MonthRange::between(
            Month::from_iso(first).unwrap(),
            Month::from_iso(last).unwrap(),
        )
    }

    fn store(ledger: &Ledger, name: &str, posted: &[&str]) {
        let gbp = Currency::new("GBP").unwrap();
        let account = Account::new(name, AccountKind::Current, gbp, None).unwrap();
        let account = ledger.create_account(&account).unwrap();
        let rows: Vec<_> = posted
            .iter()
            .enumerate()
            .map(|(index, posted)| Transaction {
                posted: Date::from_iso(posted).unwrap(),
                amount: Money::from_minor(-100, gbp),
                payee: "Corner Shop".to_owned(),
                memo: None,
                fingerprint: Fingerprint::from_text(format!("synthetic {index}|0")),
                bank_transaction_id: None,
            })
            .collect();
        ledger
            .write(|tx| insert_transactions(tx, account, None, &rows))
            .unwrap();
    }

    fn period(ledger: &Ledger) -> LedgerPeriod {
        ledger.period().unwrap().1
    }

    #[test]
    fn a_new_ledger_covers_no_months_and_has_no_period_chosen() {
        let ledger = Ledger::open_in_memory().unwrap();
        assert_eq!(
            period(&ledger),
            LedgerPeriod {
                covered: None,
                chosen: None
            }
        );
    }

    #[test]
    fn the_months_covered_run_from_the_oldest_transaction_to_the_newest_in_any_account() {
        let ledger = Ledger::open_in_memory().unwrap();
        store(&ledger, "Everyday", &["2026-02-28", "2025-11-30"]);
        assert_eq!(period(&ledger).covered, Some(months("2025-11", "2026-02")));

        store(&ledger, "Savings", &["2024-03-01", "2026-12-31"]);
        assert_eq!(period(&ledger).covered, Some(months("2024-03", "2026-12")));
    }

    #[test]
    fn the_last_period_chosen_is_there_after_reopening() {
        let file = TempLedger::new();
        for chosen in [
            ChosenPeriod::Months(months("2026-11", "2026-11")),
            ChosenPeriod::AllTime,
            ChosenPeriod::Months(months("2025-11", "2026-01")),
        ] {
            file.ledger.choose_period(chosen).unwrap();
            assert_eq!(period(&file.ledger).chosen, Some(chosen));
            let reopened = Ledger::open(&file.path).unwrap();
            assert_eq!(period(&reopened).chosen, Some(chosen));
        }
    }

    #[test]
    fn a_forgotten_period_is_none_chosen() {
        let ledger = Ledger::open_in_memory().unwrap();
        ledger.choose_period(ChosenPeriod::AllTime).unwrap();
        for _ in 0..2 {
            ledger.forget_period().unwrap();
            assert_eq!(period(&ledger).chosen, None);
        }
    }

    #[test]
    fn a_stored_period_this_build_cannot_read_counts_as_none_chosen() {
        let ledger = Ledger::open_in_memory().unwrap();
        for text in [
            "",
            "2026-11",
            "2026-12_2026-11",
            "2026-13_2026-13",
            "payday",
        ] {
            ledger
                .write(|tx| {
                    Ok(tx.execute(
                        "INSERT OR REPLACE INTO app_settings (name, value) VALUES ('period', ?1)",
                        [text],
                    )?)
                })
                .unwrap();
            assert_eq!(period(&ledger).chosen, None, "{text:?}");
        }
    }
}
