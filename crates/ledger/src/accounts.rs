//! Use cases for accounts: creating one and listing them.
//!
//! The `accounts` table belongs to this module. Its rows are only read and
//! written here, and only through [`Ledger::write`] and
//! [`Ledger::read_with_revision`].

use rusqlite::types::Type;
use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};
use stacktite_core::{Account, AccountKind, Currency, Date, Money, OpeningBalance};
use unicode_normalization::UnicodeNormalization;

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
    /// Account names are unique, ignoring case, accents written in composed or
    /// decomposed form, compatibility forms such as ligatures, and the kind
    /// and amount of whitespace between words. This fails with
    /// [`Error::DuplicateAccountName`] if a stored account's name is the same
    /// as this one in that sense; `name_key` says exactly what counts.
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

/// The text that must be unique among account names. Two names are the
/// same name when their keys are equal. Stored in `name_key`.
///
/// The key is built in four steps:
///
/// 1. NFKC normalisation. This makes a composed accent (`é`, U+00E9) and a
///    decomposed one (`e` then U+0301) the same, and also folds
///    compatibility forms: the ligature `ﬁ` becomes `fi`, full-width `Ａ`
///    becomes `A`, and a no-break space becomes a space. NFKC rather than
///    NFC because the key only has to decide whether two names would be
///    mistaken for each other, and these would be. The stored name keeps
///    what the user typed.
/// 2. Lowercasing, uppercasing, then lowercasing again, with Unicode's
///    default case mappings. Lowercasing alone leaves `ß` and `SS` apart;
///    the round trip through uppercase turns `ß` into `ss`, and makes final
///    and medial sigma (`ς`, `σ`) and dotless `ı` and `i` the same. The
///    first lowercasing is for capital sharp s (`ẞ`), which uppercases to
///    itself.
/// 3. NFKC again, because a case mapping can leave text unnormalised.
/// 4. Each run of whitespace is collapsed to one space. `Account` has
///    already trimmed the ends.
///
/// `Account::new` refuses control and invisible characters, so the key
/// never has to drop them.
///
/// Still told apart:
///
/// - Turkish dotted capital `İ` and plain `I`: `İ` lowercases to `i` plus a
///   combining dot, so `İzmir` and `Izmir` differ. Being right for Turkish
///   and for every other language at once needs to know the language, which
///   the ledger doesn't.
/// - Names that differ by a zero-width joiner or non-joiner, a variation
///   selector or a bidirectional mark, which `Account` allows.
/// - Letters that only look alike, such as Latin `a` and Cyrillic `а`.
/// - Accented and unaccented letters: `Café` and `Cafe` are two names.
///
/// The key depends on the Unicode tables of the Rust toolchain and of the
/// `unicode-normalization` crate, so it lives only here: every process
/// built from one commit agrees on it. Rows stored by an earlier build keep
/// the key that build gave them; no migration re-keys them.
fn name_key(name: &str) -> String {
    name.nfkc()
        .collect::<String>()
        .to_lowercase()
        .to_uppercase()
        .to_lowercase()
        .nfkc()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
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

    /// Asserts that `second` is refused as a duplicate of `first`, in
    /// either order.
    fn assert_same_name(first: &str, second: &str) {
        for (stored, new) in [(first, second), (second, first)] {
            let ledger = Ledger::open_in_memory().unwrap();
            ledger
                .create_account(&account(stored, AccountKind::Current, "GBP"))
                .unwrap();
            let err = ledger
                .create_account(&account(new, AccountKind::Current, "GBP"))
                .unwrap_err();
            assert!(
                matches!(
                    &err,
                    Error::DuplicateAccountName { name, existing }
                        if name == new && existing == stored
                ),
                "{stored:?} then {new:?}: {err:?}"
            );
            assert_eq!(listed(&ledger).len(), 1);
        }
    }

    /// Asserts that `first` and `second` can both be stored.
    fn assert_different_names(first: &str, second: &str) {
        let ledger = Ledger::open_in_memory().unwrap();
        for name in [first, second] {
            ledger
                .create_account(&account(name, AccountKind::Current, "GBP"))
                .unwrap_or_else(|e| panic!("{first:?} and {second:?}: {e}"));
        }
    }

    #[test]
    fn sharp_s_and_double_s_are_the_same_name() {
        assert_same_name("Straße", "STRASSE");
        assert_same_name("Straße", "strasse");
        assert_same_name("STRAẞE", "strasse");
    }

    #[test]
    fn a_ligature_and_its_letters_are_the_same_name() {
        assert_same_name("\u{fb01}nance", "FINANCE");
        assert_same_name("O\u{fb00}shore", "offshore");
    }

    #[test]
    fn full_width_letters_are_the_same_name_as_ordinary_ones() {
        assert_same_name("\u{ff21}\u{ff22}\u{ff23}", "abc");
    }

    #[test]
    fn composed_and_decomposed_accents_are_the_same_name() {
        assert_same_name("Caf\u{e9}", "Cafe\u{301}");
        assert_same_name("CAF\u{c9}", "cafe\u{301}");
        assert_same_name("\u{c5}ngstr\u{f6}m", "A\u{30a}ngstro\u{308}m");
    }

    #[test]
    fn the_kind_and_amount_of_whitespace_does_not_matter() {
        assert_same_name("My Account", "My\u{a0}Account");
        assert_same_name("My Account", "My   Account");
        assert_same_name("My Account", "My \u{3000} Account");
        assert_same_name("My Account", "My\u{2003}Account");
        // Whitespace still separates words.
        assert_different_names("My Account", "MyAccount");
    }

    #[test]
    fn final_and_medial_sigma_are_the_same_name() {
        assert_same_name("\u{3a3}\u{391}\u{3a3}", "\u{3c3}\u{3b1}\u{3c2}");
        assert_same_name("\u{3c3}\u{3b1}\u{3c3}", "\u{3c3}\u{3b1}\u{3c2}");
    }

    #[test]
    fn turkish_names_match_when_cased_the_same_way() {
        assert_same_name("\u{130}\u{15f} Bankas\u{131}", "\u{130}\u{15e} BANKASI");
        // Dotless and dotted small i are the same name...
        assert_same_name("Bankas\u{131}", "Bankasi");
    }

    #[test]
    fn dotted_capital_i_is_still_told_apart_from_plain_i() {
        // A known limit: see `name_key`.
        assert_different_names("\u{130}zmir", "Izmir");
    }

    #[test]
    fn names_that_differ_by_a_zero_width_character_cannot_both_exist() {
        let ledger = Ledger::open_in_memory().unwrap();
        ledger
            .create_account(&account("Everyday", AccountKind::Current, "GBP"))
            .unwrap();
        for name in ["Every\u{200b}day", "\u{feff}Everyday", "Every\u{2060}day"] {
            assert!(
                Account::new(name, AccountKind::Current, currency("GBP"), None).is_err(),
                "{name:?}"
            );
        }
        assert_eq!(listed(&ledger).len(), 1);
    }

    #[test]
    fn accented_and_unaccented_letters_are_different_names() {
        assert_different_names("Caf\u{e9}", "Cafe");
    }

    #[test]
    fn the_stored_name_keeps_what_the_user_typed() {
        let ledger = Ledger::open_in_memory().unwrap();
        for name in [
            "\u{fb01}nance",
            "Cafe\u{301}",
            "My\u{a0}  Account",
            "Straße",
        ] {
            ledger
                .create_account(&account(name, AccountKind::Current, "GBP"))
                .unwrap();
        }
        let mut names: Vec<String> = listed(&ledger)
            .iter()
            .map(|account| account.name().to_owned())
            .collect();
        names.sort();
        let mut expected = [
            "\u{fb01}nance",
            "Cafe\u{301}",
            "My\u{a0}  Account",
            "Straße",
        ];
        expected.sort();
        assert_eq!(names, expected);
    }

    #[test]
    fn name_keys_are_normalised_case_folded_and_collapsed() {
        assert_eq!(name_key("Stra\u{df}e"), "strasse");
        assert_eq!(name_key("Cafe\u{301}  Fund"), "caf\u{e9} fund");
        assert_eq!(name_key("\u{fb01}nance\u{a0}Pot"), "finance pot");
        assert_eq!(name_key("\u{130}zmir"), "i\u{307}zmir");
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
