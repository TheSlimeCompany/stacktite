//! Each account's CSV mapping: how the last CSV file imported into it was
//! read, so the next import starts from it.
//!
//! The `csv_mappings` table belongs to this module. A mapping is only saved
//! by a committed import that carries one ([`crate::ImportSource::csv`]), in
//! the same write, so cancelling an import never saves one. The ledger
//! stores a mapping and hands it back; it never reads a file with it.

use std::collections::HashMap;

use rusqlite::{Connection, Row, params};
use stacktite_core::{
    AmountColumns, CsvDelimiter, CsvMapping, DateOrder, DecimalSeparator, MoneyOut, PendingMarker,
};

use crate::{AccountId, Ledger, Result};

impl Ledger {
    /// Every account's saved CSV mapping, by account. An account no CSV
    /// file has been imported into has none.
    pub fn csv_mappings(&self) -> Result<HashMap<AccountId, CsvMapping>> {
        self.read(|conn| {
            let mut statement = conn.prepare(
                "SELECT account_id, delimiter, header_rows, date_column, date_order,
                        amount_column, money_in_column, money_out_column, money_out,
                        decimal_separator, payee_column, memo_column, pending_column,
                        pending_value, transaction_id_column
                 FROM csv_mappings",
            )?;
            let rows =
                statement.query_map([], |row| Ok((AccountId(row.get(0)?), mapping(row)?)))?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }
}

/// Saves `mapping` as `account`'s, replacing any it had. Called inside the
/// write that commits a CSV import.
pub(crate) fn save(conn: &Connection, account: AccountId, mapping: &CsvMapping) -> Result<()> {
    let (amount, money_in, money_out) = match mapping.amount {
        AmountColumns::Signed(column) => (Some(column), None, None),
        AmountColumns::Split {
            money_in,
            money_out,
        } => (None, Some(money_in), Some(money_out)),
    };
    conn.execute(
        "INSERT INTO csv_mappings (
             account_id, delimiter, header_rows, date_column, date_order,
             amount_column, money_in_column, money_out_column, money_out,
             decimal_separator, payee_column, memo_column, pending_column,
             pending_value, transaction_id_column
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)
         ON CONFLICT (account_id) DO UPDATE SET
             delimiter = excluded.delimiter,
             header_rows = excluded.header_rows,
             date_column = excluded.date_column,
             date_order = excluded.date_order,
             amount_column = excluded.amount_column,
             money_in_column = excluded.money_in_column,
             money_out_column = excluded.money_out_column,
             money_out = excluded.money_out,
             decimal_separator = excluded.decimal_separator,
             payee_column = excluded.payee_column,
             memo_column = excluded.memo_column,
             pending_column = excluded.pending_column,
             pending_value = excluded.pending_value,
             transaction_id_column = excluded.transaction_id_column",
        params![
            account.0,
            delimiter_code(mapping.delimiter),
            stored(mapping.header_rows),
            stored(mapping.date_column),
            date_order_code(mapping.date_order),
            amount.map(stored),
            money_in.map(stored),
            money_out.map(stored),
            money_out_code(mapping.money_out),
            decimal_code(mapping.decimal_separator),
            stored(mapping.payee_column),
            mapping.memo_column.map(stored),
            mapping
                .pending
                .as_ref()
                .map(|pending| stored(pending.column)),
            mapping
                .pending
                .as_ref()
                .map(|pending| pending.value.as_str()),
            mapping.transaction_id_column.map(stored),
        ],
    )?;
    Ok(())
}

/// A column number or row count as SQLite stores it. No file has more
/// than `i64::MAX` columns or rows, so a larger number, such as a row count
/// typed into the import sheet, is stored as `i64::MAX`: it still skips
/// every row.
fn stored(number: usize) -> i64 {
    i64::try_from(number).unwrap_or(i64::MAX)
}

/// Reads the mapping from a row of the query in [`Ledger::csv_mappings`],
/// whose first column is the account. The table's checks keep every row
/// readable; a row that somehow isn't fails the read rather than being
/// guessed at.
fn mapping(row: &Row<'_>) -> rusqlite::Result<CsvMapping> {
    let column = |index: usize| -> rusqlite::Result<usize> {
        let number: i64 = row.get(index)?;
        usize::try_from(number).map_err(|_| invalid(index, "a column below 0"))
    };
    let optional = |index: usize| -> rusqlite::Result<Option<usize>> {
        match row.get::<_, Option<i64>>(index)? {
            Some(_) => column(index).map(Some),
            None => Ok(None),
        }
    };
    let code = |index: usize| -> rusqlite::Result<String> { row.get(index) };

    let delimiter = code(1)?;
    let date_order = code(4)?;
    let money_out = code(8)?;
    let decimal = code(9)?;
    let amount = match (optional(5)?, optional(6)?, optional(7)?) {
        (Some(column), None, None) => AmountColumns::Signed(column),
        (None, Some(money_in), Some(money_out)) => AmountColumns::Split {
            money_in,
            money_out,
        },
        _ => return Err(invalid(5, "an amount that is neither one column nor two")),
    };
    let pending = match (optional(12)?, row.get::<_, Option<String>>(13)?) {
        (Some(column), Some(value)) => Some(PendingMarker { column, value }),
        _ => None,
    };
    Ok(CsvMapping {
        delimiter: delimiter_from(&delimiter).ok_or_else(|| invalid(1, &delimiter))?,
        header_rows: column(2)?,
        date_column: column(3)?,
        date_order: date_order_from(&date_order).ok_or_else(|| invalid(4, &date_order))?,
        amount,
        money_out: money_out_from(&money_out).ok_or_else(|| invalid(8, &money_out))?,
        decimal_separator: decimal_from(&decimal).ok_or_else(|| invalid(9, &decimal))?,
        payee_column: column(10)?,
        memo_column: optional(11)?,
        pending,
        transaction_id_column: optional(14)?,
    })
}

fn invalid(index: usize, what: &str) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(
        index,
        rusqlite::types::Type::Text,
        format!("unexpected CSV mapping value: {what}").into(),
    )
}

const DELIMITERS: [(CsvDelimiter, &str); 3] = [
    (CsvDelimiter::Comma, "comma"),
    (CsvDelimiter::Semicolon, "semicolon"),
    (CsvDelimiter::Tab, "tab"),
];
const DATE_ORDERS: [(DateOrder, &str); 3] = [
    (DateOrder::DayMonthYear, "day_month_year"),
    (DateOrder::MonthDayYear, "month_day_year"),
    (DateOrder::YearMonthDay, "year_month_day"),
];
const MONEY_OUT: [(MoneyOut, &str); 2] = [
    (MoneyOut::Negative, "negative"),
    (MoneyOut::Positive, "positive"),
];
const DECIMALS: [(DecimalSeparator, &str); 2] = [
    (DecimalSeparator::Point, "point"),
    (DecimalSeparator::Comma, "comma"),
];

fn code_of<T: PartialEq + Copy>(table: &[(T, &'static str)], value: T) -> &'static str {
    table
        .iter()
        .find(|(each, _)| *each == value)
        .map(|(_, code)| *code)
        .expect("every value has a code")
}

fn value_of<T: Copy>(table: &[(T, &'static str)], code: &str) -> Option<T> {
    table
        .iter()
        .find(|(_, each)| *each == code)
        .map(|(value, _)| *value)
}

fn delimiter_code(value: CsvDelimiter) -> &'static str {
    code_of(&DELIMITERS, value)
}
fn delimiter_from(code: &str) -> Option<CsvDelimiter> {
    value_of(&DELIMITERS, code)
}
fn date_order_code(value: DateOrder) -> &'static str {
    code_of(&DATE_ORDERS, value)
}
fn date_order_from(code: &str) -> Option<DateOrder> {
    value_of(&DATE_ORDERS, code)
}
fn money_out_code(value: MoneyOut) -> &'static str {
    code_of(&MONEY_OUT, value)
}
fn money_out_from(code: &str) -> Option<MoneyOut> {
    value_of(&MONEY_OUT, code)
}
fn decimal_code(value: DecimalSeparator) -> &'static str {
    code_of(&DECIMALS, value)
}
fn decimal_from(code: &str) -> Option<DecimalSeparator> {
    value_of(&DECIMALS, code)
}

#[cfg(test)]
mod tests {
    use stacktite_core::{
        Account, AccountKind, Currency, Date, Fingerprint, Money, Statement, StatementAccount,
        StatementLine,
    };

    use super::*;
    use crate::{Error, ImportSource};

    fn gbp() -> Currency {
        Currency::new("GBP").unwrap()
    }

    fn account(ledger: &Ledger, name: &str) -> AccountId {
        let account = Account::new(name, AccountKind::Current, gbp(), None).unwrap();
        ledger.create_account(&account).unwrap()
    }

    fn statement(payee: &str) -> Statement {
        let line = StatementLine {
            posted: Date::new(2026, 12, 1).unwrap(),
            amount: Money::from_minor(-450, gbp()),
            payee: payee.to_owned(),
            memo: None,
            bank_transaction_id: None,
        };
        let print = Fingerprint::from_text(format!("2026-12-01|-4.50|{payee}|0"));
        Statement::new(StatementAccount::default(), vec![line], vec![print]).unwrap()
    }

    /// A mapping with every optional part set, and split amount columns.
    fn full() -> CsvMapping {
        CsvMapping {
            delimiter: CsvDelimiter::Semicolon,
            header_rows: 3,
            date_column: 0,
            date_order: DateOrder::YearMonthDay,
            amount: AmountColumns::Split {
                money_in: 4,
                money_out: 3,
            },
            money_out: MoneyOut::Positive,
            decimal_separator: DecimalSeparator::Comma,
            payee_column: 1,
            memo_column: Some(2),
            pending: Some(PendingMarker {
                column: 5,
                value: " Pending ".to_owned(),
            }),
            transaction_id_column: Some(6),
        }
    }

    /// The plainest mapping: one signed amount column, nothing optional.
    fn plain() -> CsvMapping {
        CsvMapping {
            delimiter: CsvDelimiter::Tab,
            header_rows: 0,
            date_column: 2,
            date_order: DateOrder::MonthDayYear,
            amount: AmountColumns::Signed(0),
            money_out: MoneyOut::Negative,
            decimal_separator: DecimalSeparator::Point,
            payee_column: 1,
            memo_column: None,
            pending: None,
            transaction_id_column: None,
        }
    }

    fn import_csv(ledger: &Ledger, account: AccountId, payee: &str, mapping: &CsvMapping) {
        let preview = ledger.preview_import(account, statement(payee)).unwrap();
        ledger
            .commit_import(&preview, ImportSource::csv("nov.csv", mapping))
            .unwrap();
    }

    #[test]
    fn an_account_has_no_mapping_until_a_csv_import_saves_one() {
        let ledger = Ledger::open_in_memory().unwrap();
        let everyday = account(&ledger, "Everyday");
        assert!(ledger.csv_mappings().unwrap().is_empty());

        // An import with no mapping, such as a file that needs none, saves none.
        let preview = ledger.preview_import(everyday, statement("costa")).unwrap();
        ledger.commit_import(&preview, "nov.ofx").unwrap();
        assert!(ledger.csv_mappings().unwrap().is_empty());

        import_csv(&ledger, everyday, "pret", &full());
        assert_eq!(
            ledger.csv_mappings().unwrap(),
            HashMap::from([(everyday, full())])
        );
    }

    #[test]
    fn every_part_of_a_mapping_comes_back_as_it_was_saved() {
        let ledger = Ledger::open_in_memory().unwrap();
        let first = account(&ledger, "Everyday");
        let second = account(&ledger, "Card");
        import_csv(&ledger, first, "costa", &full());
        import_csv(&ledger, second, "costa", &plain());
        assert_eq!(
            ledger.csv_mappings().unwrap(),
            HashMap::from([(first, full()), (second, plain())])
        );
    }

    #[test]
    fn a_later_import_replaces_the_accounts_mapping_and_no_other() {
        let ledger = Ledger::open_in_memory().unwrap();
        let first = account(&ledger, "Everyday");
        let second = account(&ledger, "Card");
        import_csv(&ledger, first, "costa", &full());
        import_csv(&ledger, second, "costa", &full());
        import_csv(&ledger, first, "pret", &plain());
        assert_eq!(
            ledger.csv_mappings().unwrap(),
            HashMap::from([(first, plain()), (second, full())])
        );
    }

    #[test]
    fn an_import_into_a_new_account_saves_its_mapping_with_it() {
        let ledger = Ledger::open_in_memory().unwrap();
        let account = Account::new("Joint", AccountKind::Current, gbp(), None).unwrap();
        let (id, _) = ledger
            .import_into_new_account(
                &account,
                &statement("costa"),
                ImportSource::csv("nov.csv", &plain()),
            )
            .unwrap();
        assert_eq!(
            ledger.csv_mappings().unwrap(),
            HashMap::from([(id, plain())])
        );
    }

    #[test]
    fn a_failed_import_saves_no_mapping() {
        let ledger = Ledger::open_in_memory().unwrap();
        account(&ledger, "Joint");
        let taken = Account::new("joint", AccountKind::Current, gbp(), None).unwrap();
        let refused = ledger.import_into_new_account(
            &taken,
            &statement("costa"),
            ImportSource::csv("nov.csv", &plain()),
        );
        assert!(matches!(refused, Err(Error::DuplicateAccountName { .. })));
        assert!(ledger.csv_mappings().unwrap().is_empty());
    }

    #[test]
    fn the_table_refuses_a_contradictory_mapping() {
        let ledger = Ledger::open_in_memory().unwrap();
        let id = account(&ledger, "Everyday");
        let same_columns = CsvMapping {
            amount: AmountColumns::Split {
                money_in: 3,
                money_out: 3,
            },
            ..full()
        };
        let refused = ledger.write(|tx| save(tx, id, &same_columns));
        assert!(matches!(refused, Err(Error::Sqlite(_))));
        let half_pending = ledger.write(|tx| {
            save(tx, id, &plain())?;
            tx.execute(
                "UPDATE csv_mappings SET pending_value = NULL, pending_column = 2",
                [],
            )?;
            Ok(())
        });
        assert!(matches!(half_pending, Err(Error::Sqlite(_))));
        assert!(ledger.csv_mappings().unwrap().is_empty());
    }

    #[test]
    fn every_code_reads_back_as_its_value() {
        for (value, code) in DELIMITERS {
            assert_eq!(delimiter_from(delimiter_code(value)), Some(value), "{code}");
        }
        for (value, code) in DATE_ORDERS {
            assert_eq!(
                date_order_from(date_order_code(value)),
                Some(value),
                "{code}"
            );
        }
        for (value, code) in MONEY_OUT {
            assert_eq!(money_out_from(money_out_code(value)), Some(value), "{code}");
        }
        for (value, code) in DECIMALS {
            assert_eq!(decimal_from(decimal_code(value)), Some(value), "{code}");
        }
        assert_eq!(delimiter_from("pipe"), None);
    }
}
