use rusqlite::{Connection, TransactionBehavior};

use crate::{Error, Result};

pub(crate) const MIGRATIONS: &[&str] = &[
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
    "CREATE INDEX transactions_account_posted_amount
        ON transactions (account_id, posted, amount_minor);",
    "ALTER TABLE transactions ADD COLUMN bank_id_saved_by INTEGER REFERENCES imports (id)
        CHECK (bank_id_saved_by IS NULL OR bank_transaction_id IS NOT NULL);
    CREATE INDEX transactions_bank_id_saved_by ON transactions (bank_id_saved_by)
        WHERE bank_id_saved_by IS NOT NULL;",
    "CREATE TABLE transfers (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        other_account_id INTEGER REFERENCES accounts (id)
    ) STRICT;
    CREATE INDEX transfers_other_account ON transfers (other_account_id)
        WHERE other_account_id IS NOT NULL;
    ALTER TABLE transactions ADD COLUMN transfer_id INTEGER REFERENCES transfers (id)
        CHECK (transfer_id IS NULL OR category_id IS NULL);
    CREATE UNIQUE INDEX transactions_transfer_account
        ON transactions (transfer_id, account_id) WHERE transfer_id IS NOT NULL;
    CREATE UNIQUE INDEX transactions_transfer_direction
        ON transactions (transfer_id, amount_minor < 0) WHERE transfer_id IS NOT NULL;
    CREATE TABLE dismissed_transfers (
        money_out_id INTEGER NOT NULL REFERENCES transactions (id),
        money_in_id INTEGER NOT NULL REFERENCES transactions (id),
        PRIMARY KEY (money_out_id, money_in_id)
    ) STRICT, WITHOUT ROWID;
    CREATE INDEX dismissed_transfers_money_in ON dismissed_transfers (money_in_id);
    CREATE INDEX transactions_amount ON transactions (amount_minor, posted);
    INSERT INTO transfers (id)
        SELECT t.id FROM transactions t JOIN categories c ON c.id = t.category_id
        WHERE c.id = 9 AND c.name = 'Transfers' AND c.name_key = 'transfers';
    UPDATE transactions SET transfer_id = id, category_id = NULL
        WHERE id IN (SELECT id FROM transfers);
    DELETE FROM categories WHERE id = 9 AND name = 'Transfers' AND name_key = 'transfers';",
    "CREATE TABLE app_settings (
        name TEXT PRIMARY KEY CHECK (name <> ''),
        value TEXT NOT NULL
    ) STRICT, WITHOUT ROWID;",
    "ALTER TABLE categories ADD COLUMN target_minor INTEGER CHECK (target_minor > 0);
    ALTER TABLE categories ADD COLUMN target_currency TEXT CHECK (
        (target_currency IS NULL) = (target_minor IS NULL)
        AND (target_currency IS NULL OR target_currency GLOB '[A-Z][A-Z][A-Z]')
    );",
    "ALTER TABLE categories ADD COLUMN is_income INTEGER NOT NULL DEFAULT 0
        CHECK (is_income IN (0, 1));
    UPDATE categories SET is_income = 1
        WHERE id = 5 AND name = 'Income' AND name_key = 'income';",
    "CREATE TABLE rules (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        words TEXT NOT NULL CHECK (words <> ''),
        words_key TEXT NOT NULL UNIQUE CHECK (words_key <> ''),
        category_id INTEGER REFERENCES categories (id),
        other_account_id INTEGER REFERENCES accounts (id),
        made_at TEXT NOT NULL CHECK (made_at IS strftime('%Y-%m-%dT%H:%M:%SZ', made_at)),
        CHECK (category_id IS NULL OR other_account_id IS NULL)
    ) STRICT;
    ALTER TABLE transactions ADD COLUMN set_by TEXT CHECK (set_by IN ('hand', 'rule'));
    ALTER TABLE transactions ADD COLUMN rule_id INTEGER REFERENCES rules (id)
        CHECK (rule_id IS NULL OR set_by IS 'rule');
    CREATE INDEX transactions_rule ON transactions (rule_id) WHERE rule_id IS NOT NULL;
    UPDATE transactions SET set_by = 'hand'
        WHERE category_id IS NOT NULL OR transfer_id IS NOT NULL;",
    "CREATE TABLE recurring_payments (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        account_id INTEGER NOT NULL REFERENCES accounts (id),
        payee_text TEXT NOT NULL CHECK (payee_text <> ''),
        cadence TEXT NOT NULL CHECK (cadence IN ('weekly', 'monthly', 'quarterly', 'yearly')),
        answer TEXT NOT NULL CHECK (answer IN ('confirmed', 'dismissed')),
        UNIQUE (account_id, payee_text)
    ) STRICT;",
];

pub(crate) fn user_version(conn: &Connection) -> Result<usize> {
    let version: i64 = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
    Ok(usize::try_from(version).unwrap_or(0))
}

pub(crate) fn supported_version(conn: &Connection, migrations: &[&str]) -> Result<usize> {
    let found = user_version(conn)?;
    if found > migrations.len() {
        return Err(Error::SchemaTooNew {
            found,
            supported: migrations.len(),
        });
    }
    Ok(found)
}

pub(crate) fn migrate(conn: &mut Connection, migrations: &[&str]) -> Result<()> {
    migrate_after_unlocked_read(conn, migrations, || {})
}

fn migrate_after_unlocked_read(
    conn: &mut Connection,
    migrations: &[&str],
    after_unlocked_read: impl FnOnce(),
) -> Result<()> {
    let current = supported_version(conn, migrations)?;
    if current == migrations.len() {
        return Ok(());
    }
    after_unlocked_read();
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

fn apply_pending(conn: &mut Connection, migrations: &[&str]) -> Result<()> {
    loop {
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current = supported_version(&tx, migrations)?;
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
                ("transactions_account_posted_amount".to_owned(), false),
                ("transactions_amount".to_owned(), false),
                ("transactions_bank_id_saved_by".to_owned(), false),
                ("transactions_category".to_owned(), false),
                ("transactions_import".to_owned(), false),
                ("transactions_posted".to_owned(), false),
                ("transactions_rule".to_owned(), false),
                ("transactions_transfer_account".to_owned(), true),
                ("transactions_transfer_direction".to_owned(), true),
            ]
        );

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
        assert_eq!(
            parents,
            [
                "accounts",
                "categories",
                "imports",
                "imports",
                "rules",
                "transfers"
            ]
        );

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
    fn the_database_refuses_a_saved_bank_id_with_no_id_or_no_import() {
        let conn = current_ledger();
        insert_account(&conn, 1, "a").unwrap();
        insert_transaction(&conn, 1, "2026-01-01", "x").unwrap();
        conn.execute_batch(
            "INSERT INTO imports (id, account_id, imported_at, file_name, added, skipped)
                VALUES (1, 1, '2026-12-15T13:50:08Z', 'march.csv', 0, 1)",
        )
        .unwrap();
        let set = |values: &str| conn.execute(&format!("UPDATE transactions SET {values}"), []);
        assert!(set("bank_id_saved_by = 1").is_err());
        assert!(set("bank_transaction_id = 'P', bank_id_saved_by = 9").is_err());
        set("bank_transaction_id = 'P', bank_id_saved_by = 1").unwrap();
        assert!(set("bank_transaction_id = NULL").is_err());
        assert!(conn.execute("DELETE FROM imports", []).is_err());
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

        migrate(&mut conn, &MIGRATIONS[..5]).unwrap();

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

    fn version_eight_ledger(setup: &str) -> Connection {
        let mut conn = version_two_ledger();
        migrate(&mut conn, &MIGRATIONS[..8]).unwrap();
        conn.execute_batch(setup).unwrap();
        conn
    }

    fn whole_numbers(conn: &Connection, sql: &str) -> Vec<Vec<Option<i64>>> {
        let mut statement = conn.prepare(sql).unwrap();
        let columns = statement.column_count();
        statement
            .query_map([], |row| {
                (0..columns).map(|column| row.get(column)).collect()
            })
            .unwrap()
            .map(|row| row.unwrap())
            .collect()
    }

    const CATEGORISED: &str = "SELECT id, category_id FROM transactions ORDER BY id";

    const MARKED: &str = "SELECT id, transfer_id FROM transactions ORDER BY id";

    const TRANSFERS: &str = "SELECT id, other_account_id FROM transfers ORDER BY id";

    fn categories(conn: &Connection) -> Vec<(i64, String)> {
        conn.prepare("SELECT id, name FROM categories ORDER BY id")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .map(|row| row.unwrap())
            .collect()
    }

    #[test]
    fn migration_nine_turns_the_starter_transfers_category_into_one_sided_transfers() {
        for were_on in [true, false] {
            let mut conn = version_eight_ledger(
                "UPDATE transactions SET category_id = 9 WHERE id IN (3, 11);
                 UPDATE transactions SET category_id = 4 WHERE id = 4;",
            );
            conn.pragma_update(None, "foreign_keys", were_on).unwrap();
            let before = transactions(&conn);

            migrate(&mut conn, MIGRATIONS).unwrap();

            assert_eq!(transactions(&conn), before);
            let categorised = whole_numbers(&conn, CATEGORISED);
            assert_eq!(
                categorised,
                [[Some(3), None], [Some(4), Some(4)], [Some(11), None]]
            );
            let marked = whole_numbers(&conn, MARKED);
            assert_eq!(
                marked,
                [[Some(3), Some(3)], [Some(4), None], [Some(11), Some(11)]]
            );
            let transfers = whole_numbers(&conn, TRANSFERS);
            assert_eq!(transfers, [[Some(3), None], [Some(11), None]]);
            let left = categories(&conn);
            assert_eq!(left.len(), 9);
            assert!(left.iter().all(|(id, _)| *id != 9), "{left:?}");
            assert_eq!(foreign_keys_on(&conn), were_on);

            conn.execute("INSERT INTO transfers DEFAULT VALUES", [])
                .unwrap();
            assert_eq!(conn.last_insert_rowid(), 12);
            conn.execute(
                "INSERT INTO categories (name, name_key, swatch) VALUES ('Pets', 'pets', 3)",
                [],
            )
            .unwrap();
            assert_eq!(conn.last_insert_rowid(), 11);
        }
    }

    #[test]
    fn migration_nine_leaves_a_category_the_user_removed_renamed_or_made_alone() {
        for (case, setup) in [
            ("removed", "DELETE FROM categories WHERE id = 9"),
            (
                "renamed with its key",
                "UPDATE categories SET name = 'Savings', name_key = 'savings' WHERE id = 9;
                 UPDATE transactions SET category_id = 9 WHERE id <> 4;",
            ),
            (
                "renamed without its key",
                "UPDATE categories SET name = 'Savings' WHERE id = 9;
                 UPDATE transactions SET category_id = 9 WHERE id <> 4;",
            ),
            (
                "given another key",
                "UPDATE categories SET name_key = 'savings' WHERE id = 9;
                 UPDATE transactions SET category_id = 9 WHERE id <> 4;",
            ),
            (
                "removed and made again by the user",
                "DELETE FROM categories WHERE id = 9;
                 INSERT INTO categories (name, name_key, swatch)
                    VALUES ('Transfers', 'transfers', 3);
                 UPDATE transactions SET category_id = 11 WHERE id <> 4;",
            ),
        ] {
            let mut conn = version_eight_ledger(setup);
            let stored = |conn: &Connection| {
                (
                    transactions(conn),
                    categories(conn),
                    whole_numbers(conn, CATEGORISED),
                )
            };
            let before = stored(&conn);

            migrate(&mut conn, MIGRATIONS).unwrap();

            assert_eq!(stored(&conn), before, "{case}");
            let marked = whole_numbers(&conn, MARKED);
            assert!(marked.iter().all(|row| row[1].is_none()), "{case}");
            assert!(whole_numbers(&conn, TRANSFERS).is_empty(), "{case}");
            assert!(foreign_keys_on(&conn), "{case}");
        }
    }

    #[test]
    fn the_database_refuses_a_transfer_that_breaks_a_rule() {
        let conn = current_ledger();
        conn.execute_batch(
            "INSERT INTO accounts (id, name, name_key, kind, currency) VALUES
                (1, 'a', 'a', 'cash', 'GBP'),
                (2, 'b', 'b', 'cash', 'GBP'),
                (3, 'c', 'c', 'cash', 'GBP');
             INSERT INTO transactions (id, account_id, posted, amount_minor, payee, fingerprint)
             VALUES
                (1, 1, '2026-12-04', -100, 'out', '1'),
                (2, 1, '2026-12-04', 100, 'same account', '2'),
                (3, 2, '2026-12-04', -100, 'same way', '3'),
                (4, 2, '2026-12-04', 100, 'in', '4'),
                (5, 3, '2026-12-04', 100, 'third side', '5');
             INSERT INTO transfers (id, other_account_id) VALUES (1, NULL), (2, 3);
             UPDATE transactions SET transfer_id = 1 WHERE id = 1;",
        )
        .unwrap();
        let refused = |sql: &str| {
            let result = conn.execute(sql, []);
            assert!(result.is_err(), "{sql}");
        };
        refused("UPDATE transactions SET category_id = 1 WHERE id = 1");
        refused("UPDATE transactions SET transfer_id = 9 WHERE id = 4");
        refused("UPDATE transactions SET transfer_id = 1 WHERE id = 2");
        refused("UPDATE transactions SET transfer_id = 1 WHERE id = 3");
        conn.execute("UPDATE transactions SET transfer_id = 1 WHERE id = 4", [])
            .unwrap();
        refused("UPDATE transactions SET transfer_id = 1 WHERE id = 5");
        refused("DELETE FROM transfers WHERE id = 1");
        refused("DELETE FROM accounts WHERE id = 3");
        conn.execute("INSERT INTO dismissed_transfers VALUES (3, 5)", [])
            .unwrap();
        refused("INSERT INTO dismissed_transfers VALUES (3, 5)");
        refused("DELETE FROM transactions WHERE id = 3");
        refused("DELETE FROM transactions WHERE id = 5");
    }

    #[test]
    fn migration_eleven_leaves_every_category_as_it_was_with_no_target() {
        let mut conn = version_two_ledger();
        migrate(&mut conn, &MIGRATIONS[..10]).unwrap();
        conn.execute("UPDATE transactions SET category_id = 4 WHERE id = 3", [])
            .unwrap();
        let before = (categories(&conn), transactions(&conn));

        migrate(&mut conn, &MIGRATIONS[..11]).unwrap();

        assert_eq!((categories(&conn), transactions(&conn)), before);
        let with_target: i64 = conn
            .query_row(
                "SELECT count(*) FROM categories
                 WHERE target_minor IS NOT NULL OR target_currency IS NOT NULL",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(with_target, 0);
    }

    #[test]
    fn the_database_refuses_a_target_that_is_not_a_positive_amount_of_a_currency() {
        let conn = current_ledger();
        let set = |values: &str| {
            conn.execute(&format!("UPDATE categories SET {values} WHERE id = 1"), [])
        };
        for values in [
            "target_minor = 0, target_currency = 'GBP'",
            "target_minor = -1, target_currency = 'GBP'",
            "target_minor = 100, target_currency = 'gbp'",
            "target_minor = 100, target_currency = ''",
            "target_minor = 100",
            "target_currency = 'GBP'",
        ] {
            assert!(set(values).is_err(), "{values}");
        }
        set("target_minor = 1, target_currency = 'GBP'").unwrap();
        assert!(set("target_minor = NULL").is_err());
        assert!(set("target_currency = NULL").is_err());
        set("target_minor = NULL, target_currency = NULL").unwrap();
    }

    #[test]
    fn migration_twelve_marks_only_the_starter_income_category_as_income() {
        for (setup, expected) in [
            ("", vec![vec![Some(5)]]),
            (
                "UPDATE categories SET name = 'Groceries in', name_key = 'groceries in'
                 WHERE id = 5",
                vec![],
            ),
            (
                "DELETE FROM categories WHERE id = 5;
                 INSERT INTO categories (name, name_key, swatch) VALUES ('Income', 'income', 3)",
                vec![],
            ),
        ] {
            let mut conn = Connection::open_in_memory().unwrap();
            migrate(&mut conn, &MIGRATIONS[..11]).unwrap();
            conn.execute_batch(setup).unwrap();
            let before = categories(&conn);

            migrate(&mut conn, &MIGRATIONS[..12]).unwrap();

            assert_eq!(categories(&conn), before);
            assert_eq!(
                whole_numbers(&conn, "SELECT id FROM categories WHERE is_income"),
                expected,
                "{setup}"
            );
            assert!(
                conn.execute("UPDATE categories SET is_income = 2", [])
                    .is_err()
            );
        }
    }

    #[test]
    fn migration_thirteen_counts_what_was_already_set_as_set_by_hand() {
        let mut conn = version_two_ledger();
        migrate(&mut conn, &MIGRATIONS[..12]).unwrap();
        conn.execute_batch(
            "UPDATE transactions SET category_id = 4 WHERE id = 3;
             INSERT INTO transfers (id) VALUES (1);
             UPDATE transactions SET transfer_id = 1 WHERE id = 4;",
        )
        .unwrap();
        let before = transactions(&conn);

        migrate(&mut conn, &MIGRATIONS[..13]).unwrap();

        assert_eq!(transactions(&conn), before);
        assert_eq!(
            whole_numbers(
                &conn,
                "SELECT id, set_by IS 'hand', rule_id FROM transactions ORDER BY id"
            ),
            [
                [Some(3), Some(1), None],
                [Some(4), Some(1), None],
                [Some(11), Some(0), None]
            ]
        );
    }

    #[test]
    fn the_database_refuses_a_malformed_rule_or_a_row_no_rule_set() {
        let conn = current_ledger();
        insert_account(&conn, 1, "a").unwrap();
        insert_transaction(&conn, 1, "2026-01-01", "x").unwrap();
        let rule = |values: &str| {
            conn.execute(
                &format!(
                    "INSERT INTO rules (words, words_key, category_id, other_account_id, made_at)
                     VALUES ({values})"
                ),
                [],
            )
        };
        for values in [
            "'', 'a', 1, NULL, '2026-12-15T13:50:08Z'",
            "'A', '', 1, NULL, '2026-12-15T13:50:08Z'",
            "'A', 'a', 1, 1, '2026-12-15T13:50:08Z'",
            "'A', 'a', 404, NULL, '2026-12-15T13:50:08Z'",
            "'A', 'a', NULL, 404, '2026-12-15T13:50:08Z'",
            "'A', 'a', 1, NULL, '2026-12-15'",
        ] {
            assert!(rule(values).is_err(), "{values}");
        }
        rule("'A', 'a', 1, NULL, '2026-12-15T13:50:08Z'").unwrap();
        assert!(rule("'a', 'a', 2, NULL, '2026-12-15T13:50:08Z'").is_err());

        let set = |values: &str| conn.execute(&format!("UPDATE transactions SET {values}"), []);
        assert!(set("set_by = 'model'").is_err());
        assert!(set("rule_id = 1").is_err());
        assert!(set("set_by = 'hand', rule_id = 1").is_err());
        assert!(set("set_by = 'rule', rule_id = 404").is_err());
        set("set_by = 'rule', rule_id = 1").unwrap();
        assert!(conn.execute("DELETE FROM rules", []).is_err());
    }

    #[test]
    fn migration_fourteen_leaves_the_transactions_alone() {
        let mut conn = version_two_ledger();
        migrate(&mut conn, &MIGRATIONS[..13]).unwrap();
        let before = (accounts(&conn), transactions(&conn));

        migrate(&mut conn, &MIGRATIONS[..14]).unwrap();

        assert_eq!((accounts(&conn), transactions(&conn)), before);
    }

    #[test]
    fn the_database_refuses_a_second_or_malformed_answer_about_a_recurring_payment() {
        let conn = current_ledger();
        insert_account(&conn, 1, "a").unwrap();
        insert_account(&conn, 2, "b").unwrap();
        let answer = |values: &str| {
            conn.execute(
                &format!(
                    "INSERT INTO recurring_payments (account_id, payee_text, cadence, answer)
                     VALUES ({values})"
                ),
                [],
            )
        };
        for values in [
            "404, 'tv', 'monthly', 'confirmed'",
            "1, '', 'monthly', 'confirmed'",
            "1, 'tv', 'daily', 'confirmed'",
            "1, 'tv', 'monthly', 'maybe'",
        ] {
            assert!(answer(values).is_err(), "{values}");
        }
        answer("1, 'tv', 'monthly', 'confirmed'").unwrap();
        assert!(answer("1, 'tv', 'yearly', 'dismissed'").is_err());
        answer("2, 'tv', 'monthly', 'dismissed'").unwrap();
        assert!(conn.execute("DELETE FROM accounts", []).is_err());
    }

    #[test]
    fn the_starter_categories_are_keyed_as_the_ledger_keys_names() {
        let mut conn = Connection::open_in_memory().unwrap();
        migrate(&mut conn, &MIGRATIONS[..5]).unwrap();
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
        insert_transaction(&conn, 5, "2026-03-01", "fp-1").unwrap();
    }
}
