//! Use cases for accounts: creating one, listing them, and listing them with
//! their balances.
//!
//! The `accounts` table belongs to this module. Its rows are only read and
//! written here, and only through [`Ledger::write`] and
//! [`Ledger::read_with_revision`]. Balances read the `transactions` table
//! too, but only to sum it.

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

/// A stored account with its balance, from [`Ledger::list_account_balances`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountBalance {
    pub id: AccountId,
    pub account: Account,
    /// The opening balance plus every transaction posted after its day, or,
    /// when the account has no opening balance, the sum of all its
    /// transactions (see [`OpeningBalance`]). Always in the account's own
    /// currency. Whether the account has a starting point is
    /// `account.opening_balance().is_some()`, so a view can say when the
    /// figure is only a running total.
    pub balance: Money,
}

/// The balances of every account in one currency, added up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CurrencyTotal {
    /// How many accounts are in this currency.
    pub accounts: usize,
    /// Their balances added together, in this currency.
    pub total: Money,
}

/// Every account with its balance, and the balances totalled per currency.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AccountBalances {
    /// In the order of [`Ledger::list_accounts`].
    pub accounts: Vec<AccountBalance>,
    /// One total for each currency that has an account, ordered by currency
    /// code. Amounts in different currencies are never added together, so
    /// there is no grand total.
    pub totals: Vec<CurrencyTotal>,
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
        let row = NewAccount::new(account);
        self.write(|tx| row.insert(tx))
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

    /// Every account with its balance, in the order of
    /// [`list_accounts`](Self::list_accounts), plus one total per currency,
    /// with the [`Revision`] they were read at.
    ///
    /// SQL sums each account's transactions, using the index on
    /// `(account_id, posted)`, so no transaction is loaded. An account's
    /// balance is its opening balance plus the transactions posted after the
    /// opening day; transactions on or before that day are already in the
    /// opening balance. Without an opening balance it is the sum of all its
    /// transactions.
    ///
    /// Fails with [`Error::BalanceOverflow`] if a balance or a currency's
    /// total doesn't fit in an `i64` of minor units. SQLite reports a sum of
    /// transactions that overflows on its own as [`Error::Sqlite`].
    pub fn list_account_balances(&self) -> Result<(Revision, AccountBalances)> {
        self.read_with_revision(|conn: &Connection| {
            let mut statement = conn.prepare(
                "SELECT a.id, a.name, a.kind, a.currency,
                        a.opening_balance_minor, a.opening_balance_on,
                        (SELECT SUM(t.amount_minor)
                         FROM transactions t
                         WHERE t.account_id = a.id
                           AND (a.opening_balance_on IS NULL
                                OR t.posted > a.opening_balance_on))
                 FROM accounts a
                 ORDER BY a.name_key, a.id",
            )?;
            let rows = statement.query_map([], |row| {
                Ok((stored_account(row)?, row.get::<_, Option<i64>>(6)?))
            })?;
            let mut accounts = Vec::new();
            for row in rows {
                let (stored, sum) = row?;
                accounts.push(with_balance(stored, sum.unwrap_or(0))?);
            }
            let totals = totals(&accounts)?;
            Ok(AccountBalances { accounts, totals })
        })
    }
}

/// `stored` with its balance: its opening balance, if any, plus `sum`, the
/// minor units of the transactions that count towards it.
fn with_balance(stored: StoredAccount, sum: i64) -> Result<AccountBalance> {
    let currency = stored.account.currency();
    let opening = stored
        .account
        .opening_balance()
        .map_or(0, |opening| opening.amount.minor());
    let minor = opening
        .checked_add(sum)
        .ok_or(Error::BalanceOverflow(currency))?;
    Ok(AccountBalance {
        id: stored.id,
        account: stored.account,
        balance: Money::from_minor(minor, currency),
    })
}

/// The balances of `accounts` added up per currency, ordered by currency
/// code. Each total only ever adds amounts in its own currency.
fn totals(accounts: &[AccountBalance]) -> Result<Vec<CurrencyTotal>> {
    let mut totals: Vec<CurrencyTotal> = Vec::new();
    for account in accounts {
        let currency = account.balance.currency();
        match totals
            .iter_mut()
            .find(|total| total.total.currency() == currency)
        {
            Some(total) => {
                total.accounts += 1;
                total.total = total
                    .total
                    .checked_add(account.balance)
                    .map_err(|_| Error::BalanceOverflow(currency))?;
            }
            None => totals.push(CurrencyTotal {
                accounts: 1,
                total: account.balance,
            }),
        }
    }
    totals.sort_by(|a, b| a.total.currency().code().cmp(b.total.currency().code()));
    Ok(totals)
}

/// An account ready to be stored: everything [`Ledger::create_account`]
/// works out before its write starts, so the write itself only checks the
/// name and inserts. Shared with importing into a new account, so both store
/// an account by the same rules.
pub(crate) struct NewAccount<'a> {
    account: &'a Account,
    key: String,
    opening_minor: Option<i64>,
    opening_on: Option<String>,
}

impl<'a> NewAccount<'a> {
    pub(crate) fn new(account: &'a Account) -> Self {
        let opening = account.opening_balance();
        NewAccount {
            account,
            key: name_key(account.name()),
            opening_minor: opening.map(|balance| balance.amount.minor()),
            opening_on: opening.map(|balance| balance.on.to_iso_string()),
        }
    }

    /// Stores the account inside `tx` and returns its id, or fails with
    /// [`Error::DuplicateAccountName`] as [`Ledger::create_account`] does.
    pub(crate) fn insert(&self, tx: &Transaction<'_>) -> Result<AccountId> {
        let account = self.account;
        if let Some(existing) = name_taken(tx, &self.key)? {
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
                self.key,
                account.kind().code(),
                account.currency().code(),
                self.opening_minor,
                self.opening_on,
            ],
        )?;
        Ok(AccountId(tx.last_insert_rowid()))
    }
}

/// The text that must be unique among account names, and among category
/// names. Two names are the same name when their keys are equal. Stored in
/// each table's `name_key`.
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
/// 4. Each run of whitespace is collapsed to one space. `Account` and
///    `CategoryName` have already trimmed the ends.
///
/// `Account::new` and `CategoryName::new` refuse control and invisible
/// characters, so the key never has to drop them.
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
pub(crate) fn name_key(name: &str) -> String {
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

    /// A transaction of `minor` units of `code` on `posted`, with a
    /// fingerprint made unique by `n`.
    fn transaction(posted: &str, minor: i64, code: &str, n: usize) -> stacktite_core::Transaction {
        stacktite_core::Transaction {
            posted: Date::from_iso(posted).unwrap(),
            amount: Money::from_minor(minor, currency(code)),
            payee: "Shop".to_owned(),
            memo: None,
            fingerprint: stacktite_core::Fingerprint::from_text(format!("{posted}|{minor}|{n}")),
            bank_transaction_id: None,
        }
    }

    /// Stores `account` with `transactions`, given as (posted, minor units).
    fn account_with(ledger: &Ledger, account: &Account, transactions: &[(&str, i64)]) -> AccountId {
        let id = ledger.create_account(account).unwrap();
        let code = account.currency().code().to_owned();
        let transactions: Vec<_> = transactions
            .iter()
            .enumerate()
            .map(|(n, &(posted, minor))| transaction(posted, minor, &code, n))
            .collect();
        ledger
            .write(|tx| crate::transactions::insert_transactions(tx, id, None, &transactions))
            .unwrap();
        id
    }

    fn with_opening(name: &str, code: &str, minor: i64, on: &str) -> Account {
        let c = currency(code);
        let opening = OpeningBalance {
            amount: Money::from_minor(minor, c),
            on: Date::from_iso(on).unwrap(),
        };
        Account::new(name, AccountKind::Current, c, Some(opening)).unwrap()
    }

    fn balances(ledger: &Ledger) -> AccountBalances {
        ledger.list_account_balances().unwrap().1
    }

    #[test]
    fn no_accounts_have_no_balances_and_no_totals() {
        let ledger = Ledger::open_in_memory().unwrap();
        assert_eq!(balances(&ledger), AccountBalances::default());
    }

    #[test]
    fn a_balance_is_the_opening_balance_plus_transactions_after_its_day() {
        let ledger = Ledger::open_in_memory().unwrap();
        let id = account_with(
            &ledger,
            &with_opening("Everyday", "GBP", 100_000, "2026-11-30"),
            &[
                ("2026-11-29", -5_000), // before the opening day: already counted
                ("2026-11-30", -2_500), // on the opening day: already counted
                ("2026-12-01", -1_250),
                ("2026-12-02", 300),
            ],
        );

        let listed = balances(&ledger);
        assert_eq!(listed.accounts.len(), 1);
        assert_eq!(listed.accounts[0].id, id);
        assert_eq!(
            listed.accounts[0].balance,
            Money::from_minor(100_000 - 1_250 + 300, currency("GBP"))
        );
    }

    #[test]
    fn without_an_opening_balance_the_balance_sums_every_transaction() {
        let ledger = Ledger::open_in_memory().unwrap();
        account_with(
            &ledger,
            &account("Wallet", AccountKind::Cash, "GBP"),
            &[("1999-01-01", -100), ("2026-12-01", 2_000)],
        );
        let listed = balances(&ledger);
        assert_eq!(listed.accounts[0].account.opening_balance(), None);
        assert_eq!(
            listed.accounts[0].balance,
            Money::from_minor(1_900, currency("GBP"))
        );
    }

    #[test]
    fn an_account_with_no_transactions_has_its_opening_balance_or_zero() {
        let ledger = Ledger::open_in_memory().unwrap();
        ledger
            .create_account(&with_opening("Card", "GBP", -12_345, "2026-12-01"))
            .unwrap();
        ledger
            .create_account(&account("Wallet", AccountKind::Cash, "GBP"))
            .unwrap();
        let listed = balances(&ledger);
        let figures: Vec<i64> = listed.accounts.iter().map(|a| a.balance.minor()).collect();
        assert_eq!(figures, [-12_345, 0]);
    }

    #[test]
    fn balances_keep_each_accounts_currency_and_exponent() {
        let ledger = Ledger::open_in_memory().unwrap();
        account_with(
            &ledger,
            &with_opening("A yen", "JPY", 1_000, "2026-01-01"),
            &[("2026-02-01", -1)],
        );
        account_with(
            &ledger,
            &with_opening("B dinar", "KWD", 1_000, "2026-01-01"),
            &[("2026-02-01", -1)],
        );
        let listed = balances(&ledger);
        let figures: Vec<String> = listed
            .accounts
            .iter()
            .map(|a| format!("{} {}", a.balance.currency(), a.balance.to_decimal_string()))
            .collect();
        assert_eq!(figures, ["JPY 999", "KWD 0.999"]);
    }

    #[test]
    fn totals_add_up_each_currency_apart_from_the_others() {
        let ledger = Ledger::open_in_memory().unwrap();
        account_with(
            &ledger,
            &with_opening("Current", "GBP", 200_000, "2026-11-30"),
            &[("2026-12-01", -50_000)],
        );
        account_with(
            &ledger,
            &with_opening("Card", "GBP", -30_000, "2026-11-30"),
            &[],
        );
        account_with(
            &ledger,
            &with_opening("Euro", "EUR", 1_000, "2026-11-30"),
            &[],
        );

        let listed = balances(&ledger);
        assert_eq!(
            listed.totals,
            [
                CurrencyTotal {
                    accounts: 1,
                    total: Money::from_minor(1_000, currency("EUR")),
                },
                CurrencyTotal {
                    accounts: 2,
                    total: Money::from_minor(120_000, currency("GBP")),
                },
            ]
        );
    }

    #[test]
    fn a_balance_too_large_to_hold_is_an_error_not_a_wrong_figure() {
        let ledger = Ledger::open_in_memory().unwrap();
        account_with(
            &ledger,
            &with_opening("Huge", "GBP", i64::MAX, "2026-01-01"),
            &[("2026-02-01", 1)],
        );
        let result = ledger.list_account_balances();
        assert!(
            matches!(result, Err(Error::BalanceOverflow(c)) if c == currency("GBP")),
            "{result:?}"
        );
    }

    #[test]
    fn a_total_too_large_to_hold_is_an_error_not_a_wrong_figure() {
        let ledger = Ledger::open_in_memory().unwrap();
        for name in ["A", "B"] {
            ledger
                .create_account(&with_opening(name, "GBP", i64::MAX, "2026-01-01"))
                .unwrap();
        }
        let result = ledger.list_account_balances();
        assert!(
            matches!(result, Err(Error::BalanceOverflow(_))),
            "{result:?}"
        );
    }

    #[test]
    fn balances_are_listed_in_account_order_with_the_revision_read_at() {
        let file = TempLedger::new();
        for ledger in [file.ledger.clone(), Ledger::open_in_memory().unwrap()] {
            for name in ["Zebra", "apple", "Banana"] {
                ledger
                    .create_account(&account(name, AccountKind::Savings, "EUR"))
                    .unwrap();
            }
            let (revision, listed) = ledger.list_account_balances().unwrap();
            assert_eq!(revision, ledger.revision().unwrap());
            let names: Vec<&str> = listed.accounts.iter().map(|a| a.account.name()).collect();
            assert_eq!(names, ["apple", "Banana", "Zebra"]);
        }
    }

    #[test]
    fn balances_see_transactions_added_by_another_process() {
        let app = TempLedger::new();
        let id = app
            .ledger
            .create_account(&account("Everyday", AccountKind::Current, "GBP"))
            .unwrap();
        let (before, _) = app.ledger.list_account_balances().unwrap();

        let mcp = Ledger::open(&app.path).unwrap();
        mcp.write(|tx| {
            crate::transactions::insert_transactions(
                tx,
                id,
                None,
                &[transaction("2026-12-01", -450, "GBP", 0)],
            )
        })
        .unwrap();

        assert_ne!(app.ledger.revision().unwrap(), before);
        assert_eq!(balances(&app.ledger).accounts[0].balance.minor(), -450);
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
