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

use rusqlite::{Connection, TransactionBehavior};

use crate::{Error, Result};

/// The schema, one migration per entry. Migration `n` brings the database to
/// `user_version = n + 1`.
pub(crate) const MIGRATIONS: &[&str] = &[
    // 1: accounts. `name_key` is the name lowercased by Rust's
    // `str::to_lowercase`, which makes names unique ignoring case beyond the
    // ASCII that SQLite's NOCASE folds. Kind codes are `AccountKind::code`.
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
        let version = i64::try_from(current + 1).expect("migration count fits in i64");
        tx.pragma_update(None, "user_version", version)?;
        tx.commit()?;
    }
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
}
