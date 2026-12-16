//! Transactions: storing them and reading them back a page at a time.
//!
//! The `transactions` table belongs to this module. Its rows are only read
//! and written here: written by [`insert_transactions`], which a write use
//! case composes inside [`Ledger::write`], and read by
//! [`Ledger::list_transactions`].
//!
//! Pages are keyset-paginated on `(posted, id)`, newest first, so every row
//! appears exactly once while nothing is added. A page after a cursor seeks
//! to the cursor's day through an index instead of walking past the rows
//! before it. The seek uses the date only: the id is checked row by row, so a
//! deep page costs about as much as the first plus the number of transactions
//! on the cursor's own day, which is small in a real ledger. Each page comes
//! with the [`Revision`] it was read at; a view reloads from the top when
//! that revision goes stale.

use rusqlite::types::Type;
use rusqlite::{Connection, OptionalExtension, Row, params};
use stacktite_core::{Currency, Date, Fingerprint, Money, Transaction};

use crate::{AccountId, CategoryId, Error, ImportId, Ledger, Result, Revision};

/// The most transactions one page holds. Larger requests are cut to this, so
/// a single read stays short.
pub const MAX_PAGE_SIZE: usize = 500;

/// The ledger's id for a transaction. Ids are only ever handed out by the
/// ledger, so one always names a transaction that was stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TransactionId(pub(crate) i64);

/// Prints the bare number, so error messages read "transaction 41", not
/// "TransactionId(41)".
impl std::fmt::Display for TransactionId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

/// A transaction as the ledger stores it: its id, the account it belongs to,
/// its category and its details.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredTransaction {
    pub id: TransactionId,
    pub account: AccountId,
    /// The category it is in, or `None` while it is uncategorised. Set with
    /// [`Ledger::set_transaction_category`]; a new transaction has none.
    pub category: Option<CategoryId>,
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
    /// An `account` that doesn't exist gives one empty page, not an error: a
    /// view may still show an account that another process has removed, and
    /// it should empty and reload. Writes are stricter:
    /// `insert_transactions` fails with [`Error::UnknownAccount`].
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

/// Stores `transactions` in `account` and returns their ids, in the same order.
///
/// All or nothing: either every transaction is stored or none is, whatever
/// the caller does with the error. The inserts run inside a savepoint that is
/// rolled back on failure, so a caller that handles the error and returns
/// `Ok` from [`Ledger::write`] still commits nothing from this call. What the
/// same write stored before the call is kept, unless SQLite abandons the whole
/// write itself, as it can when the disk is full: then the write commits
/// nothing at all.
///
/// The order of the slice is the order the transactions take within a day,
/// oldest first. The ledger lists a day's transactions newest first, by id, so
/// callers insert a day's transactions oldest first: an import uses the
/// oldest-first view of its statement.
///
/// `import` is the import that adds the transactions, if one does; each
/// stored row points back at it.
///
/// Composed by write use cases inside [`Ledger::write`], so it takes the
/// write's transaction. It can fail with:
///
/// - [`Error::UnknownAccount`] if the account doesn't exist. Reading is more
///   lenient: [`Ledger::list_transactions`] gives an empty page for an
///   unknown account.
/// - [`Error::TransactionCurrency`] if any amount is in a currency other than
///   the account's. It names the first such transaction by its index in
///   `transactions`.
/// - [`Error::EmptyFingerprint`] if any fingerprint is empty.
/// - [`Error::DuplicateFingerprint`] if the account already has a transaction
///   with the same fingerprint, or two of `transactions` share one. It names
///   the transaction whose insert failed by its index in `transactions`: the
///   later one of two that share a fingerprint.
/// - [`Error::Sqlite`] for any other database failure.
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

    // A savepoint is what makes this call all or nothing. `Transaction::savepoint`
    // needs `&mut`, which a composed helper doesn't have, so the statements are
    // issued directly. Savepoints nest, so the caller may have its own.
    tx.execute_batch("SAVEPOINT insert_transactions")?;
    match insert_rows(tx, account, import, transactions) {
        Ok(ids) => {
            tx.execute_batch("RELEASE insert_transactions")?;
            Ok(ids)
        }
        Err(error) => {
            // ROLLBACK TO leaves the savepoint open, so it is released too.
            match tx.execute_batch("ROLLBACK TO insert_transactions; RELEASE insert_transactions") {
                Ok(()) => Err(error),
                // Some failures, such as a full disk, make SQLite roll back
                // the whole write itself, savepoint included. Nothing is left
                // to undo, and the insert's error is the one that explains it.
                Err(_) if tx.is_autocommit() => Err(error),
                Err(undo) => Err(undo.into()),
            }
        }
    }
}

/// Inserts the rows one by one. Undoing a partial insert is up to the caller.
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

/// The currency of `account`, or [`Error::UnknownAccount`].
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

/// Turns a failure of the fingerprint index into
/// [`Error::DuplicateFingerprint`] for the transaction at `index`. Any other
/// failure, including a different unique constraint, stays [`Error::Sqlite`].
///
/// SQLite names the columns of a unique constraint that failed
/// ("UNIQUE constraint failed: transactions.account_id,
/// transactions.fingerprint"), so the message identifies the index without
/// another query.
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
/// scans or sorts the whole table. After a cursor the walk starts with a
/// seek on `posted`; the `id` half of the cursor is only checked on the rows
/// of the cursor's own day.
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
                t.payee, t.memo, t.fingerprint, t.bank_transaction_id, t.category_id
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
        category: row.get::<_, Option<i64>>(9)?.map(CategoryId),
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
        // Spreads `n` over real days: 28 days a month, 12 months a year.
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
                        category: None,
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
        assert!(every_page(&ledger, None, 10).is_empty());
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
                .list_transactions(Some(AccountId(42)), None, 10)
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

        // Through the helper: a typed error, and the whole write rolls back.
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

        // Straight to SQL: the unique index refuses it on its own.
        let raw = ledger.write(|tx| {
            Ok(tx.execute(
                "INSERT INTO transactions (account_id, posted, amount_minor, payee, fingerprint)
                 VALUES (?1, '2026-01-01', 1, '', 'same')",
                [everyday.0],
            )?)
        });
        assert!(matches!(raw, Err(Error::Sqlite(_))), "{raw:?}");

        // A well-formed raw row with a new fingerprint is accepted.
        let fresh = ledger.write(|tx| {
            Ok(tx.execute(
                "INSERT INTO transactions (account_id, posted, amount_minor, payee, fingerprint)
                 VALUES (?1, '2026-01-01', 1, '', 'fresh')",
                [everyday.0],
            )?)
        });
        assert!(matches!(fresh, Ok(1)), "{fresh:?}");

        // The same fingerprint in another account is a different transaction.
        insert(
            &ledger,
            savings,
            &[transaction(day(1), -450, "GBP", "same")],
        );
        assert_eq!(every_page(&ledger, Some(everyday), 10).len(), 2);
        assert_eq!(every_page(&ledger, Some(savings), 10).len(), 1);
    }

    /// Runs `rows` through the helper in a write that ignores the helper's
    /// error and commits anyway, after storing `earlier` in the same write.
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
        let mut found: Vec<_> = every_page(ledger, None, 50)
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
            // Cap the database at its current size, so the inserts fill it.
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

    /// Imports `lines`, written in that order in a bank file, the way the
    /// import use case does: oldest first, through the statement's view.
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
        // Within day 1 the bank saw breakfast, then lunch, then dinner.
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

        // A page size of 2 splits day 1 across pages, so the cursor is
        // exercised inside a day as well as between days.
        let listed = |account| -> Vec<String> {
            every_page(&ledger, Some(account), 2)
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
        assert!(every_page(&ledger, None, 10).is_empty());
    }

    #[test]
    fn the_database_refuses_malformed_rows() {
        let ledger = Ledger::open_in_memory().unwrap();
        let id = create_account(&ledger, "Everyday", "GBP").0;
        // A well-formed row is accepted, so the refusals below can't come
        // from a column these inserts leave out.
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
        assert_eq!(every_page(&ledger, None, 10).len(), 1);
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

        // Day 49 of 2,500, near the oldest: pages are newest first, so
        // 98,000 of the 100,000 rows (49,000 of each account's) come before
        // this cursor. The largest id makes every row on its day count as
        // older, as a cursor from a page would.
        let deep = TransactionCursor {
            posted: day(49),
            id: i64::MAX,
        };
        for account in [None, Some(accounts[1])] {
            for after in [None, Some(deep)] {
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
                    Some(_) => "transactions_account_posted",
                    None => "transactions_posted",
                };
                let walk = plan
                    .iter()
                    .find(|step| step.contains(&format!("USING INDEX {index}")))
                    .unwrap_or_else(|| panic!("{account:?} {after:?} misses {index}: {plan:?}"));
                assert!(
                    !plan.iter().any(|step| step.contains("TEMP B-TREE")),
                    "{account:?} {after:?} sorts: {plan:?}"
                );
                // After a cursor, SQLite must seek straight to the cursor's
                // day through the index, not walk from the newest row and
                // filter. The first page of every account may be an ordered
                // scan, because it starts at the newest row anyway.
                if after.is_some() {
                    assert!(
                        walk.starts_with("SEARCH") && walk.contains("posted<"),
                        "{account:?} doesn't seek on posted after a cursor: {plan:?}"
                    );
                }

                let (_, page) = ledger.list_transactions(account, after, 100).unwrap();
                assert_eq!(page.transactions.len(), 100);
            }
        }
    }

    #[test]
    fn a_stored_value_that_no_longer_decodes_is_reported_not_skipped() {
        let ledger = Ledger::open_in_memory().unwrap();
        let account = create_account(&ledger, "Everyday", "GBP");
        insert(&ledger, account, &[transaction(day(1), 1, "GBP", "a")]);
        // The schema refuses an impossible date, so its checks are switched
        // off to plant one, standing in for a row a future bug or an older
        // build might leave behind.
        ledger
            .write(|tx| {
                Ok(tx.execute_batch(
                    "PRAGMA ignore_check_constraints = ON;
                     UPDATE transactions SET posted = '2026-02-30';
                     PRAGMA ignore_check_constraints = OFF;",
                )?)
            })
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
