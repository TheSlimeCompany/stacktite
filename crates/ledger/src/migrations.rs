//! Forward-only schema migrations, tracked in SQLite's `user_version`.
//!
//! Each entry is applied once, in order, inside its own transaction. Never edit or
//! reorder a migration that has shipped; add a new one instead.

use rusqlite::Connection;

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

pub(crate) fn migrate(conn: &mut Connection, migrations: &[&str]) -> Result<()> {
    let current = user_version(conn)?;
    if current > migrations.len() {
        return Err(Error::SchemaTooNew {
            found: current,
            supported: migrations.len(),
        });
    }
    for (index, sql) in migrations.iter().enumerate().skip(current) {
        let tx = conn.transaction()?;
        tx.execute_batch(sql)?;
        let version = i64::try_from(index + 1).expect("migration count fits in i64");
        tx.pragma_update(None, "user_version", version)?;
        tx.commit()?;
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
}
