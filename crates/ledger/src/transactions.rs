use rusqlite::types::Type;
use rusqlite::{Connection, OptionalExtension, Row, params};
use stacktite_core::{Currency, Date, Fingerprint, Money, Transaction};

use crate::filter::MatchingRows;
use crate::rules::set_by;
use crate::{
    AccountId, CategoryId, Error, ImportId, Ledger, Result, Revision, SetBy, TransactionFilter,
    TransferId, TransferSide,
};

pub const MAX_PAGE_SIZE: usize = 500;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TransactionId(pub(crate) i64);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredTransaction {
    pub id: TransactionId,
    pub account: AccountId,
    pub category: Option<CategoryId>,
    pub transfer: Option<TransferSide>,
    pub set_by: Option<SetBy>,
    pub transaction: Transaction,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TransactionCursor {
    pub(crate) posted: Date,
    pub(crate) id: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TransactionPage {
    pub transactions: Vec<StoredTransaction>,
    pub next: Option<TransactionCursor>,
}

impl Ledger {
    pub fn list_transactions(
        &self,
        filter: &TransactionFilter,
        after: Option<TransactionCursor>,
        page_size: usize,
    ) -> Result<(Revision, TransactionPage)> {
        let page_size = page_size.clamp(1, MAX_PAGE_SIZE);
        self.read_with_revision(|conn| page(conn, filter, after, page_size))
    }

    pub fn has_transactions(&self) -> Result<(Revision, bool)> {
        self.read_with_revision(|conn| {
            Ok(
                conn.query_row("SELECT EXISTS (SELECT 1 FROM transactions)", [], |row| {
                    row.get(0)
                })?,
            )
        })
    }
}

pub(crate) fn insert_transactions(
    tx: &rusqlite::Transaction<'_>,
    account: AccountId,
    import: Option<ImportId>,
    transactions: &[Transaction],
) -> Result<Vec<TransactionId>> {
    let currency = account_currency(tx, account)?;
    if let Some((index, wrong)) = transactions
        .iter()
        .enumerate()
        .find(|(_, t)| t.amount.currency() != currency)
    {
        return Err(Error::TransactionCurrency {
            index,
            account: currency,
            transaction: wrong.amount.currency(),
        });
    }
    if transactions
        .iter()
        .any(|t| t.fingerprint.as_str().is_empty())
    {
        return Err(Error::EmptyFingerprint);
    }

    tx.execute_batch("SAVEPOINT insert_transactions")?;
    match insert_rows(tx, account, import, transactions) {
        Ok(ids) => {
            tx.execute_batch("RELEASE insert_transactions")?;
            Ok(ids)
        }
        Err(error) => {
            match tx.execute_batch("ROLLBACK TO insert_transactions; RELEASE insert_transactions") {
                Ok(()) => Err(error),
                Err(_) if tx.is_autocommit() => Err(error),
                Err(undo) => Err(undo.into()),
            }
        }
    }
}

fn insert_rows(
    tx: &rusqlite::Transaction<'_>,
    account: AccountId,
    import: Option<ImportId>,
    transactions: &[Transaction],
) -> Result<Vec<TransactionId>> {
    let mut insert = tx.prepare_cached(
        "INSERT INTO transactions
             (account_id, posted, amount_minor, payee, memo, fingerprint, bank_transaction_id,
              import_id)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
    )?;
    let import = import.map(|import| import.0);
    let mut ids = Vec::with_capacity(transactions.len());
    for (index, transaction) in transactions.iter().enumerate() {
        insert
            .execute(params![
                account.0,
                transaction.posted.to_iso_string(),
                transaction.amount.minor(),
                transaction.payee,
                transaction.memo,
                transaction.fingerprint.as_str(),
                transaction.bank_transaction_id,
                import,
            ])
            .map_err(|error| duplicate_fingerprint(error, index, transaction))?;
        ids.push(TransactionId(tx.last_insert_rowid()));
    }
    Ok(ids)
}

pub(crate) fn account_currency(conn: &Connection, account: AccountId) -> Result<Currency> {
    let code: String = conn
        .query_row(
            "SELECT currency FROM accounts WHERE id = ?1",
            [account.0],
            |row| row.get(0),
        )
        .optional()?
        .ok_or(Error::UnknownAccount(account))?;
    Currency::new(&code)
        .map_err(|e| rusqlite::Error::FromSqlConversionFailure(0, Type::Text, e.into()).into())
}

fn duplicate_fingerprint(error: rusqlite::Error, index: usize, transaction: &Transaction) -> Error {
    match &error {
        rusqlite::Error::SqliteFailure(failure, Some(message))
            if failure.extended_code == rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE
                && message
                    == "UNIQUE constraint failed: transactions.account_id, transactions.fingerprint" =>
        {
            Error::DuplicateFingerprint {
                index,
                fingerprint: transaction.fingerprint.as_str().to_owned(),
            }
        }
        _ => error.into(),
    }
}

fn page(
    conn: &Connection,
    filter: &TransactionFilter,
    after: Option<TransactionCursor>,
    page_size: usize,
) -> Result<TransactionPage> {
    let (sql, values) = page_query(filter, after, page_size);
    let mut statement = conn.prepare_cached(&sql)?;
    let rows = statement.query_map(rusqlite::params_from_iter(values), stored_transaction)?;
    let mut transactions = rows.collect::<rusqlite::Result<Vec<_>>>()?;
    let next = if transactions.len() > page_size {
        transactions.truncate(page_size);
        transactions.last().map(|last| TransactionCursor {
            posted: last.transaction.posted,
            id: last.id.0,
        })
    } else {
        None
    };
    Ok(TransactionPage { transactions, next })
}

pub(crate) fn page_query(
    filter: &TransactionFilter,
    after: Option<TransactionCursor>,
    page_size: usize,
) -> (String, Vec<rusqlite::types::Value>) {
    let mut rows = MatchingRows::new(filter, after);
    let limit = i64::try_from(page_size + 1).expect("page size is at most MAX_PAGE_SIZE");
    let limit = rows.bind(limit);
    let sql = format!(
        "SELECT {STORED_COLUMNS}
         {}
         ORDER BY t.posted DESC, t.id DESC
         LIMIT {limit}",
        rows.source_with(OTHER_SIDE)
    );
    (sql, rows.values)
}

pub(crate) const STORED_COLUMNS: &str = "t.id, t.account_id, t.posted, t.amount_minor, a.currency,
                t.payee, t.memo, t.fingerprint, t.bank_transaction_id, t.category_id,
                t.transfer_id, coalesce(o.account_id, f.other_account_id), o.id,
                t.set_by, t.rule_id";

pub(crate) const OTHER_SIDE: &str = "LEFT JOIN transactions AS o
             ON o.transfer_id = t.transfer_id AND o.id <> t.id
         LEFT JOIN transfers AS f ON f.id = t.transfer_id";

pub(crate) fn find_transaction(conn: &Connection, id: TransactionId) -> Result<StoredTransaction> {
    let mut statement = conn.prepare_cached(&format!(
        "SELECT {STORED_COLUMNS}
         FROM transactions AS t
         CROSS JOIN accounts AS a ON a.id = t.account_id
         {OTHER_SIDE}
         WHERE t.id = ?1"
    ))?;
    statement
        .query_row([id.0], stored_transaction)
        .optional()?
        .ok_or(Error::UnknownTransaction(id))
}

pub(crate) fn stored_transaction(row: &Row<'_>) -> rusqlite::Result<StoredTransaction> {
    let invalid = |column: usize, error: Box<dyn std::error::Error + Send + Sync>| {
        rusqlite::Error::FromSqlConversionFailure(column, Type::Text, error)
    };
    let posted: String = row.get(2)?;
    let posted = Date::from_iso(&posted).map_err(|e| invalid(2, e.into()))?;
    let currency: String = row.get(4)?;
    let currency = Currency::new(&currency).map_err(|e| invalid(4, e.into()))?;
    let transfer = match row.get(10)? {
        Some(id) => Some(TransferSide {
            id: TransferId(id),
            other_account: row.get::<_, Option<i64>>(11)?.map(AccountId),
            other_side: row.get::<_, Option<i64>>(12)?.map(TransactionId),
        }),
        None => None,
    };
    Ok(StoredTransaction {
        id: TransactionId(row.get(0)?),
        account: AccountId(row.get(1)?),
        category: row.get::<_, Option<i64>>(9)?.map(CategoryId),
        transfer,
        set_by: set_by(row, 13, 14)?,
        transaction: Transaction {
            posted,
            amount: Money::from_minor(row.get(3)?, currency),
            payee: row.get(5)?,
            memo: row.get(6)?,
            fingerprint: Fingerprint::from_text(row.get(7)?),
            bank_transaction_id: row.get(8)?,
        },
    })
}

#[cfg(test)]
mod tests {
    use stacktite_core::{Account, AccountKind, Statement, StatementAccount, StatementLine};

    use super::*;
    use crate::TempLedger;

    fn currency(code: &str) -> Currency {
        Currency::new(code).unwrap()
    }

    fn create_account(ledger: &Ledger, name: &str, code: &str) -> AccountId {
        let account = Account::new(name, AccountKind::Current, currency(code), None).unwrap();
        ledger.create_account(&account).unwrap()
    }

    fn transaction(posted: Date, minor: i64, code: &str, print: &str) -> Transaction {
        Transaction {
            posted,
            amount: Money::from_minor(minor, currency(code)),
            payee: "Corner Shop".to_owned(),
            memo: None,
            fingerprint: Fingerprint::from_text(print.to_owned()),
            bank_transaction_id: None,
        }
    }

    fn day(n: u32) -> Date {
        let year = u16::try_from(2000 + n / (28 * 12)).unwrap();
        let month = u8::try_from(n / 28 % 12 + 1).unwrap();
        let day = u8::try_from(n % 28 + 1).unwrap();
        Date::new(year, month, day).unwrap()
    }

    fn insert(ledger: &Ledger, account: AccountId, rows: &[Transaction]) -> Vec<TransactionId> {
        ledger
            .write(|tx| insert_transactions(tx, account, None, rows))
            .unwrap()
    }

    fn every_page(
        ledger: &Ledger,
        filter: &TransactionFilter,
        page_size: usize,
    ) -> Vec<StoredTransaction> {
        let mut all = Vec::new();
        let mut after = None;
        loop {
            let (_, page) = ledger.list_transactions(filter, after, page_size).unwrap();
            assert!(page.transactions.len() <= page_size);
            all.extend(page.transactions);
            match page.next {
                Some(next) => after = Some(next),
                None => return all,
            }
        }
    }

    #[test]
    fn stores_a_transaction_and_reads_it_back_unchanged() {
        let file = TempLedger::new();
        for ledger in [file.ledger.clone(), Ledger::open_in_memory().unwrap()] {
            let account = create_account(&ledger, "Everyday", "GBP");
            let coffee = Transaction {
                posted: Date::new(2026, 12, 12).unwrap(),
                amount: Money::from_decimal("-4.50", currency("GBP")).unwrap(),
                payee: "Costa Coffee".to_owned(),
                memo: Some("Card 1234".to_owned()),
                fingerprint: Fingerprint::from_text("2026-12-12|-4.50|costa coffee|0".to_owned()),
                bank_transaction_id: Some("FIT-1".to_owned()),
            };

            let ids = insert(&ledger, account, std::slice::from_ref(&coffee));

            let (_, page) = ledger
                .list_transactions(&TransactionFilter::everything(), None, 10)
                .unwrap();
            assert_eq!(
                page,
                TransactionPage {
                    transactions: vec![StoredTransaction {
                        id: ids[0],
                        account,
                        category: None,
                        transfer: None,
                        set_by: None,
                        transaction: coffee,
                    }],
                    next: None,
                }
            );
        }
    }

    #[test]
    fn stores_the_amount_as_minor_units_and_the_date_as_iso_text() {
        let ledger = Ledger::open_in_memory().unwrap();
        let account = create_account(&ledger, "Kuwait", "KWD");
        let posted = Date::new(2026, 2, 3).unwrap();
        insert(
            &ledger,
            account,
            &[transaction(posted, -1_234, "KWD", "print")],
        );

        let stored: (i64, String) = ledger
            .read(|conn| {
                Ok(
                    conn.query_row("SELECT amount_minor, posted FROM transactions", [], |row| {
                        Ok((row.get(0)?, row.get(1)?))
                    })?,
                )
            })
            .unwrap();
        assert_eq!(stored, (-1_234, "2026-02-03".to_owned()));
    }

    #[test]
    fn refuses_a_transaction_in_another_currency_than_its_account() {
        let ledger = Ledger::open_in_memory().unwrap();
        let account = create_account(&ledger, "Everyday", "GBP");
        let rows = [
            transaction(day(1), -100, "GBP", "a"),
            transaction(day(2), -100, "EUR", "b"),
        ];

        let result = ledger.write(|tx| insert_transactions(tx, account, None, &rows));

        assert!(
            matches!(
                result,
                Err(Error::TransactionCurrency { index, account, transaction })
                    if index == 1
                        && account == currency("GBP")
                        && transaction == currency("EUR")
            ),
            "{result:?}"
        );
        assert!(every_page(&ledger, &TransactionFilter::everything(), 10).is_empty());
    }

    #[test]
    fn refuses_an_account_that_does_not_exist() {
        let ledger = Ledger::open_in_memory().unwrap();
        let missing = AccountId(42);
        let result = ledger.write(|tx| {
            insert_transactions(tx, missing, None, &[transaction(day(1), 1, "GBP", "a")])
        });
        assert!(
            matches!(result, Err(Error::UnknownAccount(id)) if id == missing),
            "{result:?}"
        );
    }

    #[test]
    fn the_unknown_account_message_shows_the_bare_id() {
        assert_eq!(
            Error::UnknownAccount(AccountId(42)).to_string(),
            "there is no account with id 42"
        );
    }

    #[test]
    fn listing_an_unknown_account_gives_one_empty_page() {
        let file = TempLedger::new();
        for ledger in [file.ledger.clone(), Ledger::open_in_memory().unwrap()] {
            let account = create_account(&ledger, "Everyday", "GBP");
            insert(&ledger, account, &[transaction(day(1), -1, "GBP", "a")]);

            let (_, page) = ledger
                .list_transactions(&TransactionFilter::account(AccountId(42)), None, 10)
                .unwrap();

            assert_eq!(
                page,
                TransactionPage {
                    transactions: Vec::new(),
                    next: None,
                }
            );
        }
    }

    #[test]
    fn another_unique_index_is_not_reported_as_a_duplicate_fingerprint() {
        let ledger = Ledger::open_in_memory().unwrap();
        let account = create_account(&ledger, "Everyday", "GBP");
        let rows = [
            transaction(day(1), -1, "GBP", "first"),
            transaction(day(2), -1, "GBP", "second"),
        ];

        let result = ledger.write(|tx| {
            tx.execute_batch("CREATE UNIQUE INDEX transactions_payee ON transactions (payee)")?;
            insert_transactions(tx, account, None, &rows)
        });

        assert!(matches!(result, Err(Error::Sqlite(_))), "{result:?}");
    }

    #[test]
    fn the_database_refuses_a_second_fingerprint_in_one_account() {
        let ledger = Ledger::open_in_memory().unwrap();
        let everyday = create_account(&ledger, "Everyday", "GBP");
        let savings = create_account(&ledger, "Savings", "GBP");
        insert(
            &ledger,
            everyday,
            &[transaction(day(1), -450, "GBP", "same")],
        );

        let result = ledger.write(|tx| {
            insert_transactions(
                tx,
                everyday,
                None,
                &[
                    transaction(day(2), -100, "GBP", "new"),
                    transaction(day(3), -999, "GBP", "same"),
                ],
            )
        });
        assert!(
            matches!(&result, Err(Error::DuplicateFingerprint { index: 1, fingerprint }) if fingerprint == "same"),
            "{result:?}"
        );

        let raw = ledger.write(|tx| {
            Ok(tx.execute(
                "INSERT INTO transactions (account_id, posted, amount_minor, payee, fingerprint)
                 VALUES (?1, '2026-01-01', 1, '', 'same')",
                [everyday.0],
            )?)
        });
        assert!(matches!(raw, Err(Error::Sqlite(_))), "{raw:?}");

        let fresh = ledger.write(|tx| {
            Ok(tx.execute(
                "INSERT INTO transactions (account_id, posted, amount_minor, payee, fingerprint)
                 VALUES (?1, '2026-01-01', 1, '', 'fresh')",
                [everyday.0],
            )?)
        });
        assert!(matches!(fresh, Ok(1)), "{fresh:?}");

        insert(
            &ledger,
            savings,
            &[transaction(day(1), -450, "GBP", "same")],
        );
        assert_eq!(
            every_page(&ledger, &TransactionFilter::account(everyday), 10).len(),
            2
        );
        assert_eq!(
            every_page(&ledger, &TransactionFilter::account(savings), 10).len(),
            1
        );
    }

    fn insert_ignoring_failure(
        ledger: &Ledger,
        account: AccountId,
        earlier: &[Transaction],
        rows: &[Transaction],
    ) -> Error {
        ledger
            .write(|tx| {
                insert_transactions(tx, account, None, earlier)?;
                Ok(insert_transactions(tx, account, None, rows))
            })
            .unwrap()
            .expect_err("the insert should have failed")
    }

    fn fingerprints(ledger: &Ledger) -> Vec<String> {
        let mut found: Vec<_> = every_page(ledger, &TransactionFilter::everything(), 50)
            .into_iter()
            .map(|s| s.transaction.fingerprint.as_str().to_owned())
            .collect();
        found.sort();
        found
    }

    #[test]
    fn a_handled_duplicate_fingerprint_stores_none_of_the_calls_rows() {
        let ledger = Ledger::open_in_memory().unwrap();
        let account = create_account(&ledger, "Everyday", "GBP");
        insert(&ledger, account, &[transaction(day(1), -1, "GBP", "old")]);

        let error = insert_ignoring_failure(
            &ledger,
            account,
            &[transaction(day(2), -1, "GBP", "earlier")],
            &[
                transaction(day(3), -1, "GBP", "first"),
                transaction(day(4), -1, "GBP", "second"),
                transaction(day(5), -1, "GBP", "old"),
            ],
        );

        assert!(
            matches!(error, Error::DuplicateFingerprint { index: 2, .. }),
            "{error:?}"
        );
        assert_eq!(fingerprints(&ledger), ["earlier", "old"]);
    }

    #[test]
    fn a_handled_duplicate_inside_the_call_stores_none_of_the_calls_rows() {
        let ledger = Ledger::open_in_memory().unwrap();
        let account = create_account(&ledger, "Everyday", "GBP");

        let error = insert_ignoring_failure(
            &ledger,
            account,
            &[transaction(day(2), -1, "GBP", "earlier")],
            &[
                transaction(day(3), -1, "GBP", "twice"),
                transaction(day(4), -1, "GBP", "twice"),
            ],
        );

        assert!(
            matches!(error, Error::DuplicateFingerprint { index: 1, .. }),
            "{error:?}"
        );
        assert_eq!(fingerprints(&ledger), ["earlier"]);
    }

    #[test]
    fn a_handled_currency_mismatch_stores_none_of_the_calls_rows() {
        let ledger = Ledger::open_in_memory().unwrap();
        let account = create_account(&ledger, "Everyday", "GBP");

        let error = insert_ignoring_failure(
            &ledger,
            account,
            &[transaction(day(2), -1, "GBP", "earlier")],
            &[
                transaction(day(3), -1, "GBP", "first"),
                transaction(day(4), -1, "EUR", "second"),
            ],
        );

        assert!(
            matches!(error, Error::TransactionCurrency { index: 1, .. }),
            "{error:?}"
        );
        assert_eq!(fingerprints(&ledger), ["earlier"]);
    }

    #[test]
    fn a_handled_unknown_account_stores_nothing() {
        let ledger = Ledger::open_in_memory().unwrap();
        let account = create_account(&ledger, "Everyday", "GBP");
        let result = ledger.write(|tx| {
            insert_transactions(
                tx,
                account,
                None,
                &[transaction(day(2), -1, "GBP", "earlier")],
            )?;
            Ok(insert_transactions(
                tx,
                AccountId(42),
                None,
                &[transaction(day(3), -1, "GBP", "first")],
            ))
        });

        assert!(
            matches!(result, Ok(Err(Error::UnknownAccount(AccountId(42))))),
            "{result:?}"
        );
        assert_eq!(fingerprints(&ledger), ["earlier"]);
    }

    #[test]
    fn refuses_an_empty_fingerprint_and_stores_nothing() {
        let ledger = Ledger::open_in_memory().unwrap();
        let account = create_account(&ledger, "Everyday", "GBP");

        let error = insert_ignoring_failure(
            &ledger,
            account,
            &[transaction(day(2), -1, "GBP", "earlier")],
            &[
                transaction(day(3), -1, "GBP", "first"),
                transaction(day(4), -1, "GBP", ""),
            ],
        );

        assert!(matches!(error, Error::EmptyFingerprint), "{error:?}");
        assert_eq!(fingerprints(&ledger), ["earlier"]);
    }

    #[test]
    fn a_full_disk_reports_the_insert_error_not_the_lost_savepoint() {
        let ledger = Ledger::open_in_memory().unwrap();
        let account = create_account(&ledger, "Everyday", "GBP");
        let rows: Vec<Transaction> = (0..500)
            .map(|i| Transaction {
                payee: "x".repeat(4_000),
                ..transaction(day(1), -1, "GBP", &format!("row {i}"))
            })
            .collect();

        let mut inserted = None;
        let mut whole_write_abandoned = false;
        let write = ledger.write(|tx| {
            let pages: i64 = tx.pragma_query_value(None, "page_count", |row| row.get(0))?;
            tx.pragma_update(None, "max_page_count", pages)?;
            inserted = Some(insert_transactions(tx, account, None, &rows));
            whole_write_abandoned = tx.is_autocommit();
            Ok(())
        });

        assert!(whole_write_abandoned, "SQLite kept the write open");
        assert!(
            matches!(
                &inserted,
                Some(Err(Error::Sqlite(rusqlite::Error::SqliteFailure(failure, _))))
                    if failure.code == rusqlite::ErrorCode::DiskFull
            ),
            "{inserted:?}"
        );
        assert!(write.is_err(), "{write:?}");
    }

    #[test]
    fn a_later_call_in_the_same_write_works_after_a_handled_failure() {
        let ledger = Ledger::open_in_memory().unwrap();
        let account = create_account(&ledger, "Everyday", "GBP");
        ledger
            .write(|tx| {
                let failed = insert_transactions(
                    tx,
                    account,
                    None,
                    &[
                        transaction(day(1), -1, "GBP", "a"),
                        transaction(day(1), -1, "GBP", "a"),
                    ],
                );
                assert!(failed.is_err());
                insert_transactions(tx, account, None, &[transaction(day(2), -1, "GBP", "a")])
            })
            .unwrap();
        assert_eq!(fingerprints(&ledger), ["a"]);
    }

    fn import_file(ledger: &Ledger, account: AccountId, lines: &[(Date, &str)]) {
        let lines: Vec<StatementLine> = lines
            .iter()
            .map(|&(posted, payee)| StatementLine {
                posted,
                amount: Money::from_minor(-100, currency("GBP")),
                payee: payee.to_owned(),
                memo: None,
                bank_transaction_id: None,
            })
            .collect();
        let prints = lines
            .iter()
            .map(|line| Fingerprint::from_text(line.payee.clone()))
            .collect();
        let statement = Statement::new(StatementAccount::default(), lines, prints).unwrap();
        let rows: Vec<Transaction> = statement
            .entries_oldest_first()
            .map(|(line, print)| Transaction::from_statement_line(line, print))
            .collect();
        insert(ledger, account, &rows);
    }

    #[test]
    fn a_day_lists_newest_first_whichever_direction_the_file_was_written_in() {
        let ledger = Ledger::open_in_memory().unwrap();
        let from_newest_first = create_account(&ledger, "Everyday", "GBP");
        let from_oldest_first = create_account(&ledger, "Savings", "GBP");
        import_file(
            &ledger,
            from_newest_first,
            &[
                (day(2), "rent"),
                (day(1), "dinner"),
                (day(1), "lunch"),
                (day(1), "breakfast"),
                (day(0), "bus"),
            ],
        );
        import_file(
            &ledger,
            from_oldest_first,
            &[
                (day(0), "bus"),
                (day(1), "breakfast"),
                (day(1), "lunch"),
                (day(1), "dinner"),
                (day(2), "rent"),
            ],
        );

        let listed = |account| -> Vec<String> {
            every_page(&ledger, &TransactionFilter::account(account), 2)
                .into_iter()
                .map(|stored| stored.transaction.payee)
                .collect()
        };
        let expected = ["rent", "dinner", "lunch", "breakfast", "bus"];
        assert_eq!(listed(from_newest_first), expected);
        assert_eq!(listed(from_oldest_first), expected);
    }

    #[test]
    fn refuses_two_transactions_with_one_fingerprint_in_the_same_insert() {
        let ledger = Ledger::open_in_memory().unwrap();
        let account = create_account(&ledger, "Everyday", "GBP");
        let result = ledger.write(|tx| {
            insert_transactions(
                tx,
                account,
                None,
                &[
                    transaction(day(1), -1, "GBP", "twice"),
                    transaction(day(1), -1, "GBP", "twice"),
                ],
            )
        });
        assert!(
            matches!(result, Err(Error::DuplicateFingerprint { index: 1, .. })),
            "{result:?}"
        );
        assert!(every_page(&ledger, &TransactionFilter::everything(), 10).is_empty());
    }

    #[test]
    fn the_database_refuses_malformed_rows() {
        let ledger = Ledger::open_in_memory().unwrap();
        let id = create_account(&ledger, "Everyday", "GBP").0;
        let accepted = ledger.write(|tx| {
            Ok(tx.execute(
                &format!(
                    "INSERT INTO transactions \
                     (account_id, posted, amount_minor, payee, fingerprint) \
                     VALUES ({id}, '2026-01-01', 1, '', 'good')"
                ),
                [],
            )?)
        });
        assert!(matches!(accepted, Ok(1)), "{accepted:?}");
        let bad = [
            (
                "unknown account",
                "999, '2026-01-01', 1, '', 'a'".to_owned(),
            ),
            (
                "bank date format",
                format!("{id}, '01/01/2026', 1, '', 'a'"),
            ),
            (
                "fractional amount",
                format!("{id}, '2026-01-01', 1.5, '', 'a'"),
            ),
            (
                "empty fingerprint",
                format!("{id}, '2026-01-01', 1, '', ''"),
            ),
        ];
        for (case, values) in bad {
            let result = ledger.write(|tx| {
                Ok(tx.execute(
                    &format!(
                        "INSERT INTO transactions \
                         (account_id, posted, amount_minor, payee, fingerprint) VALUES ({values})"
                    ),
                    [],
                )?)
            });
            assert!(
                matches!(result, Err(Error::Sqlite(_))),
                "{case}: {result:?}"
            );
        }
        assert_eq!(
            every_page(&ledger, &TransactionFilter::everything(), 10).len(),
            1
        );
    }

    #[test]
    fn pages_return_every_row_once_newest_first_in_a_stable_order() {
        let ledger = Ledger::open_in_memory().unwrap();
        let everyday = create_account(&ledger, "Everyday", "GBP");
        let savings = create_account(&ledger, "Savings", "GBP");
        let rows = |account: &str| -> Vec<Transaction> {
            (0..120)
                .map(|i| {
                    transaction(
                        day((i * 37) % 30),
                        -i64::from(i),
                        "GBP",
                        &format!("{account} {i}"),
                    )
                })
                .collect()
        };
        let mut ids = insert(&ledger, everyday, &rows("everyday"));
        ids.extend(insert(&ledger, savings, &rows("savings")));

        for page_size in [1, 7, 120, 1_000] {
            let all = every_page(&ledger, &TransactionFilter::everything(), page_size);
            assert_eq!(all.len(), 240, "page size {page_size}");
            let keys: Vec<_> = all.iter().map(|s| (s.transaction.posted, s.id)).collect();
            let mut expected = keys.clone();
            expected.sort_by(|a, b| b.cmp(a));
            expected.dedup();
            assert_eq!(keys, expected, "page size {page_size}");

            let mut seen: Vec<_> = all.iter().map(|s| s.id).collect();
            seen.sort();
            let mut stored = ids.clone();
            stored.sort();
            assert_eq!(seen, stored, "page size {page_size}");

            let one = every_page(&ledger, &TransactionFilter::account(savings), page_size);
            assert_eq!(one.len(), 120);
            assert!(one.iter().all(|s| s.account == savings));
            let filtered: Vec<_> = all.into_iter().filter(|s| s.account == savings).collect();
            assert_eq!(one, filtered, "page size {page_size}");
        }

        assert_eq!(
            every_page(&ledger, &TransactionFilter::everything(), 9),
            every_page(&ledger, &TransactionFilter::everything(), 9)
        );
    }

    #[test]
    fn an_empty_ledger_has_one_empty_page() {
        let ledger = Ledger::open_in_memory().unwrap();
        let (_, page) = ledger
            .list_transactions(&TransactionFilter::everything(), None, 50)
            .unwrap();
        assert_eq!(
            page,
            TransactionPage {
                transactions: Vec::new(),
                next: None
            }
        );
    }

    #[test]
    fn page_size_is_kept_between_one_and_the_maximum() {
        let ledger = Ledger::open_in_memory().unwrap();
        let account = create_account(&ledger, "Everyday", "GBP");
        let rows: Vec<_> = (0..(MAX_PAGE_SIZE as u32 + 5))
            .map(|i| transaction(day(i % 50), 1, "GBP", &format!("{i}")))
            .collect();
        insert(&ledger, account, &rows);

        let (_, page) = ledger
            .list_transactions(&TransactionFilter::everything(), None, 0)
            .unwrap();
        assert_eq!(page.transactions.len(), 1);
        assert!(page.next.is_some());

        let (_, page) = ledger
            .list_transactions(&TransactionFilter::everything(), None, usize::MAX)
            .unwrap();
        assert_eq!(page.transactions.len(), MAX_PAGE_SIZE);
        assert!(page.next.is_some());
    }

    #[test]
    fn a_page_returns_the_revision_it_read_at() {
        let file = TempLedger::new();
        for ledger in [file.ledger.clone(), Ledger::open_in_memory().unwrap()] {
            let account = create_account(&ledger, "Everyday", "GBP");
            let (revision, _) = ledger
                .list_transactions(&TransactionFilter::everything(), None, 10)
                .unwrap();
            assert_eq!(revision, ledger.revision().unwrap());

            insert(&ledger, account, &[transaction(day(1), 1, "GBP", "a")]);

            assert_ne!(revision, ledger.revision().unwrap());
            let (after, page) = ledger
                .list_transactions(&TransactionFilter::everything(), None, 10)
                .unwrap();
            assert_eq!(after, ledger.revision().unwrap());
            assert_eq!(page.transactions.len(), 1);
        }
    }

    #[test]
    fn whether_there_are_transactions_follows_every_write_with_its_revision() {
        let file = TempLedger::new();
        for ledger in [file.ledger.clone(), Ledger::open_in_memory().unwrap()] {
            assert_eq!(
                ledger.has_transactions().unwrap(),
                (ledger.revision().unwrap(), false)
            );

            let account = create_account(&ledger, "Everyday", "GBP");
            assert_eq!(
                ledger.has_transactions().unwrap(),
                (ledger.revision().unwrap(), false),
                "an account alone is not a transaction"
            );

            insert(&ledger, account, &[transaction(day(1), -450, "GBP", "a")]);
            assert_eq!(
                ledger.has_transactions().unwrap(),
                (ledger.revision().unwrap(), true)
            );

            ledger
                .write(|tx| Ok(tx.execute("DELETE FROM transactions", [])?))
                .unwrap();
            assert_eq!(
                ledger.has_transactions().unwrap(),
                (ledger.revision().unwrap(), false)
            );
        }
    }

    #[test]
    fn transactions_written_by_another_process_are_seen_at_a_later_revision() {
        let app = TempLedger::new();
        let other = Ledger::open(&app.path).unwrap();
        let (before, any) = app.ledger.has_transactions().unwrap();
        assert!(!any);

        let account = create_account(&other, "Everyday", "GBP");
        insert(&other, account, &[transaction(day(1), -450, "GBP", "a")]);

        let (after, any) = app.ledger.has_transactions().unwrap();
        assert!(any);
        assert_ne!(after, before);
    }

    #[test]
    fn a_page_deep_in_a_large_ledger_seeks_through_an_index() {
        let file = TempLedger::new();
        let ledger = &file.ledger;
        let accounts = [
            create_account(ledger, "Everyday", "GBP"),
            create_account(ledger, "Card", "GBP"),
        ];
        for (a, &account) in accounts.iter().enumerate() {
            let rows: Vec<_> = (0..50_000u32)
                .map(|i| transaction(day(i / 20), -1, "GBP", &format!("{a} {i}")))
                .collect();
            insert(ledger, account, &rows);
        }

        let deep = TransactionCursor {
            posted: day(49),
            id: i64::MAX,
        };
        for filter in [
            TransactionFilter::everything(),
            TransactionFilter::account(accounts[1]),
        ] {
            for after in [None, Some(deep)] {
                let (sql, values) = page_query(&filter, after, 100);
                let plan: Vec<String> = ledger
                    .read(|conn| {
                        let mut statement = conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}"))?;
                        let rows = statement
                            .query_map(rusqlite::params_from_iter(&values), |row| row.get(3))?;
                        Ok(rows.collect::<rusqlite::Result<_>>()?)
                    })
                    .unwrap();
                let index = match filter.account {
                    Some(_) => "transactions_account_posted",
                    None => "transactions_posted",
                };
                let walk = plan
                    .iter()
                    .find(|step| step.contains(&format!("USING INDEX {index}")))
                    .unwrap_or_else(|| panic!("{filter:?} {after:?} misses {index}: {plan:?}"));
                assert!(
                    !plan.iter().any(|step| step.contains("TEMP B-TREE")),
                    "{filter:?} {after:?} sorts: {plan:?}"
                );
                assert!(
                    plan.iter()
                        .all(|step| step == walk || step.starts_with("SEARCH")),
                    "{filter:?} {after:?} scans more than the page: {plan:?}"
                );
                if after.is_some() {
                    assert!(
                        walk.starts_with("SEARCH") && walk.contains("posted<"),
                        "{filter:?} doesn't seek on posted after a cursor: {plan:?}"
                    );
                }

                let (_, page) = ledger.list_transactions(&filter, after, 100).unwrap();
                assert_eq!(page.transactions.len(), 100);
            }
        }
    }

    #[test]
    fn a_stored_value_that_no_longer_decodes_is_reported_not_skipped() {
        let ledger = Ledger::open_in_memory().unwrap();
        let account = create_account(&ledger, "Everyday", "GBP");
        insert(&ledger, account, &[transaction(day(1), 1, "GBP", "a")]);
        ledger
            .write(|tx| {
                Ok(tx.execute_batch(
                    "PRAGMA ignore_check_constraints = ON;
                     UPDATE transactions SET posted = '2026-02-30';
                     PRAGMA ignore_check_constraints = OFF;",
                )?)
            })
            .unwrap();

        let result = ledger.list_transactions(&TransactionFilter::everything(), None, 10);
        assert!(
            matches!(
                result,
                Err(Error::Sqlite(rusqlite::Error::FromSqlConversionFailure(
                    2,
                    ..
                )))
            ),
            "{result:?}"
        );
    }
}
