//! Forward-only schema migrations, tracked in SQLite's `user_version`.
//!
//! Each entry is applied once, in order, inside its own transaction. Never edit or
//! reorder a migration that has shipped; add a new one instead.
//!
//! Several processes (the app and MCP servers) may open one database at the same
//! time. Migrating is safe because each migration runs in an IMMEDIATE
//! transaction that reads `user_version` after taking the write lock: a process
//! that lost the race waits (up to the busy timeout), then sees the new version
//! and skips the migration. A database that is already current is recognised
//! without taking any lock.
//!
//! Migrations run with foreign keys off, so a migration can rebuild a table
//! that others refer to (ADR-0004). Before each commit `PRAGMA
//! foreign_key_check` must find no broken reference, or the migration rolls
//! back; afterwards the connection's setting is put back. While a migration
//! runs, foreign key actions such as `ON DELETE CASCADE` don't fire, so a
//! migration that relies on one leaves orphans and is rolled back.

use rusqlite::{Connection, TransactionBehavior};

use crate::{Error, Result};

/// The schema, one migration per entry. Migration `n` brings the database to
/// `user_version = n + 1`.
pub(crate) const MIGRATIONS: &[&str] = &[
    // 1: accounts. `name_key` is the text that must be unique among names,
    // built in Rust because SQLite can't fold case beyond ASCII. The rule is
    // `accounts::name_key`'s (normalised, case-folded, whitespace collapsed);
    // this table was first written with `str::to_lowercase` as the key, and
    // development rows from then keep it. Kind codes are `AccountKind::code`.
    // An opening balance is in the account's own currency, in minor units,
    // on a `YYYY-MM-DD` date; it has both parts or neither.
    "CREATE TABLE accounts (
        id INTEGER PRIMARY KEY,
        name TEXT NOT NULL CHECK (name <> '' AND name = trim(name)),
        name_key TEXT NOT NULL UNIQUE,
        kind TEXT NOT NULL CHECK (kind IN ('current', 'savings', 'credit_card', 'cash')),
        currency TEXT NOT NULL CHECK (currency GLOB '[A-Z][A-Z][A-Z]'),
        opening_balance_minor INTEGER,
        opening_balance_on TEXT CHECK (
            opening_balance_on GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]'
        ),
        CHECK ((opening_balance_minor IS NULL) = (opening_balance_on IS NULL))
    ) STRICT;",
    // 2: transactions, posted only. The amount is in minor units of the
    // account's currency (money out is negative), so no currency is stored
    // here. `posted` is a `YYYY-MM-DD` date, so text order is date order.
    // Paging walks `(posted, id)` newest first: one index serves a single
    // account and another the whole ledger. The fingerprint (ADR-0003) is
    // unique within an account.
    "CREATE TABLE transactions (
        id INTEGER PRIMARY KEY,
        account_id INTEGER NOT NULL REFERENCES accounts (id),
        posted TEXT NOT NULL CHECK (
            posted GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]'
        ),
        amount_minor INTEGER NOT NULL,
        payee TEXT NOT NULL,
        memo TEXT,
        fingerprint TEXT NOT NULL CHECK (fingerprint <> ''),
        bank_transaction_id TEXT
    ) STRICT;
    CREATE UNIQUE INDEX transactions_account_fingerprint
        ON transactions (account_id, fingerprint);
    CREATE INDEX transactions_account_posted ON transactions (account_id, posted, id);
    CREATE INDEX transactions_posted ON transactions (posted, id);",
    // 3: ids are never reused, and the date and name checks are tightened.
    // AUTOINCREMENT makes SQLite remember the highest id each table has ever
    // used (in `sqlite_sequence`), so a deleted row's id is never handed out
    // again (ADR-0004). It can't be added to an existing table, so both
    // tables are rebuilt, keeping every row and id. Each is created under a
    // temporary name, filled, the old one dropped, and the new one renamed:
    // renaming the old table aside instead would make SQLite rewrite
    // `transactions`' foreign key to point at it. The runner runs migrations
    // with foreign keys off and checks them before committing.
    //
    // Dates must be real calendar dates in canonical form, from 0001-01-01
    // to 9999-12-31: `date(x)` gives NULL for an impossible date such as
    // 2026-99-99 and moves one such as 2026-02-30 to 2026-03-02, and either
    // way differs from `x`. `IS` is needed because a CHECK that evaluates to
    // NULL passes. SQLite accepts year 0000, which the lower bound refuses.
    // Names must be non-empty and must not start or end with a character
    // Rust's `str::trim` removes (Unicode White_Space). A row that breaks
    // these checks fails the migration; no row is dropped.
    "CREATE TABLE accounts_new (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        name TEXT NOT NULL CHECK (
            name <> '' AND name = trim(name, char(
                9, 10, 11, 12, 13, 32, 133, 160, 5760,
                8192, 8193, 8194, 8195, 8196, 8197, 8198, 8199, 8200, 8201, 8202,
                8232, 8233, 8239, 8287, 12288
            ))
        ),
        name_key TEXT NOT NULL UNIQUE,
        kind TEXT NOT NULL CHECK (kind IN ('current', 'savings', 'credit_card', 'cash')),
        currency TEXT NOT NULL CHECK (currency GLOB '[A-Z][A-Z][A-Z]'),
        opening_balance_minor INTEGER,
        opening_balance_on TEXT CHECK (
            opening_balance_on IS NULL
            OR (opening_balance_on IS date(opening_balance_on)
                AND opening_balance_on >= '0001-01-01')
        ),
        CHECK ((opening_balance_minor IS NULL) = (opening_balance_on IS NULL))
    ) STRICT;
    INSERT INTO accounts_new
        (id, name, name_key, kind, currency, opening_balance_minor, opening_balance_on)
        SELECT id, name, name_key, kind, currency, opening_balance_minor, opening_balance_on
        FROM accounts;
    CREATE TABLE transactions_new (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        account_id INTEGER NOT NULL REFERENCES accounts (id),
        posted TEXT NOT NULL CHECK (
            posted IS date(posted) AND posted >= '0001-01-01'
        ),
        amount_minor INTEGER NOT NULL,
        payee TEXT NOT NULL,
        memo TEXT,
        fingerprint TEXT NOT NULL CHECK (fingerprint <> ''),
        bank_transaction_id TEXT
    ) STRICT;
    INSERT INTO transactions_new
        (id, account_id, posted, amount_minor, payee, memo, fingerprint, bank_transaction_id)
        SELECT id, account_id, posted, amount_minor, payee, memo, fingerprint, bank_transaction_id
        FROM transactions;
    DROP TABLE transactions;
    DROP TABLE accounts;
    ALTER TABLE accounts_new RENAME TO accounts;
    ALTER TABLE transactions_new RENAME TO transactions;
    CREATE UNIQUE INDEX transactions_account_fingerprint
        ON transactions (account_id, fingerprint);
    CREATE INDEX transactions_account_posted ON transactions (account_id, posted, id);
    CREATE INDEX transactions_posted ON transactions (posted, id);",
    // 4: imports. One row per committed import of a statement into an
    // account: when (UTC, to the second), the file's name, and how many of
    // its lines were added and how many skipped. Its id leaves the ledger
    // (an import is what a later undo names), so it never reuses one
    // (ADR-0004). Each transaction an import adds points back at it;
    // transactions stored before this migration, or not by an import, have
    // none, and that index leaves them out.
    //
    // Matching an import looks a line up by its bank transaction id in its
    // account (ADR-0003 rule 1). Only lines from files with ids have one, so
    // that index is partial too; a lookup by `bank_transaction_id = ?` can
    // use it, because `=` never matches NULL.
    "CREATE TABLE imports (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        account_id INTEGER NOT NULL REFERENCES accounts (id),
        imported_at TEXT NOT NULL CHECK (
            imported_at GLOB
                '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]T[0-9][0-9]:[0-9][0-9]:[0-9][0-9]Z'
        ),
        file_name TEXT NOT NULL,
        added INTEGER NOT NULL CHECK (added >= 0),
        skipped INTEGER NOT NULL CHECK (skipped >= 0)
    ) STRICT;
    ALTER TABLE transactions ADD COLUMN import_id INTEGER REFERENCES imports (id);
    CREATE INDEX transactions_import ON transactions (import_id)
        WHERE import_id IS NOT NULL;
    CREATE INDEX transactions_account_bank_transaction_id
        ON transactions (account_id, bank_transaction_id)
        WHERE bank_transaction_id IS NOT NULL;",
    // 5: categories. Flat: none sits inside another. `name_key` follows
    // `accounts::name_key`, as account names do. `swatch` is the colour,
    // 1 to 8 (`Swatch`). Ids leave the ledger, so they are never reused
    // (ADR-0004); the next swatch is worked out from the highest id ever
    // used, so a new category keeps taking the next one in turn even after
    // deletions.
    //
    // The starter set is inserted here, so it reaches every database exactly
    // once and a category the user deletes stays deleted. It is inserted in
    // the order of its name keys, the order the ledger lists categories in,
    // with swatches 1 to 8 and round again, so neighbours in the list differ.
    // These keys are `name_key` of each name; a test checks that.
    //
    // A transaction has at most one category. The foreign key has no ON
    // DELETE action, so a category in use can't be deleted; the ledger
    // checks first to say how many transactions use it. The index is
    // partial because most transactions start uncategorised.
    "CREATE TABLE categories (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        name TEXT NOT NULL CHECK (
            name <> '' AND name = trim(name, char(
                9, 10, 11, 12, 13, 32, 133, 160, 5760,
                8192, 8193, 8194, 8195, 8196, 8197, 8198, 8199, 8200, 8201, 8202,
                8232, 8233, 8239, 8287, 12288
            ))
        ),
        name_key TEXT NOT NULL UNIQUE,
        swatch INTEGER NOT NULL CHECK (swatch BETWEEN 1 AND 8)
    ) STRICT;
    INSERT INTO categories (name, name_key, swatch) VALUES
        ('Bills', 'bills', 1),
        ('Eating out', 'eating out', 2),
        ('Entertainment', 'entertainment', 3),
        ('Groceries', 'groceries', 4),
        ('Income', 'income', 5),
        ('Other', 'other', 6),
        ('Rent or mortgage', 'rent or mortgage', 7),
        ('Shopping', 'shopping', 8),
        ('Transfers', 'transfers', 1),
        ('Transport', 'transport', 2);
    ALTER TABLE transactions ADD COLUMN category_id INTEGER REFERENCES categories (id);
    CREATE INDEX transactions_category ON transactions (category_id)
        WHERE category_id IS NOT NULL;",
    // 6: CSV mappings. At most one per account: the `CsvMapping` the last
    // CSV import into it was read with, saved in the same write as that
    // import, so the next one starts from it. Columns count from 0. The
    // codes are `csv_mappings`' own. The amount is one signed column or a
    // money-in and a money-out column, never both and never one column
    // twice; a pending marker has its column and its value or neither. The
    // account's id is the key and no id of this table leaves the ledger.
    // The foreign key has no ON DELETE action, so whatever deletes an
    // account must delete its mapping first.
    "CREATE TABLE csv_mappings (
        account_id INTEGER PRIMARY KEY REFERENCES accounts (id),
        delimiter TEXT NOT NULL CHECK (delimiter IN ('comma', 'semicolon', 'tab')),
        header_rows INTEGER NOT NULL CHECK (header_rows >= 0),
        date_column INTEGER NOT NULL CHECK (date_column >= 0),
        date_order TEXT NOT NULL CHECK (
            date_order IN ('day_month_year', 'month_day_year', 'year_month_day')
        ),
        amount_column INTEGER CHECK (amount_column >= 0),
        money_in_column INTEGER CHECK (money_in_column >= 0),
        money_out_column INTEGER CHECK (money_out_column >= 0),
        money_out TEXT NOT NULL CHECK (money_out IN ('negative', 'positive')),
        decimal_separator TEXT NOT NULL CHECK (decimal_separator IN ('point', 'comma')),
        payee_column INTEGER NOT NULL CHECK (payee_column >= 0),
        memo_column INTEGER CHECK (memo_column >= 0),
        pending_column INTEGER CHECK (pending_column >= 0),
        pending_value TEXT,
        transaction_id_column INTEGER CHECK (transaction_id_column >= 0),
        CHECK (
            (amount_column IS NOT NULL
                AND money_in_column IS NULL AND money_out_column IS NULL)
            OR (amount_column IS NULL
                AND money_in_column IS NOT NULL AND money_out_column IS NOT NULL
                AND money_in_column <> money_out_column)
        ),
        CHECK ((pending_column IS NULL) = (pending_value IS NULL))
    ) STRICT;",
];

pub(crate) fn user_version(conn: &Connection) -> Result<usize> {
    let version: i64 = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
    // SQLite stores user_version as a 32-bit signed int; ours never goes negative.
    Ok(usize::try_from(version).unwrap_or(0))
}

/// Brings the database up to `migrations.len()`, applying each missing migration
/// in its own transaction, so a failure leaves `user_version` at the last good
/// one.
///
/// Safe when other connections or processes migrate the same database
/// concurrently: whether to run a migration is decided from a version read under
/// the write lock, so no migration runs twice. Refuses a database from a newer
/// build with [`Error::SchemaTooNew`]. The connection's busy timeout should be set
/// first, as it bounds the wait for another migrator.
///
/// Each migration runs with foreign keys off and must leave no broken
/// reference, or it rolls back. The connection's `foreign_keys` setting is the
/// same afterwards as before, whether migrating succeeded or failed.
pub(crate) fn migrate(conn: &mut Connection, migrations: &[&str]) -> Result<()> {
    migrate_after_unlocked_read(conn, migrations, || {})
}

/// [`migrate`], running `after_unlocked_read` between the unlocked version check
/// and taking the write lock, which is the window another process can migrate in.
/// Tests use it to make that race happen on purpose.
fn migrate_after_unlocked_read(
    conn: &mut Connection,
    migrations: &[&str],
    after_unlocked_read: impl FnOnce(),
) -> Result<()> {
    // Fast path: a database that is already current is the usual case, and
    // checking it takes no lock, so an ordinary open never waits on another
    // process's write. It only decides to skip or refuse; it never decides to
    // migrate. Versions only move forward, so a version that is already too
    // new can be refused without the lock too.
    let current = user_version(conn)?;
    if current > migrations.len() {
        return Err(Error::SchemaTooNew {
            found: current,
            supported: migrations.len(),
        });
    }
    if current == migrations.len() {
        return Ok(());
    }
    after_unlocked_read();
    // A migration may rebuild a table that others refer to, which needs foreign
    // keys off, and the setting can't change inside a transaction. So they are
    // off for every migration, checked before each commit, and put back as
    // they were afterwards, on success and on error alike.
    let foreign_keys_were_on: bool =
        conn.pragma_query_value(None, "foreign_keys", |row| row.get(0))?;
    if foreign_keys_were_on {
        conn.pragma_update(None, "foreign_keys", false)?;
    }
    let result = apply_pending(conn, migrations);
    if foreign_keys_were_on {
        let restored = conn.pragma_update(None, "foreign_keys", true);
        result?;
        restored?;
        return Ok(());
    }
    result
}

/// Applies every missing migration, each in its own IMMEDIATE transaction, and
/// refuses to commit one that leaves a foreign key violation. The connection's
/// foreign keys must already be off.
fn apply_pending(conn: &mut Connection, migrations: &[&str]) -> Result<()> {
    loop {
        // IMMEDIATE takes the write lock before the version is read, so the
        // version cannot change under us, and the busy timeout covers the wait.
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current = user_version(&tx)?;
        if current > migrations.len() {
            return Err(Error::SchemaTooNew {
                found: current,
                supported: migrations.len(),
            });
        }
        let Some(sql) = migrations.get(current) else {
            return Ok(());
        };
        tx.execute_batch(sql)?;
        refuse_foreign_key_violations(&tx)?;
        let version = i64::try_from(current + 1).expect("migration count fits in i64");
        tx.pragma_update(None, "user_version", version)?;
        tx.commit()?;
    }
}

/// Fails if any row refers to a row that does not exist, so the migration that
/// caused it rolls back instead of committing a broken database.
fn refuse_foreign_key_violations(conn: &Connection) -> Result<()> {
    let mut check = conn.prepare("PRAGMA foreign_key_check")?;
    let mut rows = check.query([])?;
    if let Some(row) = rows.next()? {
        let table: String = row.get(0)?;
        let parent: String = row.get(2)?;
        return Err(rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CONSTRAINT_FOREIGNKEY),
            Some(format!(
                "the migration left a row in {table} that refers to a missing row in {parent}"
            )),
        )
        .into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &[&str] = &[
        "CREATE TABLE a (id INTEGER PRIMARY KEY);",
        "CREATE TABLE b (id INTEGER PRIMARY KEY);",
    ];

    #[test]
    fn applies_pending_migrations_in_order() {
        let mut conn = Connection::open_in_memory().unwrap();
        migrate(&mut conn, &SAMPLE[..1]).unwrap();
        assert_eq!(user_version(&conn).unwrap(), 1);

        migrate(&mut conn, SAMPLE).unwrap();
        assert_eq!(user_version(&conn).unwrap(), 2);
        conn.execute("INSERT INTO b DEFAULT VALUES", []).unwrap();
    }

    #[test]
    fn rerunning_is_a_no_op() {
        let mut conn = Connection::open_in_memory().unwrap();
        migrate(&mut conn, SAMPLE).unwrap();
        migrate(&mut conn, SAMPLE).unwrap();
        assert_eq!(user_version(&conn).unwrap(), 2);
    }

    #[test]
    fn failed_migration_leaves_version_unchanged() {
        let mut conn = Connection::open_in_memory().unwrap();
        let broken = &[SAMPLE[0], "CREATE TABLE b (; nonsense"];
        assert!(migrate(&mut conn, broken).is_err());
        assert_eq!(user_version(&conn).unwrap(), 1);
    }

    #[test]
    fn refuses_a_database_from_a_newer_build() {
        let mut conn = Connection::open_in_memory().unwrap();
        migrate(&mut conn, SAMPLE).unwrap();
        let err = migrate(&mut conn, &SAMPLE[..1]).unwrap_err();
        assert!(matches!(
            err,
            Error::SchemaTooNew {
                found: 2,
                supported: 1
            }
        ));
    }

    #[test]
    fn skips_a_migration_another_connection_applied_after_the_version_was_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("stacktite.db");
        let mut loser = Connection::open(&path).unwrap();
        let mut winner = Connection::open(&path).unwrap();

        migrate_after_unlocked_read(&mut loser, SAMPLE, || {
            migrate(&mut winner, SAMPLE).unwrap();
        })
        .unwrap();

        assert_eq!(user_version(&loser).unwrap(), 2);
        loser.execute("INSERT INTO a DEFAULT VALUES", []).unwrap();
        loser.execute("INSERT INTO b DEFAULT VALUES", []).unwrap();
    }

    #[test]
    fn refuses_a_newer_database_found_after_the_unlocked_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("stacktite.db");
        let mut loser = Connection::open(&path).unwrap();
        let mut newer = Connection::open(&path).unwrap();

        let err = migrate_after_unlocked_read(&mut loser, &SAMPLE[..1], || {
            migrate(&mut newer, SAMPLE).unwrap();
        })
        .unwrap_err();
        assert!(matches!(
            err,
            Error::SchemaTooNew {
                found: 2,
                supported: 1
            }
        ));
    }

    #[test]
    fn two_connections_migrating_one_new_database_at_once_both_succeed() {
        use std::sync::Barrier;
        use std::thread;
        use std::time::Duration;

        for _ in 0..100 {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("stacktite.db");
            // Switch to WAL up front so only the migration is racing.
            let setup = Connection::open(&path).unwrap();
            let _: String = setup
                .pragma_update_and_check(None, "journal_mode", "WAL", |row| row.get(0))
                .unwrap();
            let barrier = Barrier::new(2);
            thread::scope(|scope| {
                let migrations: Vec<_> = (0..2)
                    .map(|_| {
                        scope.spawn(|| {
                            let mut conn = Connection::open(&path).unwrap();
                            conn.busy_timeout(Duration::from_secs(5)).unwrap();
                            barrier.wait();
                            migrate(&mut conn, MIGRATIONS).unwrap();
                            user_version(&conn).unwrap()
                        })
                    })
                    .collect();
                for migration in migrations {
                    assert_eq!(migration.join().unwrap(), MIGRATIONS.len());
                }
            });
        }
    }

    #[test]
    fn opening_one_new_database_from_two_threads_always_succeeds() {
        use std::sync::Barrier;
        use std::thread;

        for _ in 0..100 {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("stacktite.db");
            let barrier = Barrier::new(2);
            thread::scope(|scope| {
                let opens: Vec<_> = (0..2)
                    .map(|_| {
                        scope.spawn(|| {
                            barrier.wait();
                            crate::Ledger::open(&path)
                        })
                    })
                    .collect();
                for open in opens {
                    let ledger = open.join().unwrap().unwrap();
                    assert_eq!(ledger.schema_version().unwrap(), MIGRATIONS.len());
                }
            });
        }
    }

    type AccountRow = (
        i64,
        String,
        String,
        String,
        String,
        Option<i64>,
        Option<String>,
    );
    type TransactionRow = (
        i64,
        i64,
        String,
        i64,
        String,
        Option<String>,
        String,
        Option<String>,
    );

    fn current_ledger() -> Connection {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "foreign_keys", "ON").unwrap();
        migrate(&mut conn, MIGRATIONS).unwrap();
        conn
    }

    fn foreign_keys_on(conn: &Connection) -> bool {
        conn.pragma_query_value(None, "foreign_keys", |row| row.get(0))
            .unwrap()
    }

    fn insert_account(conn: &Connection, id: i64, name: &str) -> rusqlite::Result<usize> {
        conn.execute(
            "INSERT INTO accounts (id, name, name_key, kind, currency) \
             VALUES (?1, ?2, ?2, 'cash', 'GBP')",
            rusqlite::params![id, name],
        )
    }

    fn insert_transaction(
        conn: &Connection,
        account_id: i64,
        posted: &str,
        fingerprint: &str,
    ) -> rusqlite::Result<usize> {
        conn.execute(
            "INSERT INTO transactions (account_id, posted, amount_minor, payee, fingerprint) \
             VALUES (?1, ?2, -100, 'shop', ?3)",
            rusqlite::params![account_id, posted, fingerprint],
        )
    }

    fn accounts(conn: &Connection) -> Vec<AccountRow> {
        let mut stmt = conn
            .prepare(
                "SELECT id, name, name_key, kind, currency, opening_balance_minor, \
                 opening_balance_on FROM accounts ORDER BY id",
            )
            .unwrap();
        stmt.query_map([], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
                row.get(6)?,
            ))
        })
        .unwrap()
        .map(|row| row.unwrap())
        .collect()
    }

    fn transactions(conn: &Connection) -> Vec<TransactionRow> {
        let mut stmt = conn
            .prepare(
                "SELECT id, account_id, posted, amount_minor, payee, memo, fingerprint, \
                 bank_transaction_id FROM transactions ORDER BY id",
            )
            .unwrap();
        stmt.query_map([], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
                row.get(6)?,
                row.get(7)?,
            ))
        })
        .unwrap()
        .map(|row| row.unwrap())
        .collect()
    }

    /// A schema version 2 database with gaps in its ids.
    fn version_two_ledger() -> Connection {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "foreign_keys", "ON").unwrap();
        migrate(&mut conn, &MIGRATIONS[..2]).unwrap();
        conn.execute_batch(
            "INSERT INTO accounts VALUES
                (2, 'Current', 'current', 'current', 'GBP', 12345, '2025-12-31'),
                (5, 'Cash', 'cash', 'cash', 'GBP', NULL, NULL),
                (9, 'Card', 'card', 'credit_card', 'EUR', -500, '0001-01-01');
             INSERT INTO transactions VALUES
                (3, 2, '2026-01-02', -450, 'Costa', 'flat white', 'fp-1', 'BANK-1'),
                (4, 2, '2026-01-03', 1000, 'Pay', NULL, 'fp-2', NULL),
                (11, 9, '9999-12-31', -1, 'Shop', NULL, 'fp-1', NULL);",
        )
        .unwrap();
        conn
    }

    #[test]
    fn an_account_id_is_not_reused_after_the_highest_account_is_deleted() {
        let conn = current_ledger();
        insert_account(&conn, 1, "a").unwrap();
        conn.execute(
            "INSERT INTO accounts (name, name_key, kind, currency) \
             VALUES ('b', 'b', 'cash', 'GBP')",
            [],
        )
        .unwrap();
        let highest = conn.last_insert_rowid();
        conn.execute("DELETE FROM accounts WHERE id = ?1", [highest])
            .unwrap();
        conn.execute(
            "INSERT INTO accounts (name, name_key, kind, currency) \
             VALUES ('c', 'c', 'cash', 'GBP')",
            [],
        )
        .unwrap();
        assert!(conn.last_insert_rowid() > highest);
    }

    #[test]
    fn a_transaction_id_is_not_reused_after_the_highest_transaction_is_deleted() {
        let conn = current_ledger();
        insert_account(&conn, 1, "a").unwrap();
        insert_transaction(&conn, 1, "2026-01-01", "x").unwrap();
        insert_transaction(&conn, 1, "2026-01-01", "y").unwrap();
        let highest = conn.last_insert_rowid();
        conn.execute("DELETE FROM transactions WHERE id = ?1", [highest])
            .unwrap();
        insert_transaction(&conn, 1, "2026-01-01", "z").unwrap();
        assert!(conn.last_insert_rowid() > highest);
    }

    #[test]
    fn migrating_a_version_two_database_keeps_every_row_and_id() {
        let mut conn = version_two_ledger();
        let accounts_before = accounts(&conn);
        let transactions_before = transactions(&conn);
        assert_eq!(accounts_before.len(), 3);
        assert_eq!(transactions_before.len(), 3);

        migrate(&mut conn, MIGRATIONS).unwrap();

        assert_eq!(user_version(&conn).unwrap(), MIGRATIONS.len());
        assert_eq!(accounts(&conn), accounts_before);
        assert_eq!(transactions(&conn), transactions_before);
        assert!(foreign_keys_on(&conn));

        let indexes: Vec<(String, bool)> = conn
            .prepare(
                "SELECT name, \"unique\" FROM pragma_index_list('transactions') \
                 WHERE origin = 'c' ORDER BY name",
            )
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .map(|row| row.unwrap())
            .collect();
        assert_eq!(
            indexes,
            [
                ("transactions_account_bank_transaction_id".to_owned(), false),
                ("transactions_account_fingerprint".to_owned(), true),
                ("transactions_account_posted".to_owned(), false),
                ("transactions_category".to_owned(), false),
                ("transactions_import".to_owned(), false),
                ("transactions_posted".to_owned(), false),
            ]
        );

        // The copied rows carry each table's highest id into its sequence, so
        // deleting the highest rows doesn't free their ids, in either table.
        conn.execute_batch(
            "DELETE FROM transactions WHERE id = 11;
             DELETE FROM accounts WHERE id = 9;",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO accounts (name, name_key, kind, currency) \
             VALUES ('n', 'n', 'cash', 'GBP')",
            [],
        )
        .unwrap();
        assert_eq!(conn.last_insert_rowid(), 10);
        insert_transaction(&conn, 2, "2026-02-01", "new").unwrap();
        assert_eq!(conn.last_insert_rowid(), 12);
    }

    #[test]
    fn rebuilding_the_tables_leaves_the_foreign_key_pointing_at_accounts() {
        let mut conn = version_two_ledger();
        migrate(&mut conn, MIGRATIONS).unwrap();

        let sql: String = conn
            .query_row(
                "SELECT sql FROM sqlite_schema WHERE name = 'transactions'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(sql.contains("REFERENCES accounts (id)"), "{sql}");
        assert!(!sql.contains("accounts_"), "{sql}");

        let parents: Vec<String> = conn
            .prepare(
                "SELECT \"table\" FROM pragma_foreign_key_list('transactions') ORDER BY \"table\"",
            )
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .map(|row| row.unwrap())
            .collect();
        // `imports` is migration 4's and `categories` migration 5's.
        assert_eq!(parents, ["accounts", "categories", "imports"]);

        // The key is enforced, not just recorded.
        assert!(insert_transaction(&conn, 404, "2026-01-01", "orphan").is_err());
        let leftovers: i64 = conn
            .query_row(
                "SELECT count(*) FROM sqlite_schema WHERE name LIKE '%\\_new' ESCAPE '\\' \
                 OR name LIKE '%\\_old' ESCAPE '\\'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(leftovers, 0);
    }

    #[test]
    fn migration_three_refuses_a_row_that_breaks_the_new_checks_and_changes_nothing() {
        for (case, setup) in [
            (
                "impossible transaction date",
                "UPDATE transactions SET posted = '2026-02-30' WHERE id = 4",
            ),
            (
                "year zero opening balance date",
                "UPDATE accounts SET opening_balance_on = '0000-01-01' WHERE id = 2",
            ),
            (
                "name ending in a tab",
                "UPDATE accounts SET name = 'Cash' || char(9) WHERE id = 5",
            ),
        ] {
            let mut conn = version_two_ledger();
            conn.execute_batch(setup).unwrap();
            let accounts_before = accounts(&conn);
            let transactions_before = transactions(&conn);

            assert!(migrate(&mut conn, MIGRATIONS).is_err(), "{case}");

            assert_eq!(user_version(&conn).unwrap(), 2, "{case}");
            assert_eq!(accounts(&conn), accounts_before, "{case}");
            assert_eq!(transactions(&conn), transactions_before, "{case}");
            assert!(foreign_keys_on(&conn), "{case}");
        }
    }

    #[test]
    fn a_migration_that_leaves_a_foreign_key_violation_is_rolled_back() {
        let migrations = &[
            "CREATE TABLE p (id INTEGER PRIMARY KEY);
             CREATE TABLE c (id INTEGER PRIMARY KEY, p INTEGER REFERENCES p (id));",
            "INSERT INTO c (id, p) VALUES (1, 99);",
        ];
        for were_on in [true, false] {
            let mut conn = Connection::open_in_memory().unwrap();
            conn.pragma_update(None, "foreign_keys", were_on).unwrap();

            let err = migrate(&mut conn, migrations).unwrap_err();

            assert!(matches!(err, Error::Sqlite(_)), "{err:?}");
            assert_eq!(user_version(&conn).unwrap(), 1);
            let rows: i64 = conn
                .query_row("SELECT count(*) FROM c", [], |row| row.get(0))
                .unwrap();
            assert_eq!(rows, 0);
            assert_eq!(foreign_keys_on(&conn), were_on);
        }
    }

    #[test]
    fn the_foreign_keys_setting_is_restored_after_a_successful_migration() {
        for were_on in [true, false] {
            let mut conn = Connection::open_in_memory().unwrap();
            conn.pragma_update(None, "foreign_keys", were_on).unwrap();
            migrate(&mut conn, SAMPLE).unwrap();
            assert_eq!(foreign_keys_on(&conn), were_on);
        }
    }

    #[test]
    fn the_foreign_keys_setting_is_restored_after_a_migration_that_errors() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "foreign_keys", true).unwrap();
        let broken = &[SAMPLE[0], "CREATE TABLE b (; nonsense"];
        assert!(migrate(&mut conn, broken).is_err());
        assert!(foreign_keys_on(&conn));
    }

    #[test]
    fn the_database_accepts_only_real_calendar_dates_in_range() {
        use stacktite_core::Date;

        let conn = current_ledger();
        let min = Date::MIN.to_iso_string();
        let max = Date::MAX.to_iso_string();
        let good = [
            "0001-01-01",
            "9999-12-31",
            "2024-02-29",
            "2000-02-29",
            min.as_str(),
            max.as_str(),
        ];
        let bad = [
            "2026-99-99",
            "2026-02-30",
            "0000-01-01",
            "1900-02-29",
            "2026-1-1",
            "2026-01-01 00:00",
            "01/01/2026",
            "",
        ];
        insert_account(&conn, 1, "a").unwrap();
        let mut next = 0;
        for date in good {
            next += 1;
            insert_transaction(&conn, 1, date, &format!("g{next}"))
                .unwrap_or_else(|e| panic!("posted {date}: {e}"));
            insert_account(&conn, 100 + next, &format!("a{next}")).unwrap();
            conn.execute(
                "UPDATE accounts SET opening_balance_minor = 1, opening_balance_on = ?1 \
                 WHERE id = ?2",
                rusqlite::params![date, 100 + next],
            )
            .unwrap_or_else(|e| panic!("opening {date}: {e}"));
        }
        for date in bad {
            next += 1;
            assert!(
                insert_transaction(&conn, 1, date, &format!("b{next}")).is_err(),
                "posted {date:?}"
            );
            assert!(
                conn.execute(
                    "INSERT INTO accounts (name, name_key, kind, currency, \
                     opening_balance_minor, opening_balance_on) \
                     VALUES ('x', 'x', 'cash', 'GBP', 1, ?1)",
                    [date],
                )
                .is_err(),
                "opening {date:?}"
            );
        }
    }

    #[test]
    fn the_database_refuses_names_with_edge_whitespace_or_no_text() {
        let conn = current_ledger();
        for name in [
            "",
            "\t",
            " ",
            "\t\u{a0}\n",
            "\tCash",
            "Cash\t",
            "\nCash",
            "Cash\n",
            "\u{a0}Cash",
            "Cash\u{a0}",
            "\u{3000}Cash",
            "Cash\u{2028}",
            "\u{85}Cash",
        ] {
            assert!(insert_account(&conn, 1, name).is_err(), "{name:?}");
        }

        // Every character Rust's `str::trim` removes, not only a sample, so
        // the schema's list can't drift from Rust's.
        for c in (0..=char::MAX as u32)
            .filter_map(char::from_u32)
            .filter(|c| c.is_whitespace())
        {
            for name in [format!("{c}"), format!("{c}Cash"), format!("Cash{c}")] {
                assert!(insert_account(&conn, 1, &name).is_err(), "{name:?}");
            }
        }
    }

    #[test]
    fn the_database_accepts_names_with_inner_whitespace() {
        let conn = current_ledger();
        for (id, name) in [
            "Everyday current",
            "Two\tparts and  spaces",
            "Caf\u{e9} \u{3000} fund",
        ]
        .into_iter()
        .enumerate()
        {
            insert_account(&conn, id as i64 + 1, name).unwrap_or_else(|e| panic!("{name:?}: {e}"));
        }
    }

    #[test]
    fn the_database_accepts_every_name_an_account_can_be_built_with() {
        use stacktite_core::{Account, AccountKind, Currency};

        let conn = current_ledger();
        let currency = Currency::new("GBP").unwrap();
        for (id, raw) in [
            "\t Padded \u{a0}\n",
            "\u{85}x\u{2029}",
            "\u{3000}Caf\u{e9}\u{a0} Fund\u{2028}",
        ]
        .into_iter()
        .enumerate()
        {
            let account = Account::new(raw, AccountKind::Cash, currency, None).unwrap();
            insert_account(&conn, id as i64 + 1, account.name())
                .unwrap_or_else(|e| panic!("{raw:?}: {e}"));
        }
    }

    #[test]
    fn migration_four_leaves_earlier_transactions_without_an_import() {
        let mut conn = version_two_ledger();
        migrate(&mut conn, &MIGRATIONS[..3]).unwrap();
        let before = transactions(&conn);

        migrate(&mut conn, MIGRATIONS).unwrap();

        assert_eq!(transactions(&conn), before);
        let unlinked: i64 = conn
            .query_row(
                "SELECT count(*) FROM transactions WHERE import_id IS NULL",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(unlinked, 3);
        assert!(foreign_keys_on(&conn));
    }

    #[test]
    fn the_database_refuses_a_malformed_import_or_a_link_to_a_missing_one() {
        let conn = current_ledger();
        insert_account(&conn, 1, "a").unwrap();
        let import = |values: &str| {
            conn.execute(
                &format!(
                    "INSERT INTO imports (account_id, imported_at, file_name, added, skipped) \
                     VALUES ({values})"
                ),
                [],
            )
        };
        import("1, '2026-12-15T13:50:08Z', 'march.csv', 2, 0").unwrap();
        for (case, values) in [
            ("unknown account", "9, '2026-12-15T13:50:08Z', 'f', 0, 0"),
            ("date without a time", "1, '2026-12-15', 'f', 0, 0"),
            (
                "time not in UTC",
                "1, '2026-12-15T13:50:08+01:00', 'f', 0, 0",
            ),
            ("negative added", "1, '2026-12-15T13:50:08Z', 'f', -1, 0"),
            ("negative skipped", "1, '2026-12-15T13:50:08Z', 'f', 0, -1"),
        ] {
            assert!(import(values).is_err(), "{case}");
        }

        insert_transaction(&conn, 1, "2026-01-01", "linked").unwrap();
        conn.execute("UPDATE transactions SET import_id = 1", [])
            .unwrap();
        assert!(
            conn.execute("UPDATE transactions SET import_id = 2", [])
                .is_err()
        );
    }

    #[test]
    fn migration_five_adds_the_starter_categories_and_leaves_transactions_uncategorised() {
        let mut conn = version_two_ledger();
        migrate(&mut conn, &MIGRATIONS[..4]).unwrap();
        let before = transactions(&conn);

        migrate(&mut conn, MIGRATIONS).unwrap();

        assert_eq!(transactions(&conn), before);
        let categorised: i64 = conn
            .query_row(
                "SELECT count(*) FROM transactions WHERE category_id IS NOT NULL",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(categorised, 0);
        let starters: i64 = conn
            .query_row("SELECT count(*) FROM categories", [], |row| row.get(0))
            .unwrap();
        assert_eq!(starters, 10);
        assert!(foreign_keys_on(&conn));
    }

    #[test]
    fn the_starter_categories_are_keyed_as_the_ledger_keys_names() {
        let conn = current_ledger();
        let mut stmt = conn
            .prepare("SELECT name, name_key FROM categories")
            .unwrap();
        let rows: Vec<(String, String)> = stmt
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .map(|row| row.unwrap())
            .collect();
        assert_eq!(rows.len(), 10);
        for (name, key) in rows {
            assert_eq!(key, crate::accounts::name_key(&name), "{name:?}");
            assert_eq!(
                stacktite_core::CategoryName::new(&name).unwrap().as_str(),
                name
            );
        }
    }

    #[test]
    fn the_database_refuses_a_swatch_outside_one_to_eight_or_a_link_to_a_missing_category() {
        let conn = current_ledger();
        let category = |swatch: &str| {
            conn.execute(
                &format!(
                    "INSERT INTO categories (name, name_key, swatch) VALUES ('x', 'x', {swatch})"
                ),
                [],
            )
        };
        for swatch in ["0", "9", "-1", "1.5", "'one'", "NULL"] {
            assert!(category(swatch).is_err(), "{swatch}");
        }
        category("8").unwrap();

        insert_account(&conn, 1, "a").unwrap();
        insert_transaction(&conn, 1, "2026-01-01", "fp").unwrap();
        conn.execute("UPDATE transactions SET category_id = 1", [])
            .unwrap();
        assert!(
            conn.execute("UPDATE transactions SET category_id = 404", [])
                .is_err()
        );
        assert!(
            conn.execute("DELETE FROM categories WHERE id = 1", [])
                .is_err()
        );
    }

    #[test]
    fn the_unique_fingerprint_index_survives_the_rebuild() {
        let mut conn = version_two_ledger();
        migrate(&mut conn, MIGRATIONS).unwrap();

        assert!(insert_transaction(&conn, 2, "2026-03-01", "fp-1").is_err());
        // The same fingerprint in another account is fine.
        insert_transaction(&conn, 5, "2026-03-01", "fp-1").unwrap();
    }
}
