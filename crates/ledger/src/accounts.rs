use std::collections::BTreeMap;

use rusqlite::types::Type;
use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};
use stacktite_core::{Account, AccountKind, Currency, Date, Money, OpeningBalance};
use unicode_normalization::UnicodeNormalization;

use crate::transfers::delete_transfers_without_a_side;
use crate::{Error, Ledger, Period, Result, Revision};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct AccountId(pub(crate) i64);

impl std::fmt::Display for AccountId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredAccount {
    pub id: AccountId,
    pub account: Account,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Figure {
    Exact(Money),
    TooLarge(Currency),
}

impl Figure {
    pub(crate) fn from_sum(minor: i128, currency: Currency) -> Self {
        match i64::try_from(minor) {
            Ok(minor) => Figure::Exact(Money::from_minor(minor, currency)),
            Err(_) => Figure::TooLarge(currency),
        }
    }

    pub fn currency(self) -> Currency {
        match self {
            Figure::Exact(money) => money.currency(),
            Figure::TooLarge(currency) => currency,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountBalance {
    pub id: AccountId,
    pub account: Account,
    pub balance: Figure,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CurrencyTotal {
    pub accounts: usize,
    pub total: Figure,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AccountBalances {
    pub accounts: Vec<AccountBalance>,
    pub totals: Vec<CurrencyTotal>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountFigures {
    pub account: AccountBalance,
    pub money_in: Figure,
    pub money_out: Figure,
    pub last_import: Option<Date>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountDetails {
    pub account: Account,
    pub contents: AccountContents,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AccountContents {
    transactions: usize,
    imports: usize,
    newest_transaction: Option<i64>,
    newest_import: Option<i64>,
    transfers: usize,
    other_sides: usize,
    named_by_transfers: usize,
    named_by_rules: usize,
}

impl AccountContents {
    pub fn transactions(&self) -> usize {
        self.transactions
    }

    pub fn imports(&self) -> usize {
        self.imports
    }

    pub fn transfers(&self) -> usize {
        self.transfers
    }

    pub fn other_sides(&self) -> usize {
        self.other_sides
    }

    pub fn named_by_transfers(&self) -> usize {
        self.named_by_transfers
    }

    pub fn named_by_rules(&self) -> usize {
        self.named_by_rules
    }
}

pub(crate) const COUNTS_TOWARDS_BALANCE: &str =
    "(a.opening_balance_on IS NULL OR t.posted > a.opening_balance_on)";

const IN_PERIOD: &str = "(?2 IS NULL OR t.posted BETWEEN ?2 AND ?3)";

impl Ledger {
    pub fn create_account(&self, account: &Account) -> Result<AccountId> {
        let row = AccountRow::new(account);
        self.write(|tx| row.insert(tx))
    }

    pub fn account_details(&self, account: AccountId) -> Result<(Revision, AccountDetails)> {
        self.read_with_revision(|conn: &Connection| {
            Ok(AccountDetails {
                account: find_account(conn, account)?,
                contents: count_contents(conn, account)?,
            })
        })
    }

    pub fn update_account(&self, id: AccountId, shown: &Account, edited: &Account) -> Result<()> {
        let row = AccountRow::new(edited);
        self.write(|tx| {
            let stored = find_account(tx, id)?;
            if edited.currency() != stored.currency() {
                return Err(Error::AccountCurrencyFixed {
                    account: stored.currency(),
                    given: edited.currency(),
                });
            }
            if stored != *shown {
                return Err(Error::AccountChanged);
            }
            row.update(tx, id)
        })
    }

    pub fn delete_account(&self, id: AccountId, confirmed: &AccountContents) -> Result<()> {
        self.write(|tx| {
            find_account(tx, id)?;
            if count_contents(tx, id)? != *confirmed {
                return Err(Error::AccountContentsChanged);
            }
            for step in [
                "DELETE FROM dismissed_transfers
                 WHERE money_out_id IN (SELECT id FROM transactions WHERE account_id = ?1)",
                "DELETE FROM dismissed_transfers
                 WHERE money_in_id IN (SELECT id FROM transactions WHERE account_id = ?1)",
                "UPDATE transfers SET other_account_id = NULL WHERE other_account_id = ?1",
                "UPDATE rules SET other_account_id = NULL WHERE other_account_id = ?1",
                "DELETE FROM transactions WHERE account_id = ?1",
            ] {
                tx.execute(step, [id.0])?;
            }
            delete_transfers_without_a_side(tx)?;
            for delete in [
                "DELETE FROM imports WHERE account_id = ?1",
                "DELETE FROM csv_mappings WHERE account_id = ?1",
                "DELETE FROM recurring_payments WHERE account_id = ?1",
                "DELETE FROM accounts WHERE id = ?1",
            ] {
                tx.execute(delete, [id.0])?;
            }
            Ok(())
        })
    }

    pub fn list_accounts(&self) -> Result<(Revision, Vec<StoredAccount>)> {
        self.read_with_revision(all_accounts)
    }

    pub fn list_account_balances(&self) -> Result<(Revision, AccountBalances)> {
        self.read_with_revision(|conn: &Connection| {
            let mut statement = conn.prepare(&balances_query())?;
            let rows = statement.query_map([], |row| {
                let stored = stored_account(row)?;
                let minor = balance_minor(&stored.account, read_sum(row, 6)?);
                Ok((stored, minor))
            })?;
            let mut accounts = Vec::new();
            let mut totals: BTreeMap<String, (Currency, usize, i128)> = BTreeMap::new();
            for row in rows {
                let (stored, minor) = row?;
                let currency = stored.account.currency();
                let (_, count, sum) = totals
                    .entry(currency.code().to_owned())
                    .or_insert((currency, 0, 0));
                *count += 1;
                *sum += minor;
                accounts.push(with_balance(stored, minor));
            }
            let totals = totals
                .into_values()
                .map(|(currency, accounts, sum)| CurrencyTotal {
                    accounts,
                    total: Figure::from_sum(sum, currency),
                })
                .collect();
            Ok(AccountBalances { accounts, totals })
        })
    }

    pub fn account_figures(
        &self,
        account: AccountId,
        period: Option<Period>,
    ) -> Result<(Revision, AccountFigures)> {
        let first = period.map(|period| period.first().to_iso_string());
        let last = period.map(|period| period.last().to_iso_string());
        self.read_with_revision(|conn: &Connection| {
            conn.query_row(&figures_query(), params![account.0, first, last], |row| {
                let stored = stored_account(row)?;
                let currency = stored.account.currency();
                let minor = balance_minor(&stored.account, read_sum(row, 6)?);
                let last_import = row
                    .get::<_, Option<String>>(12)?
                    .map(|on| Date::from_iso(&on))
                    .transpose()
                    .map_err(|e| {
                        rusqlite::Error::FromSqlConversionFailure(12, Type::Text, e.into())
                    })?;
                Ok(AccountFigures {
                    account: with_balance(stored, minor),
                    money_in: Figure::from_sum(read_sum(row, 8)?, currency),
                    money_out: Figure::from_sum(read_sum(row, 10)?, currency),
                    last_import,
                })
            })
            .optional()?
            .ok_or(Error::UnknownAccount(account))
        })
    }
}

pub(crate) fn all_accounts(conn: &Connection) -> Result<Vec<StoredAccount>> {
    let mut statement = conn.prepare(
        "SELECT id, name, kind, currency, opening_balance_minor, opening_balance_on
         FROM accounts
         ORDER BY name_key, id",
    )?;
    let rows = statement.query_map([], stored_account)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn balances_query() -> String {
    format!(
        "SELECT a.id, a.name, a.kind, a.currency,
                a.opening_balance_minor, a.opening_balance_on, {}
         FROM accounts a
         LEFT JOIN transactions t ON t.account_id = a.id AND {COUNTS_TOWARDS_BALANCE}
         GROUP BY a.id
         ORDER BY a.name_key, a.id",
        exact_sum("t.amount_minor")
    )
}

fn figures_query() -> String {
    format!(
        "SELECT a.id, a.name, a.kind, a.currency,
                a.opening_balance_minor, a.opening_balance_on,
                {}, {}, {},
                (SELECT date(i.imported_at, 'localtime')
                 FROM imports i
                 WHERE i.account_id = a.id
                 ORDER BY i.id DESC
                 LIMIT 1)
         FROM accounts a
         LEFT JOIN transactions t ON t.account_id = a.id
         WHERE a.id = ?1
         GROUP BY a.id",
        exact_sum(&format!(
            "CASE WHEN {COUNTS_TOWARDS_BALANCE} THEN t.amount_minor END"
        )),
        exact_sum(&format!(
            "CASE WHEN {IN_PERIOD} THEN max(t.amount_minor, 0) END"
        )),
        exact_sum(&format!(
            "CASE WHEN {IN_PERIOD} THEN min(t.amount_minor, 0) END"
        )),
    )
}

pub(crate) fn exact_sum(minor: &str) -> String {
    format!("SUM(({minor}) >> 32), SUM(({minor}) & 0xFFFFFFFF)")
}

pub(crate) fn read_sum(row: &Row<'_>, column: usize) -> rusqlite::Result<i128> {
    let high: Option<i64> = row.get(column)?;
    let low: Option<i64> = row.get(column + 1)?;
    Ok((i128::from(high.unwrap_or(0)) << 32) + i128::from(low.unwrap_or(0)))
}

pub(crate) fn balance_minor(account: &Account, sum: i128) -> i128 {
    let opening = account
        .opening_balance()
        .map_or(0, |opening| opening.amount.minor());
    i128::from(opening) + sum
}

fn with_balance(stored: StoredAccount, minor: i128) -> AccountBalance {
    AccountBalance {
        id: stored.id,
        balance: Figure::from_sum(minor, stored.account.currency()),
        account: stored.account,
    }
}

pub(crate) struct AccountRow<'a> {
    account: &'a Account,
    key: String,
    opening_minor: Option<i64>,
    opening_on: Option<String>,
}

impl<'a> AccountRow<'a> {
    pub(crate) fn new(account: &'a Account) -> Self {
        let opening = account.opening_balance();
        AccountRow {
            account,
            key: name_key(account.name()),
            opening_minor: opening.map(|balance| balance.amount.minor()),
            opening_on: opening.map(|balance| balance.on.to_iso_string()),
        }
    }

    pub(crate) fn insert(&self, tx: &Transaction<'_>) -> Result<AccountId> {
        let account = self.account;
        self.refuse_taken_name(tx, None)?;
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

    fn update(&self, tx: &Transaction<'_>, id: AccountId) -> Result<()> {
        self.refuse_taken_name(tx, Some(id))?;
        tx.execute(
            "UPDATE accounts
             SET name = ?2, name_key = ?3, kind = ?4,
                 opening_balance_minor = ?5, opening_balance_on = ?6
             WHERE id = ?1",
            params![
                id.0,
                self.account.name(),
                self.key,
                self.account.kind().code(),
                self.opening_minor,
                self.opening_on,
            ],
        )?;
        Ok(())
    }

    fn refuse_taken_name(
        &self,
        tx: &Transaction<'_>,
        by_other_than: Option<AccountId>,
    ) -> Result<()> {
        let taken = tx
            .query_row(
                "SELECT name FROM accounts WHERE name_key = ?1 AND id IS NOT ?2",
                params![self.key, by_other_than.map(|id| id.0)],
                |row| row.get(0),
            )
            .optional()?;
        match taken {
            Some(existing) => Err(Error::DuplicateAccountName {
                name: self.account.name().to_owned(),
                existing,
            }),
            None => Ok(()),
        }
    }
}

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

pub(crate) fn find_account(conn: &Connection, id: AccountId) -> Result<Account> {
    let stored = conn
        .query_row(
            "SELECT id, name, kind, currency, opening_balance_minor, opening_balance_on
             FROM accounts
             WHERE id = ?1",
            [id.0],
            stored_account,
        )
        .optional()?
        .ok_or(Error::UnknownAccount(id))?;
    Ok(stored.account)
}

fn count_contents(conn: &Connection, id: AccountId) -> Result<AccountContents> {
    let count = |sql: &str| {
        conn.query_row(sql, [id.0], |row| {
            let count: i64 = row.get(0)?;
            Ok((usize::try_from(count).unwrap_or(usize::MAX), row.get(1)?))
        })
    };
    let (transactions, newest_transaction) =
        count("SELECT count(*), max(id) FROM transactions WHERE account_id = ?1")?;
    let (imports, newest_import) =
        count("SELECT count(*), max(id) FROM imports WHERE account_id = ?1")?;
    let (transfers, other_sides, named_by_transfers) =
        conn.query_row(TRANSFERS_TOUCHED, [id.0], |row| {
            let count = |column| -> rusqlite::Result<usize> {
                let count: i64 = row.get(column)?;
                Ok(usize::try_from(count).unwrap_or(usize::MAX))
            };
            Ok((count(0)?, count(1)?, count(2)?))
        })?;
    let named_by_rules: i64 = conn.query_row(
        "SELECT count(*) FROM rules WHERE other_account_id = ?1",
        [id.0],
        |row| row.get(0),
    )?;
    Ok(AccountContents {
        transactions,
        imports,
        newest_transaction,
        newest_import,
        transfers,
        other_sides,
        named_by_transfers,
        named_by_rules: usize::try_from(named_by_rules).unwrap_or(usize::MAX),
    })
}

const TRANSFERS_TOUCHED: &str = "SELECT count(*), count(o.id),
        (SELECT count(*) FROM transfers WHERE other_account_id = ?1)
     FROM transactions t
     LEFT JOIN transactions o ON o.transfer_id = t.transfer_id AND o.id <> t.id
     WHERE t.account_id = ?1 AND t.transfer_id IS NOT NULL";

pub(crate) fn stored_account(row: &Row<'_>) -> rusqlite::Result<StoredAccount> {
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
        assert_same_name("Bankas\u{131}", "Bankasi");
    }

    #[test]
    fn dotted_capital_i_is_still_told_apart_from_plain_i() {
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

    fn exact(figure: Figure) -> Money {
        match figure {
            Figure::Exact(money) => money,
            Figure::TooLarge(currency) => panic!("a figure in {currency} is too large"),
        }
    }

    fn minor(figure: Figure) -> i64 {
        exact(figure).minor()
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
                ("2026-11-29", -5_000),
                ("2026-11-30", -2_500),
                ("2026-12-01", -1_250),
                ("2026-12-02", 300),
            ],
        );

        let listed = balances(&ledger);
        assert_eq!(listed.accounts.len(), 1);
        assert_eq!(listed.accounts[0].id, id);
        assert_eq!(
            exact(listed.accounts[0].balance),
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
            exact(listed.accounts[0].balance),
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
        let figures: Vec<i64> = listed.accounts.iter().map(|a| minor(a.balance)).collect();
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
            .map(|a| exact(a.balance))
            .map(|balance| format!("{} {}", balance.currency(), balance.to_decimal_string()))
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
                    total: Figure::Exact(Money::from_minor(1_000, currency("EUR"))),
                },
                CurrencyTotal {
                    accounts: 2,
                    total: Figure::Exact(Money::from_minor(120_000, currency("GBP"))),
                },
            ]
        );
    }

    #[test]
    fn a_balance_too_large_to_hold_is_marked_and_leaves_other_accounts_alone() {
        let ledger = Ledger::open_in_memory().unwrap();
        let gbp = currency("GBP");
        let opening = account_with(
            &ledger,
            &with_opening("A opening", "GBP", i64::MAX, "2026-01-01"),
            &[("2026-02-01", 1)],
        );
        let summed = account_with(
            &ledger,
            &account("B summed", AccountKind::Cash, "GBP"),
            &[("2026-02-01", i64::MIN), ("2026-02-02", -1)],
        );
        account_with(
            &ledger,
            &account("C fine", AccountKind::Cash, "EUR"),
            &[("2026-02-01", -450)],
        );

        let listed = balances(&ledger);
        let shown: Vec<Figure> = listed.accounts.iter().map(|a| a.balance).collect();
        let fine = Figure::Exact(Money::from_minor(-450, currency("EUR")));
        assert_eq!(shown, [Figure::TooLarge(gbp), Figure::TooLarge(gbp), fine]);
        assert_eq!(listed.totals[0].total, fine);

        assert_eq!(
            figures(&ledger, opening).account.balance,
            Figure::TooLarge(gbp)
        );
        let summed = figures(&ledger, summed);
        assert_eq!(summed.account.balance, Figure::TooLarge(gbp));
        assert_eq!(summed.money_in, Figure::Exact(Money::from_minor(0, gbp)));
        assert_eq!(summed.money_out, Figure::TooLarge(gbp));
    }

    #[test]
    fn a_sum_that_overflows_on_the_way_but_fits_at_the_end_is_exact() {
        let ledger = Ledger::open_in_memory().unwrap();
        let gbp = currency("GBP");
        let id = account_with(
            &ledger,
            &account("Everyday", AccountKind::Current, "GBP"),
            &[
                ("2026-02-01", i64::MAX),
                ("2026-02-02", 5),
                ("2026-02-03", -i64::MAX),
            ],
        );
        let five = Figure::Exact(Money::from_minor(5, gbp));
        assert_eq!(balances(&ledger).accounts[0].balance, five);
        assert_eq!(figures(&ledger, id).account.balance, five);
        assert_eq!(figures(&ledger, id).money_in, Figure::TooLarge(gbp));
    }

    #[test]
    fn a_total_too_large_to_hold_is_marked_and_its_accounts_keep_their_balances() {
        let ledger = Ledger::open_in_memory().unwrap();
        for name in ["A", "B"] {
            ledger
                .create_account(&with_opening(name, "GBP", i64::MAX, "2026-01-01"))
                .unwrap();
        }
        let listed = balances(&ledger);
        assert_eq!(
            listed.totals,
            [CurrencyTotal {
                accounts: 2,
                total: Figure::TooLarge(currency("GBP")),
            }]
        );
        for account in listed.accounts {
            assert_eq!(minor(account.balance), i64::MAX);
        }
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
        assert_eq!(minor(balances(&app.ledger).accounts[0].balance), -450);
    }

    #[test]
    fn balances_and_figures_add_up_amounts_without_reading_the_transactions_table() {
        let ledger = Ledger::open_in_memory().unwrap();
        for (sql, values) in [
            (balances_query(), vec![]),
            (figures_query(), vec![Some(1), None, None]),
        ] {
            let plan: Vec<String> = ledger
                .read(|conn| {
                    let mut statement = conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}"))?;
                    let rows = statement
                        .query_map(rusqlite::params_from_iter(&values), |row| row.get(3))?;
                    Ok(rows.collect::<rusqlite::Result<_>>()?)
                })
                .unwrap();
            let transactions: Vec<&String> = plan
                .iter()
                .filter(|step| step.split_whitespace().nth(1) == Some("t"))
                .collect();
            assert!(
                matches!(transactions[..], [step] if step.starts_with(
                    "SEARCH t USING COVERING INDEX transactions_account_posted_amount "
                )),
                "{sql}: {plan:?}"
            );
        }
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

    fn figures(ledger: &Ledger, account: AccountId) -> AccountFigures {
        ledger.account_figures(account, None).unwrap().1
    }

    #[test]
    fn figures_split_money_in_from_money_out_for_one_account_only() {
        let ledger = Ledger::open_in_memory().unwrap();
        let everyday = account_with(
            &ledger,
            &account("Everyday", AccountKind::Current, "GBP"),
            &[
                ("2026-12-01", 10_000),
                ("2026-12-02", -450),
                ("2026-12-03", 0),
                ("2026-12-04", -50),
                ("2026-12-05", 25),
            ],
        );
        account_with(
            &ledger,
            &account("Savings", AccountKind::Savings, "GBP"),
            &[("2026-12-01", 7), ("2026-12-01", -7)],
        );

        let figures = figures(&ledger, everyday);
        assert_eq!(figures.account.id, everyday);
        assert_eq!(minor(figures.account.balance), 9_525);
        assert_eq!(minor(figures.money_in), 10_025);
        assert_eq!(minor(figures.money_out), -500);
        assert_eq!(figures.last_import, None);
    }

    #[test]
    fn figures_give_the_same_balance_as_the_accounts_list() {
        let ledger = Ledger::open_in_memory().unwrap();
        let days = [("2025-12-31", -5), ("2026-01-01", -7), ("2026-02-01", -11)];
        account_with(
            &ledger,
            &with_opening("A yen", "JPY", 1_000, "2026-01-01"),
            &days,
        );
        account_with(
            &ledger,
            &with_opening("B dinar", "KWD", -1_000, "2026-01-01"),
            &days,
        );
        account_with(
            &ledger,
            &account("C no start", AccountKind::Cash, "GBP"),
            &days,
        );
        account_with(
            &ledger,
            &with_opening("D empty", "EUR", 42, "2026-01-01"),
            &[],
        );

        for listed in balances(&ledger).accounts {
            assert_eq!(figures(&ledger, listed.id).account, listed);
        }
    }

    #[test]
    fn money_out_counts_transactions_the_opening_balance_already_includes() {
        let ledger = Ledger::open_in_memory().unwrap();
        let id = account_with(
            &ledger,
            &with_opening("Everyday", "GBP", 1_000, "2026-01-01"),
            &[("2025-12-31", -5), ("2026-02-01", -11)],
        );
        let figures = figures(&ledger, id);
        assert_eq!(minor(figures.account.balance), 989);
        assert_eq!(minor(figures.money_out), -16);
    }

    #[test]
    fn a_period_limits_money_in_and_out_but_not_the_balance() {
        let ledger = Ledger::open_in_memory().unwrap();
        let id = account_with(
            &ledger,
            &with_opening("Everyday", "GBP", 1_000, "2026-10-15"),
            &[
                ("2026-10-31", -1),
                ("2026-11-01", -20),
                ("2026-11-30", 300),
                ("2026-12-01", 4_000),
            ],
        );
        let november = Period::new(
            Date::new(2026, 11, 1).unwrap(),
            Date::new(2026, 11, 30).unwrap(),
        )
        .unwrap();

        let (_, november) = ledger.account_figures(id, Some(november)).unwrap();
        let ever = figures(&ledger, id);

        assert_eq!(minor(november.money_in), 300);
        assert_eq!(minor(november.money_out), -20);
        assert_eq!(minor(november.account.balance), 5_279);
        assert_eq!(november.account, ever.account);
        assert_eq!(minor(ever.money_in), 4_300);
        assert_eq!(minor(ever.money_out), -21);
    }

    #[test]
    fn the_last_import_is_the_accounts_latest_and_not_another_accounts() {
        let ledger = Ledger::open_in_memory().unwrap();
        let everyday = ledger
            .create_account(&account("Everyday", AccountKind::Current, "GBP"))
            .unwrap();
        let savings = ledger
            .create_account(&account("Savings", AccountKind::Savings, "GBP"))
            .unwrap();
        ledger
            .write(|tx| {
                for (account, at) in [
                    (everyday, "2026-11-02T12:00:00Z"),
                    (everyday, "2026-12-11T12:00:00Z"),
                    (savings, "2026-12-20T12:00:00Z"),
                ] {
                    tx.execute(
                        "INSERT INTO imports (account_id, imported_at, file_name, added, skipped)
                         VALUES (?1, ?2, 'synthetic.csv', 0, 0)",
                        params![account.0, at],
                    )?;
                }
                Ok(())
            })
            .unwrap();

        let day = |id| figures(&ledger, id).last_import.unwrap();
        let near = |day: Date, expected: [u8; 2]| {
            assert_eq!((day.year(), day.month()), (2026, 12));
            assert!(expected.contains(&day.day()), "{day:?}");
        };
        near(day(everyday), [11, 12]);
        near(day(savings), [20, 21]);
    }

    #[test]
    fn figures_come_with_the_revision_read_at() {
        let file = TempLedger::new();
        for ledger in [file.ledger.clone(), Ledger::open_in_memory().unwrap()] {
            let id = ledger
                .create_account(&account("Everyday", AccountKind::Current, "GBP"))
                .unwrap();
            let (revision, _) = ledger.account_figures(id, None).unwrap();
            assert_eq!(revision, ledger.revision().unwrap());
        }
    }

    #[test]
    fn an_unknown_account_has_no_figures() {
        let ledger = Ledger::open_in_memory().unwrap();
        let missing = AccountId(42);
        let result = ledger.account_figures(missing, None);
        assert!(
            matches!(result, Err(Error::UnknownAccount(id)) if id == missing),
            "{result:?}"
        );
    }

    fn details(ledger: &Ledger, id: AccountId) -> AccountDetails {
        ledger.account_details(id).unwrap().1
    }

    fn edit(ledger: &Ledger, id: AccountId, edited: &Account) -> Result<()> {
        let shown = details(ledger, id).account;
        ledger.update_account(id, &shown, edited)
    }

    fn import(ledger: &Ledger, account: AccountId, days: &[u8]) -> crate::ImportId {
        let code = details(ledger, account).account.currency();
        let lines: Vec<_> = days
            .iter()
            .map(|&day| stacktite_core::StatementLine {
                posted: Date::new(2026, 12, day).unwrap(),
                amount: Money::from_minor(-450, code),
                payee: "Shop".to_owned(),
                memo: None,
                bank_transaction_id: None,
            })
            .collect();
        let prints = days
            .iter()
            .map(|day| stacktite_core::Fingerprint::from_text(format!("synthetic {day}|0")))
            .collect();
        let statement = stacktite_core::Statement::new(
            stacktite_core::StatementAccount::default(),
            lines,
            prints,
        )
        .unwrap();
        let mapping = stacktite_core::CsvMapping {
            delimiter: stacktite_core::CsvDelimiter::Comma,
            header_rows: 1,
            date_column: 0,
            date_order: stacktite_core::DateOrder::DayMonthYear,
            amount: stacktite_core::AmountColumns::Signed(1),
            money_out: stacktite_core::MoneyOut::Negative,
            decimal_separator: stacktite_core::DecimalSeparator::Point,
            payee_column: 2,
            memo_column: None,
            pending: None,
            transaction_id_column: None,
        };
        let source = crate::ImportSource::csv("synthetic.csv", mapping);
        let preview = ledger
            .preview_import(crate::ImportTarget::Account(account), statement, source)
            .unwrap();
        ledger.commit_import(&preview).unwrap().import
    }

    fn rows_referring_to(ledger: &Ledger, account: AccountId) -> Vec<(String, i64)> {
        ledger
            .read(|conn| {
                let mut references = conn.prepare(
                    "SELECT m.name, f.\"from\"
                     FROM sqlite_schema m, pragma_foreign_key_list(m.name) f
                     WHERE m.type = 'table' AND f.\"table\" = 'accounts'
                     ORDER BY m.name",
                )?;
                let references: Vec<(String, String)> = references
                    .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
                    .collect::<rusqlite::Result<_>>()?;
                references
                    .into_iter()
                    .map(|(table, column)| {
                        let rows = conn.query_row(
                            &format!("SELECT count(*) FROM {table} WHERE {column} = ?1"),
                            [account.0],
                            |row| row.get(0),
                        )?;
                        Ok((table, rows))
                    })
                    .collect()
            })
            .unwrap()
    }

    #[test]
    fn an_edit_changes_the_name_kind_and_opening_balance_together() {
        let file = TempLedger::new();
        for ledger in [file.ledger.clone(), Ledger::open_in_memory().unwrap()] {
            let id = account_with(
                &ledger,
                &account("Everday", AccountKind::Current, "GBP"),
                &[("2026-11-30", -5), ("2026-12-01", -7)],
            );
            let gbp = currency("GBP");
            let opening = OpeningBalance {
                amount: Money::from_minor(-1_000, gbp),
                on: Date::new(2026, 11, 30).unwrap(),
            };
            let edited =
                Account::new("Everyday", AccountKind::CreditCard, gbp, Some(opening)).unwrap();

            edit(&ledger, id, &edited).unwrap();

            let (_, accounts) = ledger.list_accounts().unwrap();
            assert_eq!(
                accounts,
                [StoredAccount {
                    id,
                    account: edited
                }]
            );
            assert_eq!(minor(balances(&ledger).accounts[0].balance), -1_007);
        }
    }

    #[test]
    fn an_opening_balance_can_be_added_changed_and_removed_in_any_currency() {
        let ledger = Ledger::open_in_memory().unwrap();
        for code in ["GBP", "JPY", "KWD"] {
            let id = account_with(
                &ledger,
                &account(code, AccountKind::Current, code),
                &[("2026-12-01", -7)],
            );
            for (opening, balance) in [(Some(1_050), 1_043), (Some(-3), -10), (Some(0), -7)] {
                let edited = with_opening(code, code, opening.unwrap(), "2026-11-30");
                edit(&ledger, id, &edited).unwrap();
                assert_eq!(details(&ledger, id).account, edited);
                assert_eq!(
                    minor(figures(&ledger, id).account.balance),
                    balance,
                    "{code}"
                );
            }
            let without = account(code, AccountKind::Current, code);
            edit(&ledger, id, &without).unwrap();
            assert_eq!(details(&ledger, id).account.opening_balance(), None);
            assert_eq!(minor(figures(&ledger, id).account.balance), -7, "{code}");
        }
    }

    #[test]
    fn an_account_keeps_its_own_name_or_changes_only_its_case() {
        let ledger = Ledger::open_in_memory().unwrap();
        let id = ledger
            .create_account(&account("Straße", AccountKind::Current, "GBP"))
            .unwrap();
        for name in ["Straße", "STRASSE", "straße"] {
            edit(&ledger, id, &account(name, AccountKind::Savings, "GBP")).unwrap();
            assert_eq!(listed(&ledger)[0].name(), name);
        }
        assert!(
            ledger
                .create_account(&account("Strasse", AccountKind::Cash, "GBP"))
                .is_err()
        );
    }

    #[test]
    fn an_edit_refuses_another_accounts_name_and_changes_nothing() {
        let ledger = Ledger::open_in_memory().unwrap();
        ledger
            .create_account(&account("Everyday", AccountKind::Current, "GBP"))
            .unwrap();
        let saver = account("Saver", AccountKind::Savings, "GBP");
        let id = ledger.create_account(&saver).unwrap();

        let result = edit(
            &ledger,
            id,
            &account("EVERY\u{ff24}AY", AccountKind::Cash, "GBP"),
        );

        assert!(
            matches!(
                &result,
                Err(Error::DuplicateAccountName { existing, .. }) if existing == "Everyday"
            ),
            "{result:?}"
        );
        assert_eq!(details(&ledger, id).account, saver);
    }

    #[test]
    fn a_name_an_edit_gave_up_can_be_used_again() {
        let ledger = Ledger::open_in_memory().unwrap();
        let everyday = account("Everyday", AccountKind::Current, "GBP");
        let id = ledger.create_account(&everyday).unwrap();
        edit(
            &ledger,
            id,
            &account("Old everyday", AccountKind::Current, "GBP"),
        )
        .unwrap();
        ledger.create_account(&everyday).unwrap();
        assert_eq!(listed(&ledger).len(), 2);
    }

    #[test]
    fn an_edit_cannot_change_the_currency() {
        let ledger = Ledger::open_in_memory().unwrap();
        let gbp = account("Everyday", AccountKind::Current, "GBP");
        let id = ledger.create_account(&gbp).unwrap();
        let result = edit(
            &ledger,
            id,
            &account("Everyday", AccountKind::Current, "EUR"),
        );
        assert!(
            matches!(result, Err(Error::AccountCurrencyFixed { .. })),
            "{result:?}"
        );
        assert_eq!(details(&ledger, id).account, gbp);
    }

    #[test]
    fn an_edit_does_not_overwrite_a_change_the_user_never_saw() {
        let app = TempLedger::new();
        let shown = account("Everyday", AccountKind::Current, "GBP");
        let id = app.ledger.create_account(&shown).unwrap();
        let theirs = with_opening("Everyday", "GBP", 5_000, "2026-11-30");
        let other = Ledger::open(&app.path).unwrap();
        other.update_account(id, &shown, &theirs).unwrap();

        let result =
            app.ledger
                .update_account(id, &shown, &account("Joint", AccountKind::Current, "GBP"));

        assert!(matches!(result, Err(Error::AccountChanged)), "{result:?}");
        assert_eq!(details(&app.ledger, id).account, theirs);
    }

    #[test]
    fn details_count_only_the_accounts_own_transactions_and_imports() {
        let file = TempLedger::new();
        for ledger in [file.ledger.clone(), Ledger::open_in_memory().unwrap()] {
            let everyday = ledger
                .create_account(&account("Everyday", AccountKind::Current, "GBP"))
                .unwrap();
            let saver = ledger
                .create_account(&account("Saver", AccountKind::Savings, "EUR"))
                .unwrap();
            import(&ledger, everyday, &[1, 2, 3]);
            import(&ledger, everyday, &[3, 4]);
            import(&ledger, saver, &[1]);

            let (revision, everyday) = ledger.account_details(everyday).unwrap();
            assert_eq!(revision, ledger.revision().unwrap());
            assert_eq!(everyday.account.name(), "Everyday");
            assert_eq!(
                (
                    everyday.contents.transactions(),
                    everyday.contents.imports()
                ),
                (4, 2)
            );
        }
    }

    #[test]
    fn deleting_an_account_leaves_nothing_that_refers_to_it() {
        let file = TempLedger::new();
        for ledger in [file.ledger.clone(), Ledger::open_in_memory().unwrap()] {
            let everyday = ledger
                .create_account(&with_opening("Everyday", "GBP", 100, "2026-11-30"))
                .unwrap();
            let saver = ledger
                .create_account(&account("Saver", AccountKind::Savings, "GBP"))
                .unwrap();
            for account in [everyday, saver] {
                import(&ledger, account, &[1, 2]);
            }
            let (_, page) = ledger
                .list_transactions(&crate::TransactionFilter::account(everyday), None, 10)
                .unwrap();
            let category = ledger.list_categories().unwrap().1[0].id;
            ledger
                .set_category(&[page.transactions[0].id], Some(category))
                .unwrap();
            let (_, page) = ledger
                .list_transactions(&crate::TransactionFilter::account(saver), None, 10)
                .unwrap();
            ledger
                .mark_transfers(&[page.transactions[0].id], Some(everyday))
                .unwrap();
            let to_everyday = crate::Rule {
                words: crate::RuleWords::new("no such payee").unwrap(),
                action: crate::RuleAction::Transfer(Some(everyday)),
            };
            ledger.create_rule(&to_everyday, None).unwrap();
            for account in [everyday, saver] {
                ledger
                    .write(|tx| {
                        Ok(tx.execute(
                            "INSERT INTO recurring_payments
                                 (account_id, payee_text, cadence, answer)
                             VALUES (?1, 'streamline tv', 'monthly', 'confirmed')",
                            [account.0],
                        )?)
                    })
                    .unwrap();
            }
            let kept = (details(&ledger, saver), rows_referring_to(&ledger, saver));
            assert!(
                rows_referring_to(&ledger, everyday)
                    .iter()
                    .all(|(_, rows)| *rows > 0)
            );

            let contents = details(&ledger, everyday).contents;
            ledger.delete_account(everyday, &contents).unwrap();

            let left = rows_referring_to(&ledger, everyday);
            let tables: Vec<_> = left.iter().map(|(table, _)| table.as_str()).collect();
            assert_eq!(
                tables,
                [
                    "csv_mappings",
                    "imports",
                    "recurring_payments",
                    "rules",
                    "transactions",
                    "transfers"
                ]
            );
            assert!(left.iter().all(|(_, rows)| *rows == 0), "{left:?}");
            assert!(matches!(
                ledger.account_details(everyday),
                Err(Error::UnknownAccount(id)) if id == everyday
            ));
            assert_eq!(
                (details(&ledger, saver), rows_referring_to(&ledger, saver)),
                kept
            );
        }
    }

    #[test]
    fn deleting_an_account_leaves_the_transfers_of_others_naming_no_account() {
        let ledger = Ledger::open_in_memory().unwrap();
        let everyday = account_with(
            &ledger,
            &account("Everyday", AccountKind::Current, "GBP"),
            &[
                ("2026-12-04", -10_000),
                ("2026-12-05", -5),
                ("2026-12-06", -7),
            ],
        );
        let card = account_with(
            &ledger,
            &account("Card", AccountKind::CreditCard, "GBP"),
            &[
                ("2026-12-07", 10_000),
                ("2026-12-08", 7),
                ("2026-12-09", 90),
                ("2026-12-10", 91),
            ],
        );
        let newest_first = |account| {
            let filter = crate::TransactionFilter::account(account);
            let (_, page) = ledger.list_transactions(&filter, None, 10).unwrap();
            page.transactions
        };
        let ids = |account| -> Vec<_> { newest_first(account).iter().map(|t| t.id).collect() };
        let (paid, received) = (ids(everyday), ids(card));
        ledger.link_transfer(paid[2], received[3]).unwrap();
        ledger.mark_transfers(&[paid[1]], Some(card)).unwrap();
        ledger
            .dismiss_suggested_transfer(paid[0], received[2])
            .unwrap();
        ledger.mark_transfers(&[received[1]], None).unwrap();
        ledger
            .mark_transfers(&[received[0]], Some(everyday))
            .unwrap();
        let contents = details(&ledger, card).contents;
        assert_eq!((contents.transfers(), contents.other_sides()), (3, 1));
        assert_eq!(contents.named_by_transfers(), 1);

        ledger.delete_account(card, &contents).unwrap();

        let left: Vec<_> = newest_first(everyday)
            .iter()
            .map(|row| {
                row.transfer
                    .map(|side| (side.other_account, side.other_side))
            })
            .collect();
        assert_eq!(left, [None, Some((None, None)), Some((None, None))]);
        crate::transfers::assert_every_transfer_is_sound(&ledger);
        let now = details(&ledger, everyday).contents;
        assert_eq!((now.transfers(), now.other_sides()), (2, 0));
        assert_eq!(now.named_by_transfers(), 0);
    }

    #[test]
    fn a_delete_refuses_transfers_the_user_never_saw_counted() {
        let app = TempLedger::new();
        let ledger = &app.ledger;
        let [everyday, card] = [("Everyday", -450), ("Card", 450)].map(|(name, minor)| {
            let account = account(name, AccountKind::Current, "GBP");
            account_with(ledger, &account, &[("2026-12-04", minor)])
        });
        let elsewhere = Ledger::open(&app.path).unwrap();
        let only = |account| {
            let filter = crate::TransactionFilter::account(account);
            let (_, page) = elsewhere.list_transactions(&filter, None, 10).unwrap();
            page.transactions[0].id
        };
        let changes: [&dyn Fn(); 3] = [
            &|| {
                elsewhere.mark_transfers(&[only(everyday)], None).unwrap();
            },
            &|| {
                elsewhere
                    .mark_transfers(&[only(card)], Some(everyday))
                    .unwrap();
            },
            &|| {
                elsewhere.link_transfer(only(everyday), only(card)).unwrap();
            },
        ];
        for change in changes {
            let confirmed = details(ledger, everyday).contents;
            change();
            let refused = ledger.delete_account(everyday, &confirmed);
            assert!(
                matches!(refused, Err(Error::AccountContentsChanged)),
                "{refused:?}"
            );
            assert_eq!(listed(ledger).len(), 2);
        }
        let confirmed = details(ledger, everyday).contents;
        ledger.delete_account(everyday, &confirmed).unwrap();
        crate::transfers::assert_every_transfer_is_sound(ledger);
    }

    #[test]
    fn ids_of_a_deleted_account_and_its_transactions_are_never_reused() {
        let ledger = Ledger::open_in_memory().unwrap();
        let newest = |ledger: &Ledger| {
            let everything = crate::TransactionFilter::everything();
            let (_, page) = ledger.list_transactions(&everything, None, 10).unwrap();
            page.transactions.iter().map(|t| t.id).max().unwrap()
        };
        let everyday = account("Everyday", AccountKind::Current, "GBP");
        let first = ledger.create_account(&everyday).unwrap();
        let first_import = import(&ledger, first, &[1, 2]);
        let first_transaction = newest(&ledger);
        let contents = details(&ledger, first).contents;
        ledger.delete_account(first, &contents).unwrap();

        let second = ledger.create_account(&everyday).unwrap();
        let second_import = import(&ledger, second, &[1]);

        assert!(second > first);
        assert!(second_import > first_import);
        assert!(newest(&ledger) > first_transaction);
    }

    #[test]
    fn a_delete_refuses_rows_the_user_never_saw_counted() {
        let app = TempLedger::new();
        let id = app
            .ledger
            .create_account(&account("Everyday", AccountKind::Current, "GBP"))
            .unwrap();
        import(&app.ledger, id, &[1]);
        let confirmed = details(&app.ledger, id).contents;
        import(&Ledger::open(&app.path).unwrap(), id, &[2]);

        let result = app.ledger.delete_account(id, &confirmed);

        assert!(
            matches!(result, Err(Error::AccountContentsChanged)),
            "{result:?}"
        );
        let now = details(&app.ledger, id).contents;
        assert_eq!((now.transactions(), now.imports()), (2, 2));
        app.ledger.delete_account(id, &now).unwrap();
        assert!(listed(&app.ledger).is_empty());
    }

    #[test]
    fn a_delete_refuses_different_rows_that_come_to_the_same_counts() {
        let ledger = Ledger::open_in_memory().unwrap();
        let id = ledger
            .create_account(&account("Everyday", AccountKind::Current, "GBP"))
            .unwrap();
        import(&ledger, id, &[1]);
        let confirmed = details(&ledger, id).contents;
        ledger
            .write(|tx| {
                tx.execute("DELETE FROM transactions", [])?;
                tx.execute("DELETE FROM imports", [])?;
                Ok(())
            })
            .unwrap();
        import(&ledger, id, &[2]);

        let now = details(&ledger, id).contents;
        assert_eq!(
            (now.transactions(), now.imports()),
            (confirmed.transactions(), confirmed.imports())
        );
        assert!(matches!(
            ledger.delete_account(id, &confirmed),
            Err(Error::AccountContentsChanged)
        ));
    }

    #[test]
    fn an_account_that_is_gone_can_be_neither_read_edited_nor_deleted() {
        let ledger = Ledger::open_in_memory().unwrap();
        let shown = account("Everyday", AccountKind::Current, "GBP");
        let id = ledger.create_account(&shown).unwrap();
        let contents = details(&ledger, id).contents;
        ledger.delete_account(id, &contents).unwrap();

        for result in [
            ledger.account_details(id).map(|_| ()),
            ledger.update_account(id, &shown, &shown),
            ledger.delete_account(id, &contents),
        ] {
            assert!(
                matches!(result, Err(Error::UnknownAccount(gone)) if gone == id),
                "{result:?}"
            );
        }
    }
}
