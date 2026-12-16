//! Use cases for categories: creating, listing and deleting them, and
//! setting or clearing one transaction's category.
//!
//! The `categories` table belongs to this module, and so does the
//! `category_id` column of `transactions`: both are only written here, and
//! only through [`Ledger::write`]. Rules and automatic categorising are not
//! here; they will propose a category, and setting it still goes through
//! [`Ledger::set_transaction_category`].

use rusqlite::types::Type;
use rusqlite::{Connection, OptionalExtension, Row, Transaction};
use stacktite_core::{Category, CategoryName, Swatch};

use crate::accounts::name_key;
use crate::{Error, Ledger, Result, Revision, TransactionId};

/// The ledger's id for a category. Ids are only ever handed out by the
/// ledger and never reused (ADR-0004), so one names the category it was
/// given to, or none if that was deleted.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CategoryId(pub(crate) i64);

/// Prints the bare number, so error messages read "category 7", not
/// "CategoryId(7)".
impl std::fmt::Display for CategoryId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

/// A category as the ledger stores it: its id and its details.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredCategory {
    pub id: CategoryId,
    pub category: Category,
}

impl Ledger {
    /// Stores a new category and returns it with the id and swatch it was
    /// given.
    ///
    /// The swatch is the one after the swatch of the last category ever
    /// created, going round from 8 to 1, so categories made one after another
    /// look different. Deleting a category doesn't hand its swatch out again
    /// early.
    ///
    /// Category names are unique by the same rule as account names: ignoring
    /// case, accent encoding, compatibility forms and whitespace between
    /// words. This fails with [`Error::DuplicateCategoryName`] if a stored
    /// category's name is the same as this one in that sense.
    pub fn create_category(&self, name: &CategoryName) -> Result<StoredCategory> {
        let key = name_key(name.as_str());
        self.write(|tx| {
            if let Some(existing) = name_taken(tx, &key)? {
                return Err(Error::DuplicateCategoryName {
                    name: name.as_str().to_owned(),
                    existing,
                });
            }
            let swatch = next_swatch(tx)?;
            tx.execute(
                "INSERT INTO categories (name, name_key, swatch) VALUES (?1, ?2, ?3)",
                rusqlite::params![name.as_str(), key, swatch.number()],
            )?;
            Ok(StoredCategory {
                id: CategoryId(tx.last_insert_rowid()),
                category: Category {
                    name: name.clone(),
                    swatch,
                },
            })
        })
    }

    /// Every category, with the [`Revision`] they were read at.
    ///
    /// Ordered by name key, compared byte by byte as UTF-8, as
    /// [`list_accounts`](Self::list_accounts) orders accounts: alphabetical
    /// ignoring case for unaccented English names.
    pub fn list_categories(&self) -> Result<(Revision, Vec<StoredCategory>)> {
        self.read_with_revision(|conn: &Connection| {
            let mut statement =
                conn.prepare("SELECT id, name, swatch FROM categories ORDER BY name_key, id")?;
            let rows = statement.query_map([], stored_category)?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }

    /// Deletes a category that no transaction uses.
    ///
    /// Fails with [`Error::CategoryInUse`], saying how many transactions use
    /// it, if any do: move them to another category, or clear theirs, first.
    /// Fails with [`Error::UnknownCategory`] if no category has this id,
    /// which includes one already deleted.
    pub fn delete_category(&self, id: CategoryId) -> Result<()> {
        self.write(|tx| {
            let name = category_name(tx, id)?;
            let used: i64 = tx.query_row(
                "SELECT count(*) FROM transactions WHERE category_id = ?1",
                [id.0],
                |row| row.get(0),
            )?;
            if used > 0 {
                return Err(Error::CategoryInUse {
                    name,
                    transactions: usize::try_from(used).unwrap_or(usize::MAX),
                });
            }
            tx.execute("DELETE FROM categories WHERE id = ?1", [id.0])?;
            Ok(())
        })
    }

    /// Puts one transaction in `category`, or, given `None`, leaves it
    /// uncategorised. A transaction has at most one category, so this
    /// replaces any it had.
    ///
    /// Fails with [`Error::UnknownTransaction`] or [`Error::UnknownCategory`]
    /// if either doesn't exist; nothing changes then.
    pub fn set_transaction_category(
        &self,
        transaction: TransactionId,
        category: Option<CategoryId>,
    ) -> Result<()> {
        self.write(|tx| {
            if let Some(category) = category {
                category_name(tx, category)?;
            }
            let changed = tx.execute(
                "UPDATE transactions SET category_id = ?1 WHERE id = ?2",
                rusqlite::params![category.map(|c| c.0), transaction.0],
            )?;
            if changed == 0 {
                return Err(Error::UnknownTransaction(transaction));
            }
            Ok(())
        })
    }
}

/// The stored name of the category whose key is `key`, if there is one.
fn name_taken(tx: &Transaction<'_>, key: &str) -> Result<Option<String>> {
    Ok(tx
        .query_row(
            "SELECT name FROM categories WHERE name_key = ?1",
            [key],
            |row| row.get(0),
        )
        .optional()?)
}

/// The stored name of category `id`, or [`Error::UnknownCategory`].
fn category_name(conn: &Connection, id: CategoryId) -> Result<String> {
    conn.query_row("SELECT name FROM categories WHERE id = ?1", [id.0], |row| {
        row.get(0)
    })
    .optional()?
    .ok_or(Error::UnknownCategory(id))
}

/// The swatch the next new category takes. Categories get swatches 1 to 8
/// in turn by id, so it follows from the highest id ever used, which
/// `sqlite_sequence` keeps even after that category is deleted. The starter
/// set in migration 5 follows the same turn.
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

/// Decodes one row of `id, name, swatch`. A stored value that no longer
/// makes a valid category is reported as a conversion error on its column
/// rather than skipped.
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
    Ok(StoredCategory {
        id: CategoryId(row.get(0)?),
        category: Category { name, swatch },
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

    /// A ledger with no categories, so tests can count from swatch 1.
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

    /// Stores `count` transactions in `account` and returns their ids.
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
        let (_, page) = ledger.list_transactions(None, None, 500).unwrap();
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
                ("Transfers".to_owned(), 1),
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
        assert_eq!(names.len(), 9);
        assert!(!names.contains(&"Other".to_owned()));
    }

    #[test]
    fn creates_and_lists_a_category_with_the_revision_read_at() {
        let file = TempLedger::new();
        for ledger in [file.ledger.clone(), Ledger::open_in_memory().unwrap()] {
            let (before, _) = ledger.list_categories().unwrap();
            assert_eq!(before, ledger.revision().unwrap());

            let created = ledger.create_category(&name("Pets")).unwrap();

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
        // The starter set ends on swatch 2.
        let created = ledger.create_category(&name("Pets")).unwrap();
        assert_eq!(created.category.swatch.number(), 3);
    }

    #[test]
    fn new_categories_take_swatches_in_turn_going_round_after_eight() {
        let ledger = without_starters();
        let swatches: Vec<u8> = (0..10)
            .map(|n| {
                ledger
                    .create_category(&name(&format!("Category {n}")))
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
        let pets = ledger.create_category(&name("Pets")).unwrap();
        ledger.delete_category(pets.id).unwrap();

        let gifts = ledger.create_category(&name("Gifts")).unwrap();

        assert_eq!(pets.category.swatch.number(), 3);
        assert_eq!(gifts.category.swatch.number(), 4);
        assert!(gifts.id > pets.id);
    }

    #[test]
    fn names_are_unique_ignoring_case() {
        let ledger = Ledger::open_in_memory().unwrap();
        for duplicate in ["groceries", "GROCERIES", "  gRoCeRiEs ", "Eating  out"] {
            let err = ledger.create_category(&name(duplicate)).unwrap_err();
            assert!(
                matches!(&err, Error::DuplicateCategoryName { name, .. } if name == duplicate.trim()),
                "{duplicate:?}: {err:?}"
            );
        }
        assert_eq!(listed(&ledger).len(), 10);
        let err = ledger.create_category(&name("GROCERIES")).unwrap_err();
        assert_eq!(
            err.to_string(),
            "a category named \"Groceries\" already exists, so \"GROCERIES\" can't be used"
        );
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
            ledger
                .set_transaction_category(ids[0], Some(groceries))
                .unwrap();
            assert_ne!(ledger.revision().unwrap(), before);
            assert_eq!(category_of(&ledger, ids[0]), Some(groceries));
            assert_eq!(category_of(&ledger, ids[1]), None);

            ledger
                .set_transaction_category(ids[0], Some(eating_out))
                .unwrap();
            assert_eq!(category_of(&ledger, ids[0]), Some(eating_out));

            ledger.set_transaction_category(ids[0], None).unwrap();
            assert_eq!(category_of(&ledger, ids[0]), None);
        }
    }

    #[test]
    fn setting_an_unknown_transaction_or_category_changes_nothing() {
        let ledger = Ledger::open_in_memory().unwrap();
        let account = account(&ledger);
        let ids = transactions(&ledger, account, 1);
        let bills = id_of(&ledger, "Bills");
        ledger
            .set_transaction_category(ids[0], Some(bills))
            .unwrap();

        let missing = CategoryId(404);
        let err = ledger
            .set_transaction_category(ids[0], Some(missing))
            .unwrap_err();
        assert!(
            matches!(err, Error::UnknownCategory(id) if id == missing),
            "{err:?}"
        );
        assert_eq!(category_of(&ledger, ids[0]), Some(bills));

        let ghost = TransactionId(404);
        let err = ledger
            .set_transaction_category(ghost, Some(bills))
            .unwrap_err();
        assert!(
            matches!(err, Error::UnknownTransaction(id) if id == ghost),
            "{err:?}"
        );
        let err = ledger.set_transaction_category(ghost, None).unwrap_err();
        assert!(matches!(err, Error::UnknownTransaction(_)), "{err:?}");
    }

    #[test]
    fn deleting_a_category_in_use_is_refused_with_how_many_use_it() {
        let ledger = Ledger::open_in_memory().unwrap();
        let account = account(&ledger);
        let ids = transactions(&ledger, account, 3);
        let groceries = id_of(&ledger, "Groceries");
        for &id in &ids {
            ledger
                .set_transaction_category(id, Some(groceries))
                .unwrap();
        }

        let err = ledger.delete_category(groceries).unwrap_err();
        assert!(
            matches!(&err, Error::CategoryInUse { name, transactions: 3 } if name == "Groceries"),
            "{err:?}"
        );
        assert_eq!(
            err.to_string(),
            "the category \"Groceries\" is used by 3 transactions, so it can't be deleted \
             until they are moved to another category"
        );
        assert_eq!(listed(&ledger).len(), 10);

        // Once its transactions are moved, it can go.
        ledger.set_transaction_category(ids[0], None).unwrap();
        ledger.set_transaction_category(ids[1], None).unwrap();
        let err = ledger.delete_category(groceries).unwrap_err();
        assert_eq!(
            err.to_string(),
            "the category \"Groceries\" is used by 1 transaction, so it can't be deleted \
             until it is moved to another category"
        );
        ledger.set_transaction_category(ids[2], None).unwrap();
        ledger.delete_category(groceries).unwrap();
        assert_eq!(listed(&ledger).len(), 9);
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

    #[test]
    fn a_deleted_categorys_name_can_be_used_again() {
        let ledger = Ledger::open_in_memory().unwrap();
        ledger.delete_category(id_of(&ledger, "Other")).unwrap();
        let again = ledger.create_category(&name("other")).unwrap();
        assert_eq!(again.category.name.as_str(), "other");
    }

    #[test]
    fn sees_categories_created_by_another_process() {
        let app = TempLedger::new();
        let (before, _) = app.ledger.list_categories().unwrap();

        let mcp = Ledger::open(&app.path).unwrap();
        mcp.create_category(&name("Pets")).unwrap();

        assert_ne!(app.ledger.revision().unwrap(), before);
        assert_eq!(listed(&app.ledger).len(), 11);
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
