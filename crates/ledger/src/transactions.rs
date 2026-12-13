//! Transactions: storing them and reading them back a page at a time.
//!
//! The `transactions` table belongs to this module. Its rows are only read
//! and written here: written by [`insert_transactions`], which a write use
//! case composes inside [`Ledger::write`], and read by
//! [`Ledger::list_transactions`].
//!
//! Pages are keyset-paginated on `(posted, id)`, newest first, so a page deep
//! in a large ledger costs the same as the first one and every row appears
//! exactly once while nothing is added. Each page comes with the
//! [`Revision`] it was read at; a view reloads from the top when that
//! revision goes stale.

use rusqlite::types::Type;
use rusqlite::{Connection, OptionalExtension, Row, params};
use stacktite_core::{Currency, Date, Fingerprint, Money, Transaction};

use crate::{AccountId, Error, Ledger, Result, Revision};

/// The most transactions one page holds. Larger requests are cut to this, so
/// a single read stays short.
pub const MAX_PAGE_SIZE: usize = 500;

/// The ledger's id for a transaction. Ids are only ever handed out by the
/// ledger, so one always names a transaction that was stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TransactionId(i64);

/// A transaction as the ledger stores it: its id, the account it belongs to
/// and its details.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredTransaction {
    pub id: TransactionId,
    pub account: AccountId,
    pub transaction: Transaction,
}

/// Where the next page starts: just after the last transaction of the page
/// that handed it out. Opaque, so it can only come from a page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TransactionCursor {
    posted: Date,
    id: i64,
}

/// One page of transactions, newest first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TransactionPage {
    /// Ordered by posted date, newest first, and then by id, highest first,
    /// so transactions on the same day keep one stable order.
    pub transactions: Vec<StoredTransaction>,
    /// Where the next page starts, or `None` if this page holds the last
    /// transaction.
    pub next: Option<TransactionCursor>,
}

impl Ledger {
    /// One page of transactions, newest first, with the [`Revision`] it was
    /// read at.
    ///
    /// `account` limits the page to one account; `None` lists every account.
    /// `after` is the `next` cursor of the previous page, or `None` for the
    /// first page. `page_size` is cut to between 1 and [`MAX_PAGE_SIZE`].
    ///
    /// Following `next` from the first page visits every transaction exactly
    /// once, provided the revision doesn't change in between. A view that
    /// sees it change reloads from the first page.
    pub fn list_transactions(
        &self,
        account: Option<AccountId>,
        after: Option<TransactionCursor>,
        page_size: usize,
    ) -> Result<(Revision, TransactionPage)> {
        let page_size = page_size.clamp(1, MAX_PAGE_SIZE);
        self.read_with_revision(|conn| page(conn, account, after, page_size))
    }
}

/// Stores `transactions` in `account`, in order, and returns their ids.
///
/// Composed by write use cases inside [`Ledger::write`]: it takes the write's
/// transaction, so a failure rolls back everything the write did. Fails with
/// [`Error::UnknownAccount`] if the account doesn't exist, with
/// [`Error::TransactionCurrency`] if any amount is in a currency other than
/// the account's, and with [`Error::DuplicateFingerprint`] if the account
/// already has a transaction with the same fingerprint, or two of
/// `transactions` share one.
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "the import use case (SLI-245) will call it")
)]
pub(crate) fn insert_transactions(
    tx: &rusqlite::Transaction<'_>,
    account: AccountId,
    transactions: &[Transaction],
) -> Result<Vec<TransactionId>> {
    let currency = account_currency(tx, account)?;
    if let Some(wrong) = transactions
        .iter()
        .find(|t| t.amount.currency() != currency)
    {
        return Err(Error::TransactionCurrency {
            account: currency,
            transaction: wrong.amount.currency(),
        });
    }
    let mut insert = tx.prepare_cached(
        "INSERT INTO transactions
             (account_id, posted, amount_minor, payee, memo, fingerprint, bank_transaction_id)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
    )?;
    let mut ids = Vec::with_capacity(transactions.len());
    for transaction in transactions {
        insert
            .execute(params![
                account.0,
                transaction.posted.to_iso_string(),
                transaction.amount.minor(),
                transaction.payee,
                transaction.memo,
                transaction.fingerprint.as_str(),
                transaction.bank_transaction_id,
            ])
            .map_err(|error| duplicate_fingerprint(error, transaction))?;
        ids.push(TransactionId(tx.last_insert_rowid()));
    }
    Ok(ids)
}

/// The currency of `account`, or [`Error::UnknownAccount`].
fn account_currency(conn: &Connection, account: AccountId) -> Result<Currency> {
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

/// Turns a unique-constraint failure into [`Error::DuplicateFingerprint`].
/// The fingerprint index is the only unique constraint an insert can break:
/// ids come from SQLite.
fn duplicate_fingerprint(error: rusqlite::Error, transaction: &Transaction) -> Error {
    match &error {
        rusqlite::Error::SqliteFailure(failure, _)
            if failure.extended_code == rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE =>
        {
            Error::DuplicateFingerprint {
                fingerprint: transaction.fingerprint.as_str().to_owned(),
            }
        }
        _ => error.into(),
    }
}

/// Reads one page. Asks for one row more than the page holds, to learn
/// whether another page follows without a second query.
fn page(
    conn: &Connection,
    account: Option<AccountId>,
    after: Option<TransactionCursor>,
    page_size: usize,
) -> Result<TransactionPage> {
    let (sql, values) = page_query(account, after, page_size);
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

/// The SQL for one page and its parameters. Only the filters that apply are
/// written into the query, so SQLite can walk `transactions_account_posted`
/// or `transactions_posted` in order and stop after the page: a page never
/// scans or sorts the whole table.
fn page_query(
    account: Option<AccountId>,
    after: Option<TransactionCursor>,
    page_size: usize,
) -> (String, Vec<rusqlite::types::Value>) {
    use rusqlite::types::Value;

    let mut filters = Vec::new();
    let mut values = Vec::new();
    if let Some(account) = account {
        values.push(Value::Integer(account.0));
        filters.push(format!("t.account_id = ?{}", values.len()));
    }
    if let Some(after) = after {
        values.push(Value::Text(after.posted.to_iso_string()));
        values.push(Value::Integer(after.id));
        filters.push(format!(
            "(t.posted, t.id) < (?{}, ?{})",
            values.len() - 1,
            values.len()
        ));
    }
    let filter = if filters.is_empty() {
        String::new()
    } else {
        format!("WHERE {}", filters.join(" AND "))
    };
    let limit = i64::try_from(page_size + 1).expect("page size is at most MAX_PAGE_SIZE");
    values.push(Value::Integer(limit));
    // CROSS JOIN keeps `transactions` as the outer loop, so the walk follows
    // its index order and the LIMIT stops it early.
    let sql = format!(
        "SELECT t.id, t.account_id, t.posted, t.amount_minor, a.currency,
                t.payee, t.memo, t.fingerprint, t.bank_transaction_id
         FROM transactions AS t
         CROSS JOIN accounts AS a ON a.id = t.account_id
         {filter}
         ORDER BY t.posted DESC, t.id DESC
         LIMIT ?{}",
        values.len()
    );
    (sql, values)
}

/// Decodes one row of a page. A stored value that no longer makes a valid
/// transaction is reported as a conversion error on its column rather than
/// skipped.
fn stored_transaction(row: &Row<'_>) -> rusqlite::Result<StoredTransaction> {
    let invalid = |column: usize, error: Box<dyn std::error::Error + Send + Sync>| {
        rusqlite::Error::FromSqlConversionFailure(column, Type::Text, error)
    };
    let posted: String = row.get(2)?;
    let posted = Date::from_iso(&posted).map_err(|e| invalid(2, e.into()))?;
    let currency: String = row.get(4)?;
    let currency = Currency::new(&currency).map_err(|e| invalid(4, e.into()))?;
    Ok(StoredTransaction {
        id: TransactionId(row.get(0)?),
        account: AccountId(row.get(1)?),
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
    use std::time::{Duration, Instant};

    use stacktite_core::{Account, AccountKind};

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
        // Spreads `n` over real days: 28 days a month, 12 months a year.
        let year = u16::try_from(2000 + n / (28 * 12)).unwrap();
        let month = u8::try_from(n / 28 % 12 + 1).unwrap();
        let day = u8::try_from(n % 28 + 1).unwrap();
        Date::new(year, month, day).unwrap()
    }

    fn insert(ledger: &Ledger, account: AccountId, rows: &[Transaction]) -> Vec<TransactionId> {
        ledger
            .write(|tx| insert_transactions(tx, account, rows))
            .unwrap()
    }

    /// Follows `next` from the first page to the last.
    fn every_page(
        ledger: &Ledger,
        account: Option<AccountId>,
        page_size: usize,
    ) -> Vec<StoredTransaction> {
        let mut all = Vec::new();
        let mut after = None;
        loop {
            let (_, page) = ledger.list_transactions(account, after, page_size).unwrap();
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

            let (_, page) = ledger.list_transactions(None, None, 10).unwrap();
            assert_eq!(
                page,
                TransactionPage {
                    transactions: vec![StoredTransaction {
                        id: ids[0],
                        account,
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

        let result = ledger.write(|tx| insert_transactions(tx, account, &rows));

        assert!(
            matches!(
                result,
                Err(Error::TransactionCurrency { account, transaction })
                    if account == currency("GBP") && transaction == currency("EUR")
            ),
            "{result:?}"
        );
        assert!(every_page(&ledger, None, 10).is_empty());
    }

    #[test]
    fn refuses_an_account_that_does_not_exist() {
        let ledger = Ledger::open_in_memory().unwrap();
        let missing = AccountId(42);
        let result = ledger
            .write(|tx| insert_transactions(tx, missing, &[transaction(day(1), 1, "GBP", "a")]));
        assert!(
            matches!(result, Err(Error::UnknownAccount(id)) if id == missing),
            "{result:?}"
        );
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

        // Through the helper: a typed error, and the whole write rolls back.
        let result = ledger.write(|tx| {
            insert_transactions(
                tx,
                everyday,
                &[
                    transaction(day(2), -100, "GBP", "new"),
                    transaction(day(3), -999, "GBP", "same"),
                ],
            )
        });
        assert!(
            matches!(&result, Err(Error::DuplicateFingerprint { fingerprint }) if fingerprint == "same"),
            "{result:?}"
        );

        // Straight to SQL: the unique index refuses it on its own.
        let raw = ledger.write(|tx| {
            Ok(tx.execute(
                "INSERT INTO transactions (account_id, posted, amount_minor, payee, fingerprint)
                 VALUES (?1, '2026-01-01', 1, '', 'same')",
                [everyday.0],
            )?)
        });
        assert!(matches!(raw, Err(Error::Sqlite(_))), "{raw:?}");

        // The same fingerprint in another account is a different transaction.
        insert(
            &ledger,
            savings,
            &[transaction(day(1), -450, "GBP", "same")],
        );
        assert_eq!(every_page(&ledger, Some(everyday), 10).len(), 1);
        assert_eq!(every_page(&ledger, Some(savings), 10).len(), 1);
    }

    #[test]
    fn refuses_two_transactions_with_one_fingerprint_in_the_same_insert() {
        let ledger = Ledger::open_in_memory().unwrap();
        let account = create_account(&ledger, "Everyday", "GBP");
        let result = ledger.write(|tx| {
            insert_transactions(
                tx,
                account,
                &[
                    transaction(day(1), -1, "GBP", "twice"),
                    transaction(day(1), -1, "GBP", "twice"),
                ],
            )
        });
        assert!(
            matches!(result, Err(Error::DuplicateFingerprint { .. })),
            "{result:?}"
        );
        assert!(every_page(&ledger, None, 10).is_empty());
    }

    #[test]
    fn the_database_refuses_malformed_rows() {
        let ledger = Ledger::open_in_memory().unwrap();
        let id = create_account(&ledger, "Everyday", "GBP").0;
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
        assert!(every_page(&ledger, None, 10).is_empty());
    }

    #[test]
    fn pages_return_every_row_once_newest_first_in_a_stable_order() {
        let ledger = Ledger::open_in_memory().unwrap();
        let everyday = create_account(&ledger, "Everyday", "GBP");
        let savings = create_account(&ledger, "Savings", "GBP");
        // Inserted out of date order, several on each day, split across two
        // accounts and two writes.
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
            let all = every_page(&ledger, None, page_size);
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

            let one = every_page(&ledger, Some(savings), page_size);
            assert_eq!(one.len(), 120);
            assert!(one.iter().all(|s| s.account == savings));
            let filtered: Vec<_> = all.into_iter().filter(|s| s.account == savings).collect();
            assert_eq!(one, filtered, "page size {page_size}");
        }

        // Same request, same order.
        assert_eq!(every_page(&ledger, None, 9), every_page(&ledger, None, 9));
    }

    #[test]
    fn an_empty_ledger_has_one_empty_page() {
        let ledger = Ledger::open_in_memory().unwrap();
        let (_, page) = ledger.list_transactions(None, None, 50).unwrap();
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

        let (_, page) = ledger.list_transactions(None, None, 0).unwrap();
        assert_eq!(page.transactions.len(), 1);
        assert!(page.next.is_some());

        let (_, page) = ledger.list_transactions(None, None, usize::MAX).unwrap();
        assert_eq!(page.transactions.len(), MAX_PAGE_SIZE);
        assert!(page.next.is_some());
    }

    #[test]
    fn a_page_returns_the_revision_it_read_at() {
        let file = TempLedger::new();
        for ledger in [file.ledger.clone(), Ledger::open_in_memory().unwrap()] {
            let account = create_account(&ledger, "Everyday", "GBP");
            let (revision, _) = ledger.list_transactions(None, None, 10).unwrap();
            assert_eq!(revision, ledger.revision().unwrap());

            insert(&ledger, account, &[transaction(day(1), 1, "GBP", "a")]);

            assert_ne!(revision, ledger.revision().unwrap());
            let (after, page) = ledger.list_transactions(None, None, 10).unwrap();
            assert_eq!(after, ledger.revision().unwrap());
            assert_eq!(page.transactions.len(), 1);
        }
    }

    #[test]
    fn a_page_of_a_large_ledger_uses_an_index_and_loads_quickly() {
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

        let (_, first) = ledger.list_transactions(None, None, 100).unwrap();
        let deep = first.next;
        for account in [None, Some(accounts[1])] {
            for after in [None, deep] {
                let (sql, values) = page_query(account, after, 100);
                let plan: Vec<String> = ledger
                    .read(|conn| {
                        let mut statement = conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}"))?;
                        let rows = statement
                            .query_map(rusqlite::params_from_iter(&values), |row| row.get(3))?;
                        Ok(rows.collect::<rusqlite::Result<_>>()?)
                    })
                    .unwrap();
                let index = match account {
                    Some(_) => "INDEX transactions_account_posted",
                    None => "INDEX transactions_posted",
                };
                assert!(
                    plan.iter().any(|step| step.contains(index)),
                    "{account:?} {after:?}: {plan:?}"
                );
                assert!(
                    !plan.iter().any(|step| step.contains("TEMP B-TREE")),
                    "{account:?} {after:?} sorts: {plan:?}"
                );

                let started = Instant::now();
                let (_, page) = ledger.list_transactions(account, after, 100).unwrap();
                let took = started.elapsed();
                assert_eq!(page.transactions.len(), 100);
                // Generous, so a busy machine doesn't fail it; the plan above
                // is the real guarantee.
                assert!(took < Duration::from_millis(250), "took {took:?}");
            }
        }
    }

    #[test]
    fn a_stored_value_that_no_longer_decodes_is_reported_not_skipped() {
        let ledger = Ledger::open_in_memory().unwrap();
        let account = create_account(&ledger, "Everyday", "GBP");
        insert(&ledger, account, &[transaction(day(1), 1, "GBP", "a")]);
        ledger
            .write(|tx| Ok(tx.execute("UPDATE transactions SET posted = '2026-02-30'", [])?))
            .unwrap();

        let result = ledger.list_transactions(None, None, 10);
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
