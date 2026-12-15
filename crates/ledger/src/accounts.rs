//! Use cases for accounts: creating one and listing them.
//!
//! The `accounts` table belongs to this module. Its rows are only read and
//! written here, and only through [`Ledger::write`] and
//! [`Ledger::read_with_revision`].

use rusqlite::types::Type;
use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};
use stacktite_core::{Account, AccountKind, Currency, Date, Money, OpeningBalance};

use crate::{Error, Ledger, Result, Revision};

/// The ledger's id for an account. Ids are only ever handed out by the
/// ledger, so one always names an account that was stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct AccountId(pub(crate) i64);

/// Prints the bare number, so error messages read "account 42", not
/// "AccountId(42)".
impl std::fmt::Display for AccountId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

/// An account as the ledger stores it: its id and its details.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredAccount {
    pub id: AccountId,
    pub account: Account,
}

impl Ledger {
    /// Stores a new account and returns its id.
    ///
    /// Account names are unique ignoring case, so this fails with
    /// [`Error::DuplicateAccountName`] if any stored account's name differs
    /// from this one only in case.
    pub fn create_account(&self, account: &Account) -> Result<AccountId> {
        let key = name_key(account.name());
        let opening = account.opening_balance();
        let minor = opening.map(|balance| balance.amount.minor());
        let on = opening.map(|balance| balance.on.to_iso_string());
        self.write(|tx| {
            if let Some(existing) = name_taken(tx, &key)? {
                return Err(Error::DuplicateAccountName {
                    name: account.name().to_owned(),
                    existing,
                });
            }
            tx.execute(
                "INSERT INTO accounts
                     (name, name_key, kind, currency, opening_balance_minor, opening_balance_on)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    account.name(),
                    key,
                    account.kind().code(),
                    account.currency().code(),
                    minor,
                    on,
                ],
            )?;
            Ok(AccountId(tx.last_insert_rowid()))
        })
    }

    /// Every account, with the [`Revision`] they were read at. A view polls
    /// [`Ledger::revision`] and reloads when it no longer matches.
    ///
    /// Accounts are ordered by their name key (the text that must be unique
    /// among names; see `name_key`), compared byte by byte as UTF-8. This is
    /// not alphabetical order for every language: names in unaccented
    /// English letters sort alphabetically ignoring case, but a letter
    /// outside ASCII sorts after every ASCII letter in the same place, so
    /// `Épargne` comes after `Zebra`.
    pub fn list_accounts(&self) -> Result<(Revision, Vec<StoredAccount>)> {
        self.read_with_revision(|conn: &Connection| {
            let mut statement = conn.prepare(
                "SELECT id, name, kind, currency, opening_balance_minor, opening_balance_on
                 FROM accounts
                 ORDER BY name_key, id",
            )?;
            let rows = statement.query_map([], stored_account)?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }
}

/// The text that must be unique among account names: the name lowercased.
/// Stored in `name_key`, so changing it would need a migration.
fn name_key(name: &str) -> String {
    name.to_lowercase()
}

/// The stored name of the account whose key is `key`, if there is one.
fn name_taken(tx: &Transaction<'_>, key: &str) -> Result<Option<String>> {
    Ok(tx
        .query_row(
            "SELECT name FROM accounts WHERE name_key = ?1",
            [key],
            |row| row.get(0),
        )
        .optional()?)
}

/// Decodes one row of the `list_accounts` query. A stored value that no
/// longer makes a valid account is reported as a conversion error on its
/// column rather than skipped.
fn stored_account(row: &Row<'_>) -> rusqlite::Result<StoredAccount> {
    let invalid = |column: usize, error: Box<dyn std::error::Error + Send + Sync>| {
        rusqlite::Error::FromSqlConversionFailure(column, Type::Text, error)
    };
    let name: String = row.get(1)?;
    let kind_code: String = row.get(2)?;
    let kind = AccountKind::from_code(&kind_code)
        .ok_or_else(|| invalid(2, format!("unknown account kind {kind_code:?}").into()))?;
    let currency: String = row.get(3)?;
    let currency = Currency::new(&currency).map_err(|e| invalid(3, e.into()))?;
    let minor: Option<i64> = row.get(4)?;
    let on: Option<String> = row.get(5)?;
    let opening_balance = match (minor, on) {
        (Some(minor), Some(on)) => Some(OpeningBalance {
            amount: Money::from_minor(minor, currency),
            on: Date::from_iso(&on).map_err(|e| invalid(5, e.into()))?,
        }),
        _ => None,
    };
    let account =
        Account::new(&name, kind, currency, opening_balance).map_err(|e| invalid(1, e.into()))?;
    Ok(StoredAccount {
        id: AccountId(row.get(0)?),
        account,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TempLedger;

    fn currency(code: &str) -> Currency {
        Currency::new(code).unwrap()
    }

    fn account(name: &str, kind: AccountKind, code: &str) -> Account {
        Account::new(name, kind, currency(code), None).unwrap()
    }

    fn listed(ledger: &Ledger) -> Vec<Account> {
        let (_, accounts) = ledger.list_accounts().unwrap();
        accounts.into_iter().map(|stored| stored.account).collect()
    }

    #[test]
    fn a_fresh_database_has_an_empty_accounts_table() {
        let ledger = Ledger::open_in_memory().unwrap();
        assert_eq!(
            ledger.schema_version().unwrap(),
            crate::migrations::MIGRATIONS.len()
        );
        assert!(listed(&ledger).is_empty());
    }

    #[test]
    fn creates_and_lists_an_account() {
        let file = TempLedger::new();
        for ledger in [file.ledger.clone(), Ledger::open_in_memory().unwrap()] {
            let gbp = currency("GBP");
            let everyday = Account::new(
                "Everyday",
                AccountKind::Current,
                gbp,
                Some(OpeningBalance {
                    amount: Money::from_minor(-123_456, gbp),
                    on: Date::new(2026, 11, 30).unwrap(),
                }),
            )
            .unwrap();

            let id = ledger.create_account(&everyday).unwrap();

            let (_, accounts) = ledger.list_accounts().unwrap();
            assert_eq!(
                accounts,
                [StoredAccount {
                    id,
                    account: everyday
                }]
            );
        }
    }

    #[test]
    fn stores_every_kind_and_currency_exponent() {
        let ledger = Ledger::open_in_memory().unwrap();
        let cases = [
            ("A current", AccountKind::Current, "GBP", 1_050),
            ("B savings", AccountKind::Savings, "JPY", 1_050),
            ("C card", AccountKind::CreditCard, "KWD", -1_050),
            ("D cash", AccountKind::Cash, "EUR", 0),
        ];
        let accounts: Vec<Account> = cases
            .iter()
            .map(|&(name, kind, code, minor)| {
                let c = currency(code);
                let opening = OpeningBalance {
                    amount: Money::from_minor(minor, c),
                    on: Date::new(2026, 1, 1).unwrap(),
                };
                Account::new(name, kind, c, Some(opening)).unwrap()
            })
            .collect();
        for account in &accounts {
            ledger.create_account(account).unwrap();
        }
        assert_eq!(listed(&ledger), accounts);
    }

    #[test]
    fn stores_the_opening_balance_as_minor_units_and_an_iso_date() {
        let ledger = Ledger::open_in_memory().unwrap();
        let eur = currency("EUR");
        let opening = OpeningBalance {
            amount: Money::from_decimal("-10.50", eur).unwrap(),
            on: Date::new(2026, 2, 3).unwrap(),
        };
        let account = Account::new("Joint", AccountKind::Current, eur, Some(opening)).unwrap();
        ledger.create_account(&account).unwrap();

        let stored: (i64, String, String) = ledger
            .read(|conn| {
                Ok(conn.query_row(
                    "SELECT opening_balance_minor, opening_balance_on, currency FROM accounts",
                    [],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )?)
            })
            .unwrap();
        assert_eq!(stored, (-1_050, "2026-02-03".to_owned(), "EUR".to_owned()));
    }

    #[test]
    fn an_account_without_an_opening_balance_reads_back_without_one() {
        let ledger = Ledger::open_in_memory().unwrap();
        ledger
            .create_account(&account("Wallet", AccountKind::Cash, "GBP"))
            .unwrap();

        let (_, accounts) = ledger.list_accounts().unwrap();
        assert_eq!(accounts[0].account.opening_balance(), None);
        let stored: (Option<i64>, Option<String>) = ledger
            .read(|conn| {
                Ok(conn.query_row(
                    "SELECT opening_balance_minor, opening_balance_on FROM accounts",
                    [],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )?)
            })
            .unwrap();
        assert_eq!(stored, (None, None));
    }

    #[test]
    fn an_opening_balance_of_zero_is_kept_apart_from_none() {
        let ledger = Ledger::open_in_memory().unwrap();
        let gbp = currency("GBP");
        let zero = OpeningBalance {
            amount: Money::from_minor(0, gbp),
            on: Date::new(2026, 12, 1).unwrap(),
        };
        ledger
            .create_account(&Account::new("Zero", AccountKind::Savings, gbp, Some(zero)).unwrap())
            .unwrap();

        assert_eq!(listed(&ledger)[0].opening_balance(), Some(zero));
    }

    #[test]
    fn listing_returns_the_revision_it_read_at() {
        let file = TempLedger::new();
        for ledger in [file.ledger.clone(), Ledger::open_in_memory().unwrap()] {
            let (revision, _) = ledger.list_accounts().unwrap();
            assert_eq!(revision, ledger.revision().unwrap());

            ledger
                .create_account(&account("Everyday", AccountKind::Current, "GBP"))
                .unwrap();

            assert_ne!(revision, ledger.revision().unwrap());
            let (after, accounts) = ledger.list_accounts().unwrap();
            assert_eq!(after, ledger.revision().unwrap());
            assert_eq!(accounts.len(), 1);
        }
    }

    #[test]
    fn sees_accounts_created_by_another_process() {
        let app = TempLedger::new();
        let (before, _) = app.ledger.list_accounts().unwrap();

        let mcp = Ledger::open(&app.path).unwrap();
        mcp.create_account(&account("Everyday", AccountKind::Current, "GBP"))
            .unwrap();

        assert_ne!(app.ledger.revision().unwrap(), before);
        assert_eq!(listed(&app.ledger).len(), 1);
    }

    #[test]
    fn lists_accounts_by_the_bytes_of_their_name_key() {
        let ledger = Ledger::open_in_memory().unwrap();
        for name in ["Zebra", "épargne Plus", "apple", "Épargne", "Banana"] {
            ledger
                .create_account(&account(name, AccountKind::Savings, "EUR"))
                .unwrap();
        }

        let names: Vec<String> = listed(&ledger)
            .iter()
            .map(|account| account.name().to_owned())
            .collect();
        assert_eq!(
            names,
            ["apple", "Banana", "Zebra", "Épargne", "épargne Plus"]
        );
    }

    #[test]
    fn refuses_a_name_that_differs_only_in_case() {
        let ledger = Ledger::open_in_memory().unwrap();
        ledger
            .create_account(&account("Everyday", AccountKind::Current, "GBP"))
            .unwrap();

        for name in ["Everyday", "everyday", "EVERYDAY", "  eVeRyDaY "] {
            let err = ledger
                .create_account(&account(name, AccountKind::Savings, "EUR"))
                .unwrap_err();
            assert!(
                matches!(
                    &err,
                    Error::DuplicateAccountName { existing, .. } if existing == "Everyday"
                ),
                "{name:?}: {err:?}"
            );
        }
        assert_eq!(listed(&ledger).len(), 1);
    }

    #[test]
    fn ignores_case_beyond_ascii_when_comparing_names() {
        let ledger = Ledger::open_in_memory().unwrap();
        ledger
            .create_account(&account("Épargne", AccountKind::Savings, "EUR"))
            .unwrap();

        let err = ledger
            .create_account(&account("ÉPARGNE", AccountKind::Savings, "EUR"))
            .unwrap_err();
        assert!(matches!(err, Error::DuplicateAccountName { .. }), "{err:?}");
    }

    #[test]
    fn the_duplicate_name_error_names_both_accounts() {
        let ledger = Ledger::open_in_memory().unwrap();
        ledger
            .create_account(&account("Everyday", AccountKind::Current, "GBP"))
            .unwrap();
        let err = ledger
            .create_account(&account("EVERYDAY", AccountKind::Current, "GBP"))
            .unwrap_err();
        assert_eq!(
            err.to_string(),
            "an account named \"Everyday\" already exists, so \"EVERYDAY\" can't be used"
        );
    }

    #[test]
    fn the_database_refuses_a_second_name_key() {
        let ledger = Ledger::open_in_memory().unwrap();
        ledger
            .create_account(&account("Everyday", AccountKind::Current, "GBP"))
            .unwrap();
        let result = ledger.write(|tx| {
            Ok(tx.execute(
                "INSERT INTO accounts (name, name_key, kind, currency)
                 VALUES ('EVERYDAY', 'everyday', 'current', 'GBP')",
                [],
            )?)
        });
        assert!(matches!(result, Err(Error::Sqlite(_))), "{result:?}");
    }

    #[test]
    fn the_database_refuses_any_other_kind() {
        let ledger = Ledger::open_in_memory().unwrap();
        for kind in ["loan", "Current", "credit card", ""] {
            let result = ledger.write(|tx| {
                Ok(tx.execute(
                    "INSERT INTO accounts (name, name_key, kind, currency)
                     VALUES ('Loan', 'loan', ?1, 'GBP')",
                    [kind],
                )?)
            });
            assert!(
                matches!(result, Err(Error::Sqlite(_))),
                "{kind:?}: {result:?}"
            );
        }
        assert!(listed(&ledger).is_empty());
    }

    #[test]
    fn the_database_refuses_malformed_rows() {
        let ledger = Ledger::open_in_memory().unwrap();
        let bad = [
            ("lowercase currency", "'a', 'a', 'cash', 'gbp', NULL, NULL"),
            ("long currency", "'a', 'a', 'cash', 'GBPX', NULL, NULL"),
            ("blank name", "'', '', 'cash', 'GBP', NULL, NULL"),
            ("untrimmed name", "' a', ' a', 'cash', 'GBP', NULL, NULL"),
            ("amount without date", "'a', 'a', 'cash', 'GBP', 100, NULL"),
            (
                "date without amount",
                "'a', 'a', 'cash', 'GBP', NULL, '2026-01-01'",
            ),
            (
                "fractional amount",
                "'a', 'a', 'cash', 'GBP', 1.5, '2026-01-01'",
            ),
            ("bad date", "'a', 'a', 'cash', 'GBP', 100, '01/01/2026'"),
        ];
        for (case, values) in bad {
            let result = ledger.write(|tx| {
                Ok(tx.execute(
                    &format!(
                        "INSERT INTO accounts (name, name_key, kind, currency, \
                         opening_balance_minor, opening_balance_on) VALUES ({values})"
                    ),
                    [],
                )?)
            });
            assert!(
                matches!(result, Err(Error::Sqlite(_))),
                "{case}: {result:?}"
            );
        }
        assert!(listed(&ledger).is_empty());
    }

    #[test]
    fn an_unknown_stored_currency_is_reported_not_skipped() {
        let ledger = Ledger::open_in_memory().unwrap();
        ledger
            .write(|tx| {
                Ok(tx.execute(
                    "INSERT INTO accounts (name, name_key, kind, currency)
                     VALUES ('Odd', 'odd', 'cash', 'XYZ')",
                    [],
                )?)
            })
            .unwrap();

        let result = ledger.list_accounts();
        assert!(
            matches!(
                result,
                Err(Error::Sqlite(rusqlite::Error::FromSqlConversionFailure(
                    3,
                    ..
                )))
            ),
            "{result:?}"
        );
    }
}
