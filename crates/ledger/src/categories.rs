use std::collections::BTreeSet;

use rusqlite::types::Type;
use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};
use stacktite_core::{
    Category, CategoryKind, CategoryName, Currency, Money, MonthlyTarget, Swatch,
};

use crate::accounts::name_key;
use crate::changes::{Besides, Marks, changing, find_marks, set_marks};
use crate::{Change, Error, Ledger, Period, Result, Revision, SetBy, TransactionId};

const CATEGORY_COLUMNS: &str =
    "c.id, c.name, c.swatch, c.target_minor, c.target_currency, c.is_income";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CategoryId(pub(crate) i64);

impl std::fmt::Display for CategoryId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredCategory {
    pub id: CategoryId,
    pub category: Category,
    pub kind: CategoryKind,
    pub target: Option<MonthlyTarget>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CategoryRows {
    pub stored: StoredCategory,
    pub transactions: usize,
    pub rules: usize,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CategoryUse {
    pub transactions: usize,
    pub rules: usize,
}

pub fn same_category_name(a: &CategoryName, b: &CategoryName) -> bool {
    name_key(a.as_str()) == name_key(b.as_str())
}

impl Ledger {
    pub fn create_category(
        &self,
        name: &CategoryName,
        kind: CategoryKind,
    ) -> Result<StoredCategory> {
        self.write(|tx| insert_category(tx, name, kind))
    }

    pub fn list_categories(&self) -> Result<(Revision, Vec<StoredCategory>)> {
        self.read_with_revision(all_categories)
    }

    pub fn list_category_rows(&self, period: Period) -> Result<(Revision, Vec<CategoryRows>)> {
        let first = period.first().to_iso_string();
        let last = period.last().to_iso_string();
        self.read_with_revision(|conn: &Connection| {
            let mut statement = conn.prepare(&format!(
                "SELECT {CATEGORY_COLUMNS}, count(t.id),
                        (SELECT count(*) FROM rules AS r WHERE r.category_id = c.id)
                 FROM categories AS c
                 LEFT JOIN transactions AS t
                     ON t.category_id = c.id AND t.posted >= ?1 AND t.posted <= ?2
                 GROUP BY c.id
                 ORDER BY c.name_key, c.id"
            ))?;
            let rows = statement.query_map([&first, &last], |row| {
                Ok(CategoryRows {
                    stored: stored_category(row)?,
                    transactions: count(row, 6)?,
                    rules: count(row, 7)?,
                })
            })?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }

    pub fn category_use(&self, id: CategoryId) -> Result<(Revision, CategoryUse)> {
        self.read_with_revision(|conn: &Connection| {
            category_name(conn, id)?;
            count_use(conn, id)
        })
    }

    pub fn rename_category(&self, id: CategoryId, name: &CategoryName) -> Result<()> {
        self.write(|tx| rename(tx, id, name))
    }

    pub fn edit_category(
        &self,
        id: CategoryId,
        name: &CategoryName,
        kind: CategoryKind,
    ) -> Result<()> {
        self.write(|tx| {
            rename(tx, id, name)?;
            set_kind(tx, id, kind)
        })
    }

    pub fn set_category_target(&self, id: CategoryId, target: Option<MonthlyTarget>) -> Result<()> {
        let amount = target.map(MonthlyTarget::amount);
        self.write(|tx| {
            category_name(tx, id)?;
            tx.execute(
                "UPDATE categories SET target_minor = ?2, target_currency = ?3 WHERE id = ?1",
                params![
                    id.0,
                    amount.map(|amount| amount.minor()),
                    amount.map(|amount| amount.currency().code().to_owned()),
                ],
            )?;
            Ok(())
        })
    }

    pub fn set_category_kind(&self, id: CategoryId, kind: CategoryKind) -> Result<()> {
        self.write(|tx| set_kind(tx, id, kind))
    }

    pub fn move_category_rows(&self, from: CategoryId, to: Option<CategoryId>) -> Result<Change> {
        self.write(|tx| {
            category_name(tx, from)?;
            if let Some(to) = to {
                category_name(tx, to)?;
            }
            let transactions = if to == Some(from) {
                BTreeSet::new()
            } else {
                transactions_in(tx, from)?
            };
            changing(tx, &transactions, || {
                assign(tx, &transactions, to)?;
                Ok(Besides::default())
            })
        })
    }

    pub fn delete_category(&self, id: CategoryId) -> Result<()> {
        self.write(|tx| {
            let name = category_name(tx, id)?;
            if delete_if_unused(tx, id)? {
                return Ok(());
            }
            let CategoryUse {
                transactions,
                rules,
            } = count_use(tx, id)?;
            Err(Error::CategoryInUse {
                name,
                transactions,
                rules,
            })
        })
    }

    pub fn delete_category_moving_rows(
        &self,
        id: CategoryId,
        to: Option<CategoryId>,
        counted: CategoryUse,
    ) -> Result<()> {
        self.write(|tx| {
            let name = category_name(tx, id)?;
            if let Some(to) = to {
                category_name(tx, to)?;
            }
            if to == Some(id) {
                return Err(Error::MovedToDeletedCategory { name });
            }
            if count_use(tx, id)? != counted {
                return Err(Error::CategoryUseChanged);
            }
            match to {
                Some(to) => {
                    for table in ["transactions", "rules"] {
                        tx.execute(
                            &format!("UPDATE {table} SET category_id = ?2 WHERE category_id = ?1"),
                            [id.0, to.0],
                        )?;
                    }
                }
                None => {
                    tx.execute(
                        "UPDATE transactions SET category_id = NULL, set_by = NULL, rule_id = NULL
                         WHERE category_id = ?1",
                        [id.0],
                    )?;
                    tx.execute("DELETE FROM rules WHERE category_id = ?1", [id.0])?;
                }
            }
            tx.execute("DELETE FROM categories WHERE id = ?1", [id.0])?;
            Ok(())
        })
    }

    pub fn set_category(
        &self,
        transactions: &[TransactionId],
        category: Option<CategoryId>,
    ) -> Result<Change> {
        let transactions = transactions.iter().copied().collect();
        self.write(|tx| {
            if let Some(category) = category {
                category_name(tx, category)?;
            }
            let transactions = without_category(tx, &transactions, category)?;
            changing(tx, &transactions, || {
                assign(tx, &transactions, category)?;
                Ok(Besides::default())
            })
        })
    }

    pub fn set_new_category(
        &self,
        transactions: &[TransactionId],
        name: &CategoryName,
    ) -> Result<(StoredCategory, Change)> {
        let transactions = transactions.iter().copied().collect();
        self.write(|tx| {
            let created = insert_category(tx, name, CategoryKind::default())?;
            let transactions = without_category(tx, &transactions, Some(created.id))?;
            let change = changing(tx, &transactions, || {
                assign(tx, &transactions, Some(created.id))?;
                Ok(Besides {
                    created: Some(created.clone()),
                    ..Besides::default()
                })
            })?;
            Ok((created, change))
        })
    }
}

pub(crate) fn all_categories(conn: &Connection) -> Result<Vec<StoredCategory>> {
    let mut statement = conn.prepare(&format!(
        "SELECT {CATEGORY_COLUMNS} FROM categories AS c ORDER BY c.name_key, c.id"
    ))?;
    let rows = statement.query_map([], stored_category)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn rename(tx: &Transaction<'_>, id: CategoryId, name: &CategoryName) -> Result<()> {
    category_name(tx, id)?;
    let key = free_name_key(tx, name, Some(id))?;
    tx.execute(
        "UPDATE categories SET name = ?2, name_key = ?3 WHERE id = ?1",
        params![id.0, name.as_str(), key],
    )?;
    Ok(())
}

fn set_kind(tx: &Transaction<'_>, id: CategoryId, kind: CategoryKind) -> Result<()> {
    category_name(tx, id)?;
    tx.execute(
        "UPDATE categories SET is_income = ?2 WHERE id = ?1",
        params![id.0, kind == CategoryKind::Income],
    )?;
    Ok(())
}

fn insert_category(
    tx: &Transaction<'_>,
    name: &CategoryName,
    kind: CategoryKind,
) -> Result<StoredCategory> {
    let key = free_name_key(tx, name, None)?;
    let swatch = next_swatch(tx)?;
    tx.execute(
        "INSERT INTO categories (name, name_key, swatch, is_income) VALUES (?1, ?2, ?3, ?4)",
        params![
            name.as_str(),
            key,
            swatch.number(),
            kind == CategoryKind::Income
        ],
    )?;
    Ok(StoredCategory {
        id: CategoryId(tx.last_insert_rowid()),
        category: Category {
            name: name.clone(),
            swatch,
        },
        kind,
        target: None,
    })
}

fn transactions_in(tx: &Transaction<'_>, category: CategoryId) -> Result<BTreeSet<TransactionId>> {
    let mut statement = tx.prepare("SELECT id FROM transactions WHERE category_id = ?1")?;
    let rows = statement.query_map([category.0], |row| Ok(TransactionId(row.get(0)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn count(row: &Row<'_>, column: usize) -> rusqlite::Result<usize> {
    let count: i64 = row.get(column)?;
    Ok(usize::try_from(count).unwrap_or(usize::MAX))
}

fn count_use(conn: &Connection, id: CategoryId) -> Result<CategoryUse> {
    Ok(conn.query_row(
        "SELECT (SELECT count(*) FROM transactions WHERE category_id = ?1),
                (SELECT count(*) FROM rules WHERE category_id = ?1)",
        [id.0],
        |row| {
            Ok(CategoryUse {
                transactions: count(row, 0)?,
                rules: count(row, 1)?,
            })
        },
    )?)
}

pub(crate) fn users(transactions: usize, rules: usize) -> String {
    let counted = |count: usize, one: &str| match count {
        0 => None,
        1 => Some(format!("1 {one}")),
        _ => Some(format!("{count} {one}s")),
    };
    [counted(transactions, "transaction"), counted(rules, "rule")]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" and ")
}

pub(crate) fn until_free(transactions: usize, rules: usize) -> &'static str {
    match (transactions, rules) {
        (1, 0) => "it is moved to another category or its category is cleared",
        (_, 0) => "they are moved to another category or their category is cleared",
        _ => "nothing uses it",
    }
}

pub(crate) fn delete_if_unused(tx: &Transaction<'_>, id: CategoryId) -> Result<bool> {
    let deleted = tx.execute(
        "DELETE FROM categories
         WHERE id = ?1
           AND NOT EXISTS (SELECT 1 FROM transactions WHERE category_id = ?1)
           AND NOT EXISTS (SELECT 1 FROM rules WHERE category_id = ?1)",
        [id.0],
    )?;
    Ok(deleted > 0)
}

fn without_category(
    tx: &Transaction<'_>,
    transactions: &BTreeSet<TransactionId>,
    category: Option<CategoryId>,
) -> Result<BTreeSet<TransactionId>> {
    let mut without = BTreeSet::new();
    for &id in transactions {
        let marks = find_marks(tx, id)?.ok_or(Error::UnknownTransaction(id))?;
        if marks.transfer.is_some() && category.is_some() {
            return Err(Error::TransferHasNoCategory);
        }
        let already =
            marks.category == category && (category.is_none() || marks.by == Some(SetBy::Hand));
        if !already {
            without.insert(id);
        }
    }
    Ok(without)
}

fn assign(
    tx: &Transaction<'_>,
    transactions: &BTreeSet<TransactionId>,
    category: Option<CategoryId>,
) -> Result<()> {
    let marks = Marks {
        category,
        transfer: None,
        by: Some(SetBy::Hand),
    };
    for &id in transactions {
        set_marks(tx, id, marks)?;
    }
    Ok(())
}

fn free_name_key(
    tx: &Transaction<'_>,
    name: &CategoryName,
    renaming: Option<CategoryId>,
) -> Result<String> {
    let key = name_key(name.as_str());
    let taken: Option<String> = tx
        .query_row(
            "SELECT name FROM categories WHERE name_key = ?1 AND id IS NOT ?2",
            params![key, renaming.map(|id| id.0)],
            |row| row.get(0),
        )
        .optional()?;
    match taken {
        Some(existing) => Err(Error::DuplicateCategoryName {
            name: name.as_str().to_owned(),
            existing,
        }),
        None => Ok(key),
    }
}

pub(crate) fn find_category(conn: &Connection, id: CategoryId) -> Result<Option<StoredCategory>> {
    Ok(conn
        .query_row(
            &format!("SELECT {CATEGORY_COLUMNS} FROM categories AS c WHERE c.id = ?1"),
            [id.0],
            stored_category,
        )
        .optional()?)
}

pub(crate) fn category_name(conn: &Connection, id: CategoryId) -> Result<String> {
    conn.query_row("SELECT name FROM categories WHERE id = ?1", [id.0], |row| {
        row.get(0)
    })
    .optional()?
    .ok_or(Error::UnknownCategory(id))
}

fn next_swatch(tx: &Transaction<'_>) -> Result<Swatch> {
    let highest: i64 = tx
        .query_row(
            "SELECT seq FROM sqlite_sequence WHERE name = 'categories'",
            [],
            |row| row.get(0),
        )
        .optional()?
        .unwrap_or(0);
    let number = highest.rem_euclid(i64::from(Swatch::COUNT)) + 1;
    let number = u8::try_from(number).expect("1 to 8 fits in u8");
    Ok(Swatch::new(number).expect("a number from 1 to 8 is a swatch"))
}

fn stored_category(row: &Row<'_>) -> rusqlite::Result<StoredCategory> {
    let invalid = |column: usize, kind: Type, error: Box<dyn std::error::Error + Send + Sync>| {
        rusqlite::Error::FromSqlConversionFailure(column, kind, error)
    };
    let name: String = row.get(1)?;
    let name = CategoryName::new(&name).map_err(|e| invalid(1, Type::Text, e.into()))?;
    let number: i64 = row.get(2)?;
    let swatch = u8::try_from(number)
        .ok()
        .and_then(Swatch::new)
        .ok_or_else(|| invalid(2, Type::Integer, format!("no swatch {number}").into()))?;
    let target = match (
        row.get::<_, Option<i64>>(3)?,
        row.get::<_, Option<String>>(4)?,
    ) {
        (Some(minor), Some(code)) => {
            let currency = Currency::new(&code).map_err(|e| invalid(4, Type::Text, e.into()))?;
            let target = MonthlyTarget::new(Money::from_minor(minor, currency))
                .map_err(|e| invalid(3, Type::Integer, e.into()))?;
            Some(target)
        }
        _ => None,
    };
    Ok(StoredCategory {
        id: CategoryId(row.get(0)?),
        category: Category { name, swatch },
        kind: if row.get(5)? {
            CategoryKind::Income
        } else {
            CategoryKind::Spending
        },
        target,
    })
}

#[cfg(test)]
mod tests {
    use stacktite_core::{
        Account, AccountKind, Currency, Date, Fingerprint, Money, Transaction as Txn,
    };

    use super::*;
    use crate::{AccountId, TempLedger};

    fn name(text: &str) -> CategoryName {
        CategoryName::new(text).unwrap()
    }

    fn listed(ledger: &Ledger) -> Vec<(String, u8)> {
        let (_, categories) = ledger.list_categories().unwrap();
        categories
            .into_iter()
            .map(|c| {
                (
                    c.category.name.as_str().to_owned(),
                    c.category.swatch.number(),
                )
            })
            .collect()
    }

    fn id_of(ledger: &Ledger, wanted: &str) -> CategoryId {
        let (_, categories) = ledger.list_categories().unwrap();
        categories
            .into_iter()
            .find(|c| c.category.name.as_str() == wanted)
            .unwrap()
            .id
    }

    fn without_starters() -> Ledger {
        let ledger = Ledger::open_in_memory().unwrap();
        ledger
            .write(|tx| Ok(tx.execute("DELETE FROM categories", [])?))
            .unwrap();
        ledger
    }

    fn account(ledger: &Ledger) -> AccountId {
        let gbp = Currency::new("GBP").unwrap();
        let account = Account::new("Everyday", AccountKind::Current, gbp, None).unwrap();
        ledger.create_account(&account).unwrap()
    }

    fn transactions(ledger: &Ledger, account: AccountId, count: usize) -> Vec<TransactionId> {
        let gbp = Currency::new("GBP").unwrap();
        let rows: Vec<Txn> = (0..count)
            .map(|n| Txn {
                posted: Date::new(2026, 12, 1).unwrap(),
                amount: Money::from_minor(-450, gbp),
                payee: "Corner Shop".to_owned(),
                memo: None,
                fingerprint: Fingerprint::from_text(format!("2026-12-01|-4.50|corner shop|{n}")),
                bank_transaction_id: None,
            })
            .collect();
        ledger
            .write(|tx| crate::transactions::insert_transactions(tx, account, None, &rows))
            .unwrap()
    }

    fn category_of(ledger: &Ledger, transaction: TransactionId) -> Option<CategoryId> {
        let (_, page) = ledger
            .list_transactions(&crate::TransactionFilter::everything(), None, 500)
            .unwrap();
        page.transactions
            .into_iter()
            .find(|t| t.id == transaction)
            .unwrap()
            .category
    }

    #[test]
    fn a_new_ledger_has_the_starter_set_with_neighbours_in_different_swatches() {
        let ledger = Ledger::open_in_memory().unwrap();
        let listed = listed(&ledger);
        assert_eq!(
            listed,
            [
                ("Bills".to_owned(), 1),
                ("Eating out".to_owned(), 2),
                ("Entertainment".to_owned(), 3),
                ("Groceries".to_owned(), 4),
                ("Income".to_owned(), 5),
                ("Other".to_owned(), 6),
                ("Rent or mortgage".to_owned(), 7),
                ("Shopping".to_owned(), 8),
                ("Transport".to_owned(), 2),
            ]
        );
        for pair in listed.windows(2) {
            assert_ne!(pair[0].1, pair[1].1, "{pair:?}");
        }
    }

    #[test]
    fn a_starter_category_deleted_stays_deleted_after_reopening() {
        let file = TempLedger::new();
        file.ledger
            .delete_category(id_of(&file.ledger, "Other"))
            .unwrap();

        let reopened = Ledger::open(&file.path).unwrap();
        let names: Vec<String> = listed(&reopened).into_iter().map(|(n, _)| n).collect();
        assert_eq!(names.len(), 8);
        assert!(!names.contains(&"Other".to_owned()));
    }

    #[test]
    fn creates_and_lists_a_category_with_the_revision_read_at() {
        let file = TempLedger::new();
        for ledger in [file.ledger.clone(), Ledger::open_in_memory().unwrap()] {
            let (before, _) = ledger.list_categories().unwrap();
            assert_eq!(before, ledger.revision().unwrap());

            let created = ledger
                .create_category(&name("Pets"), CategoryKind::Spending)
                .unwrap();

            assert_ne!(before, ledger.revision().unwrap());
            let (after, categories) = ledger.list_categories().unwrap();
            assert_eq!(after, ledger.revision().unwrap());
            assert!(categories.contains(&created), "{categories:?}");
            assert_eq!(created.category.name, name("Pets"));
        }
    }

    #[test]
    fn a_new_category_takes_the_next_swatch_after_the_starter_set() {
        let ledger = Ledger::open_in_memory().unwrap();
        let created = ledger
            .create_category(&name("Pets"), CategoryKind::Spending)
            .unwrap();
        assert_eq!(created.category.swatch.number(), 3);
    }

    #[test]
    fn new_categories_take_swatches_in_turn_going_round_after_eight() {
        let ledger = without_starters();
        let swatches: Vec<u8> = (0..10)
            .map(|n| {
                ledger
                    .create_category(&name(&format!("Category {n}")), CategoryKind::Spending)
                    .unwrap()
                    .category
                    .swatch
                    .number()
            })
            .collect();
        assert_eq!(swatches, [3, 4, 5, 6, 7, 8, 1, 2, 3, 4]);
    }

    #[test]
    fn deleting_the_newest_category_does_not_give_its_swatch_again() {
        let ledger = Ledger::open_in_memory().unwrap();
        let pets = ledger
            .create_category(&name("Pets"), CategoryKind::Spending)
            .unwrap();
        ledger.delete_category(pets.id).unwrap();

        let gifts = ledger
            .create_category(&name("Gifts"), CategoryKind::Spending)
            .unwrap();

        assert_eq!(pets.category.swatch.number(), 3);
        assert_eq!(gifts.category.swatch.number(), 4);
        assert!(gifts.id > pets.id);
    }

    #[test]
    fn names_are_unique_ignoring_case() {
        let ledger = Ledger::open_in_memory().unwrap();
        for duplicate in ["groceries", "GROCERIES", "  gRoCeRiEs ", "Eating  out"] {
            let err = ledger
                .create_category(&name(duplicate), CategoryKind::Spending)
                .unwrap_err();
            assert!(
                matches!(&err, Error::DuplicateCategoryName { name, .. } if name == duplicate.trim()),
                "{duplicate:?}: {err:?}"
            );
        }
        assert_eq!(listed(&ledger).len(), 9);
        let err = ledger
            .create_category(&name("GROCERIES"), CategoryKind::Spending)
            .unwrap_err();
        assert_eq!(
            err.to_string(),
            "a category named \"Groceries\" already exists, so \"GROCERIES\" can't be used"
        );
    }

    #[test]
    fn names_are_the_same_exactly_when_the_ledger_refuses_the_second() {
        for (first, second) in [
            ("Books", "books"),
            ("Books", "  BOOKS "),
            ("Pet  care", "Pet\u{a0}care"),
            ("Caf\u{e9}", "cafe\u{301}"),
            ("Caf\u{e9}", "Cafe"),
            ("Stra\u{df}e", "STRASSE"),
            ("\u{fb01}nes", "Fines"),
            ("Books", "Book"),
        ] {
            let ledger = Ledger::open_in_memory().unwrap();
            ledger
                .create_category(&name(first), CategoryKind::Spending)
                .unwrap();
            let refused = matches!(
                ledger.create_category(&name(second), CategoryKind::Spending),
                Err(Error::DuplicateCategoryName { .. })
            );
            assert_eq!(
                same_category_name(&name(first), &name(second)),
                refused,
                "{first:?} and {second:?}"
            );
        }
    }

    #[test]
    fn the_database_refuses_a_second_name_key() {
        let ledger = Ledger::open_in_memory().unwrap();
        let result = ledger.write(|tx| {
            Ok(tx.execute(
                "INSERT INTO categories (name, name_key, swatch) VALUES ('BILLS', 'bills', 1)",
                [],
            )?)
        });
        assert!(matches!(result, Err(Error::Sqlite(_))), "{result:?}");
    }

    #[test]
    fn a_transactions_category_can_be_set_changed_and_cleared() {
        let file = TempLedger::new();
        for ledger in [file.ledger.clone(), Ledger::open_in_memory().unwrap()] {
            let account = account(&ledger);
            let ids = transactions(&ledger, account, 2);
            let groceries = id_of(&ledger, "Groceries");
            let eating_out = id_of(&ledger, "Eating out");
            assert_eq!(category_of(&ledger, ids[0]), None);

            let before = ledger.revision().unwrap();
            ledger.set_category(&[ids[0]], Some(groceries)).unwrap();
            assert_ne!(ledger.revision().unwrap(), before);
            assert_eq!(category_of(&ledger, ids[0]), Some(groceries));
            assert_eq!(category_of(&ledger, ids[1]), None);

            ledger.set_category(&[ids[0]], Some(eating_out)).unwrap();
            assert_eq!(category_of(&ledger, ids[0]), Some(eating_out));

            ledger.set_category(&[ids[0]], None).unwrap();
            assert_eq!(category_of(&ledger, ids[0]), None);
        }
    }

    #[test]
    fn setting_an_unknown_transaction_or_category_changes_nothing() {
        let ledger = Ledger::open_in_memory().unwrap();
        let account = account(&ledger);
        let ids = transactions(&ledger, account, 1);
        let bills = id_of(&ledger, "Bills");
        ledger.set_category(&[ids[0]], Some(bills)).unwrap();

        let missing = CategoryId(404);
        let err = ledger.set_category(&[ids[0]], Some(missing)).unwrap_err();
        assert!(
            matches!(err, Error::UnknownCategory(id) if id == missing),
            "{err:?}"
        );
        assert_eq!(category_of(&ledger, ids[0]), Some(bills));

        let ghost = TransactionId(404);
        let err = ledger.set_category(&[ghost], Some(bills)).unwrap_err();
        assert!(
            matches!(err, Error::UnknownTransaction(id) if id == ghost),
            "{err:?}"
        );
        let err = ledger.set_category(&[ghost], None).unwrap_err();
        assert!(matches!(err, Error::UnknownTransaction(_)), "{err:?}");
    }

    #[test]
    fn deleting_a_category_in_use_is_refused_with_how_many_use_it() {
        let ledger = Ledger::open_in_memory().unwrap();
        let account = account(&ledger);
        let ids = transactions(&ledger, account, 3);
        let groceries = id_of(&ledger, "Groceries");
        for &id in &ids {
            ledger.set_category(&[id], Some(groceries)).unwrap();
        }

        let err = ledger.delete_category(groceries).unwrap_err();
        assert!(
            matches!(&err, Error::CategoryInUse { name, transactions: 3, rules: 0 } if name == "Groceries"),
            "{err:?}"
        );
        assert_eq!(
            err.to_string(),
            "the category \"Groceries\" is used by 3 transactions, so it can't be deleted \
             until they are moved to another category or their category is cleared"
        );
        assert_eq!(listed(&ledger).len(), 9);

        ledger.set_category(&[ids[0]], None).unwrap();
        ledger.set_category(&[ids[1]], None).unwrap();
        let err = ledger.delete_category(groceries).unwrap_err();
        assert_eq!(
            err.to_string(),
            "the category \"Groceries\" is used by 1 transaction, so it can't be deleted \
             until it is moved to another category or its category is cleared"
        );
        ledger.set_category(&[ids[2]], None).unwrap();
        ledger.delete_category(groceries).unwrap();
        assert_eq!(listed(&ledger).len(), 8);
    }

    #[test]
    fn deleting_an_unused_category_works_and_a_second_delete_is_unknown() {
        let ledger = Ledger::open_in_memory().unwrap();
        let other = id_of(&ledger, "Other");
        ledger.delete_category(other).unwrap();
        assert!(!listed(&ledger).iter().any(|(n, _)| n == "Other"));

        let err = ledger.delete_category(other).unwrap_err();
        assert!(
            matches!(err, Error::UnknownCategory(id) if id == other),
            "{err:?}"
        );
    }

    fn target(minor: i64, code: &str) -> MonthlyTarget {
        MonthlyTarget::new(Money::from_minor(minor, Currency::new(code).unwrap())).unwrap()
    }

    fn stored(ledger: &Ledger, id: CategoryId) -> StoredCategory {
        ledger
            .read(|conn| find_category(conn, id))
            .unwrap()
            .unwrap()
    }

    #[test]
    fn a_target_can_be_set_changed_and_removed() {
        let file = TempLedger::new();
        let groceries = id_of(&file.ledger, "Groceries");
        assert!(
            file.ledger
                .list_categories()
                .unwrap()
                .1
                .iter()
                .all(|category| category.target.is_none())
        );

        for wanted in [
            Some(target(45_000, "GBP")),
            Some(target(30_000, "JPY")),
            Some(target(1, "KWD")),
            Some(target(i64::MAX, "GBP")),
            None,
        ] {
            let before = file.ledger.revision().unwrap();
            file.ledger.set_category_target(groceries, wanted).unwrap();
            assert_ne!(file.ledger.revision().unwrap(), before);

            let reopened = Ledger::open(&file.path).unwrap();
            let (_, categories) = reopened.list_categories().unwrap();
            for category in categories {
                let expected = wanted.filter(|_| category.id == groceries);
                assert_eq!(category.target, expected, "{category:?}");
            }
        }
    }

    #[test]
    fn only_the_starter_income_is_income_until_the_user_says_otherwise() {
        let file = TempLedger::new();
        let ledger = &file.ledger;
        let income_names = || -> Vec<String> {
            let reopened = Ledger::open(&file.path).unwrap();
            let (_, categories) = reopened.list_categories().unwrap();
            categories
                .into_iter()
                .filter(|stored| stored.kind == CategoryKind::Income)
                .map(|stored| stored.category.name.as_str().to_owned())
                .collect()
        };
        let created = ledger
            .create_category(&name("Interest"), CategoryKind::Spending)
            .unwrap();
        assert_eq!(created.kind, CategoryKind::Spending);
        assert_eq!(income_names(), ["Income"]);

        ledger
            .set_category_kind(created.id, CategoryKind::Income)
            .unwrap();
        assert_eq!(income_names(), ["Income", "Interest"]);

        ledger
            .set_category_kind(created.id, CategoryKind::Spending)
            .unwrap();
        assert_eq!(income_names(), ["Income"]);
    }

    #[test]
    fn a_category_can_be_created_as_income() {
        let ledger = Ledger::open_in_memory().unwrap();
        let salary = ledger
            .create_category(&name("Salary"), CategoryKind::Income)
            .unwrap();
        assert_eq!(salary.kind, CategoryKind::Income);
        assert_eq!(stored(&ledger, salary.id), salary);
    }

    #[test]
    fn editing_changes_the_name_and_the_kind_in_one_write_and_keeps_the_target() {
        let ledger = Ledger::open_in_memory().unwrap();
        let other = id_of(&ledger, "Other");
        ledger
            .set_category_target(other, Some(target(9_000, "GBP")))
            .unwrap();
        let before = stored(&ledger, other);
        let commits = ledger.revision().unwrap().own_commits;

        ledger
            .edit_category(other, &name("Side job"), CategoryKind::Income)
            .unwrap();

        assert_eq!(ledger.revision().unwrap().own_commits, commits + 1);
        let mut expected = before.clone();
        expected.category.name = name("Side job");
        expected.kind = CategoryKind::Income;
        assert_eq!(stored(&ledger, other), expected);

        ledger
            .edit_category(other, &name("Other"), CategoryKind::Spending)
            .unwrap();
        assert_eq!(stored(&ledger, other), before);
    }

    #[test]
    fn an_edit_with_a_taken_name_changes_neither_the_name_nor_the_kind() {
        let ledger = Ledger::open_in_memory().unwrap();
        let other = id_of(&ledger, "Other");
        let before = stored(&ledger, other);
        let err = ledger
            .edit_category(other, &name("groceries"), CategoryKind::Income)
            .unwrap_err();
        assert!(
            matches!(err, Error::DuplicateCategoryName { .. }),
            "{err:?}"
        );
        assert_eq!(stored(&ledger, other), before);
    }

    #[test]
    fn a_renamed_category_keeps_its_id_swatch_target_and_transactions() {
        let ledger = Ledger::open_in_memory().unwrap();
        let account = account(&ledger);
        let ids = transactions(&ledger, account, 1);
        let bills = id_of(&ledger, "Bills");
        ledger.set_category(&ids, Some(bills)).unwrap();
        ledger
            .set_category_target(bills, Some(target(9_000, "GBP")))
            .unwrap();
        let before = stored(&ledger, bills);

        ledger
            .rename_category(bills, &name("  Utilities "))
            .unwrap();

        let mut expected = before;
        expected.category.name = name("Utilities");
        assert_eq!(stored(&ledger, bills), expected);
        assert_eq!(category_of(&ledger, ids[0]), Some(bills));
        assert_eq!(listed(&ledger).last().unwrap().0, "Utilities");
        ledger
            .create_category(&name("Bills"), CategoryKind::Spending)
            .unwrap();
    }

    #[test]
    fn renaming_refuses_another_categorys_name_but_not_a_new_spelling_of_its_own() {
        let ledger = Ledger::open_in_memory().unwrap();
        let bills = id_of(&ledger, "Bills");
        for taken in ["groceries", "GROCERIES", "Eating  out"] {
            let before = listed(&ledger);
            let err = ledger.rename_category(bills, &name(taken)).unwrap_err();
            assert!(
                matches!(&err, Error::DuplicateCategoryName { name, .. } if name == taken),
                "{taken:?}: {err:?}"
            );
            assert_eq!(listed(&ledger), before);
        }
        for own in ["BILLS", "bills", "Bills"] {
            ledger.rename_category(bills, &name(own)).unwrap();
            assert_eq!(id_of(&ledger, own), bills);
        }
        let refused = ledger.create_category(&name("Bills"), CategoryKind::Spending);
        assert!(
            matches!(refused, Err(Error::DuplicateCategoryName { .. })),
            "{refused:?}"
        );
    }

    #[test]
    fn moving_every_transaction_is_one_change_that_can_be_undone() {
        let ledger = Ledger::open_in_memory().unwrap();
        let account = account(&ledger);
        let ids = transactions(&ledger, account, 5);
        let groceries = id_of(&ledger, "Groceries");
        let eating_out = id_of(&ledger, "Eating out");
        ledger.set_category(&ids[..3], Some(groceries)).unwrap();
        ledger.set_category(&ids[3..4], Some(eating_out)).unwrap();
        let categories = || {
            ids.iter()
                .map(|&id| category_of(&ledger, id))
                .collect::<Vec<_>>()
        };
        let before = categories();

        for to in [Some(eating_out), None] {
            let change = ledger.move_category_rows(groceries, to).unwrap();
            assert_eq!(change.transactions().collect::<Vec<_>>(), ids[..3]);
            assert_eq!(categories(), [to, to, to, Some(eating_out), None]);
            assert_eq!(listed(&ledger).len(), 9);

            ledger.undo_change(&change).unwrap();
            assert_eq!(categories(), before);
        }

        let nowhere = ledger
            .move_category_rows(groceries, Some(groceries))
            .unwrap();
        assert!(nowhere.is_empty());
        assert_eq!(categories(), before);
    }

    #[test]
    fn a_category_in_use_can_be_deleted_as_its_transactions_move_in_one_write() {
        for clearing in [false, true] {
            let ledger = Ledger::open_in_memory().unwrap();
            let account = account(&ledger);
            let ids = transactions(&ledger, account, 3);
            let groceries = id_of(&ledger, "Groceries");
            let to = (!clearing).then(|| id_of(&ledger, "Shopping"));
            ledger.set_category(&ids[..2], Some(groceries)).unwrap();
            let commits = ledger.revision().unwrap().own_commits;

            let (_, counted) = ledger.category_use(groceries).unwrap();
            assert_eq!(
                counted,
                CategoryUse {
                    transactions: 2,
                    rules: 0
                }
            );

            ledger
                .delete_category_moving_rows(groceries, to, counted)
                .unwrap();

            assert_eq!(ledger.revision().unwrap().own_commits, commits + 1);
            assert_eq!(category_of(&ledger, ids[0]), to);
            assert_eq!(category_of(&ledger, ids[1]), to);
            assert_eq!(category_of(&ledger, ids[2]), None);
            assert!(!listed(&ledger).iter().any(|(n, _)| n == "Groceries"));
        }
    }

    #[test]
    fn a_category_is_deleted_only_with_what_was_counted() {
        let ledger = Ledger::open_in_memory().unwrap();
        let account = account(&ledger);
        let ids = transactions(&ledger, account, 2);
        let groceries = id_of(&ledger, "Groceries");
        let (_, counted) = ledger.category_use(groceries).unwrap();
        assert_eq!(counted, CategoryUse::default());
        ledger.set_category(&ids, Some(groceries)).unwrap();

        let err = ledger
            .delete_category_moving_rows(groceries, None, counted)
            .unwrap_err();

        assert!(matches!(err, Error::CategoryUseChanged), "{err:?}");
        assert_eq!(category_of(&ledger, ids[0]), Some(groceries));
        let err = ledger.category_use(CategoryId(404)).unwrap_err();
        assert!(matches!(err, Error::UnknownCategory(_)), "{err:?}");
    }

    #[test]
    fn a_category_cannot_be_deleted_into_itself_or_a_missing_one() {
        let ledger = Ledger::open_in_memory().unwrap();
        let account = account(&ledger);
        let ids = transactions(&ledger, account, 1);
        let groceries = id_of(&ledger, "Groceries");
        let missing = CategoryId(404);
        ledger.set_category(&ids, Some(groceries)).unwrap();

        let err = ledger
            .delete_category_moving_rows(groceries, Some(groceries), CategoryUse::default())
            .unwrap_err();
        assert!(
            matches!(&err, Error::MovedToDeletedCategory { name } if name == "Groceries"),
            "{err:?}"
        );
        for result in [
            ledger.delete_category_moving_rows(groceries, Some(missing), CategoryUse::default()),
            ledger.delete_category_moving_rows(missing, None, CategoryUse::default()),
            ledger
                .move_category_rows(groceries, Some(missing))
                .map(drop),
            ledger.move_category_rows(missing, None).map(drop),
            ledger.rename_category(missing, &name("Pets")),
            ledger.set_category_target(missing, Some(target(1, "GBP"))),
            ledger.set_category_kind(missing, CategoryKind::Income),
            ledger.edit_category(missing, &name("Pets"), CategoryKind::Income),
        ] {
            assert!(
                matches!(result, Err(Error::UnknownCategory(id)) if id == missing),
                "{result:?}"
            );
        }
        assert_eq!(category_of(&ledger, ids[0]), Some(groceries));
        assert_eq!(listed(&ledger).len(), 9);
    }

    #[test]
    fn counts_each_categorys_transactions_in_the_period_with_none_as_zero() {
        let ledger = Ledger::open_in_memory().unwrap();
        let account = account(&ledger);
        let gbp = Currency::new("GBP").unwrap();
        let rows: Vec<Txn> = ["2025-12-31", "2026-01-01", "2026-12-31", "2027-01-01"]
            .into_iter()
            .map(|posted| Txn {
                posted: Date::from_iso(posted).unwrap(),
                amount: Money::from_minor(-450, gbp),
                payee: "Corner Shop".to_owned(),
                memo: None,
                fingerprint: Fingerprint::from_text(format!("{posted}|-4.50|corner shop|0")),
                bank_transaction_id: None,
            })
            .collect();
        let ids = ledger
            .write(|tx| crate::transactions::insert_transactions(tx, account, None, &rows))
            .unwrap();
        let groceries = id_of(&ledger, "Groceries");
        let wanted = Some(target(45_000, "GBP"));
        ledger.set_category(&ids, Some(groceries)).unwrap();
        ledger.set_category_target(groceries, wanted).unwrap();

        let year = Period::new(
            Date::new(2026, 1, 1).unwrap(),
            Date::new(2026, 12, 31).unwrap(),
        )
        .unwrap();
        let (revision, counted) = ledger.list_category_rows(year).unwrap();

        assert_eq!(revision, ledger.revision().unwrap());
        let (_, categories) = ledger.list_categories().unwrap();
        assert_eq!(
            counted
                .iter()
                .map(|row| row.stored.clone())
                .collect::<Vec<_>>(),
            categories
        );
        for row in counted {
            let expected = if row.stored.id == groceries { 2 } else { 0 };
            assert_eq!(row.transactions, expected, "{row:?}");
        }
    }

    #[test]
    fn a_deleted_categorys_name_can_be_used_again() {
        let ledger = Ledger::open_in_memory().unwrap();
        ledger.delete_category(id_of(&ledger, "Other")).unwrap();
        let again = ledger
            .create_category(&name("other"), CategoryKind::Spending)
            .unwrap();
        assert_eq!(again.category.name.as_str(), "other");
    }

    #[test]
    fn sees_categories_created_by_another_process() {
        let app = TempLedger::new();
        let (before, _) = app.ledger.list_categories().unwrap();

        let mcp = Ledger::open(&app.path).unwrap();
        mcp.create_category(&name("Pets"), CategoryKind::Spending)
            .unwrap();

        assert_ne!(app.ledger.revision().unwrap(), before);
        assert_eq!(listed(&app.ledger).len(), 10);
    }

    #[test]
    fn a_stored_name_that_no_longer_decodes_is_reported_not_skipped() {
        let ledger = Ledger::open_in_memory().unwrap();
        ledger
            .write(|tx| {
                Ok(tx.execute(
                    "UPDATE categories SET name = 'a' || char(0) || 'b' WHERE name = 'Bills'",
                    [],
                )?)
            })
            .unwrap();
        let result = ledger.list_categories();
        assert!(
            matches!(
                result,
                Err(Error::Sqlite(rusqlite::Error::FromSqlConversionFailure(
                    1,
                    ..
                )))
            ),
            "{result:?}"
        );
    }
}
