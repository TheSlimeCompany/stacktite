use std::collections::{BTreeMap, BTreeSet};

use rusqlite::{Connection, OptionalExtension, Transaction, params};

use crate::categories::{delete_if_unused, find_category};
use crate::transfers::{
    Pair, StoredTransfer, delete_transfer, find_transfer, insert_transfer, name_account,
    suggestions,
};
use crate::{
    AccountId, CategoryId, Error, Ledger, Result, StoredCategory, TransactionId, TransferId,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    transactions: Vec<ChangedTransaction>,
    transfers: Vec<ChangedTransfer>,
    dismissed: Vec<Pair>,
    created: Option<StoredCategory>,
}

impl Change {
    pub fn is_empty(&self) -> bool {
        self.transactions
            .iter()
            .all(|changed| changed.before == changed.after)
            && self
                .transfers
                .iter()
                .all(|changed| changed.before == changed.after)
            && self.dismissed.is_empty()
            && self.created.is_none()
    }

    pub fn transactions(&self) -> impl Iterator<Item = TransactionId> + '_ {
        self.transactions.iter().map(|changed| changed.id)
    }

    pub fn categories_cleared(&self) -> impl Iterator<Item = (TransactionId, CategoryId)> + '_ {
        self.transactions
            .iter()
            .filter(|changed| changed.after.category.is_none())
            .filter_map(|changed| Some((changed.id, changed.before.category?)))
    }

    pub fn accounts_named_before(&self) -> impl Iterator<Item = (TransactionId, AccountId)> + '_ {
        self.transfers
            .iter()
            .filter_map(|changed| changed.before.as_ref())
            .filter_map(|before| Some((*before.sides.first()?, before.named?)))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ChangedTransaction {
    id: TransactionId,
    before: Marks,
    after: Marks,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Marks {
    pub(crate) category: Option<CategoryId>,
    pub(crate) transfer: Option<TransferId>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ChangedTransfer {
    id: TransferId,
    before: Option<StoredTransfer>,
    after: Option<StoredTransfer>,
}

#[derive(Debug, Default)]
pub(crate) struct Besides {
    pub(crate) dismissed: Vec<Pair>,
    pub(crate) created: Option<StoredCategory>,
}

impl Ledger {
    pub fn undo_change(&self, change: &Change) -> Result<()> {
        self.write(|tx| {
            if !still_as_left(tx, change)? {
                return Err(Error::ChangeOutdated);
            }
            put_back(tx, change)
        })
    }
}

pub(crate) fn changing(
    tx: &Transaction<'_>,
    transactions: &BTreeSet<TransactionId>,
    change: impl FnOnce() -> Result<Besides>,
) -> Result<Change> {
    let before = marks_of(tx, transactions)?;
    let mut transfers_before = transfers_in(tx, &before)?;
    let Besides { dismissed, created } = change()?;
    let after = marks_of(tx, transactions)?;
    let mut transfers_after = transfers_in(tx, &after)?;

    let ids: BTreeSet<TransferId> = transfers_before
        .keys()
        .chain(transfers_after.keys())
        .copied()
        .collect();
    Ok(Change {
        transactions: transactions
            .iter()
            .zip(before.into_iter().zip(after))
            .map(|(&id, (before, after))| ChangedTransaction { id, before, after })
            .collect(),
        transfers: ids
            .into_iter()
            .map(|id| ChangedTransfer {
                id,
                before: transfers_before.remove(&id),
                after: transfers_after.remove(&id),
            })
            .collect(),
        dismissed,
        created,
    })
}

fn marks_of(conn: &Connection, transactions: &BTreeSet<TransactionId>) -> Result<Vec<Marks>> {
    transactions
        .iter()
        .map(|&id| find_marks(conn, id)?.ok_or(Error::UnknownTransaction(id)))
        .collect()
}

fn transfers_in(
    conn: &Connection,
    marks: &[Marks],
) -> Result<BTreeMap<TransferId, StoredTransfer>> {
    let ids: BTreeSet<TransferId> = marks.iter().filter_map(|marks| marks.transfer).collect();
    ids.into_iter()
        .filter_map(|id| {
            find_transfer(conn, id)
                .transpose()
                .map(|found| Ok((id, found?)))
        })
        .collect()
}

fn still_as_left(tx: &Transaction<'_>, change: &Change) -> Result<bool> {
    for transaction in &change.transactions {
        if find_marks(tx, transaction.id)? != Some(transaction.after) {
            return Ok(false);
        }
        if let Some(category) = transaction.before.category
            && !exists(tx, "categories", category.0)?
        {
            return Ok(false);
        }
    }
    for transfer in &change.transfers {
        if find_transfer(tx, transfer.id)? != transfer.after {
            return Ok(false);
        }
        if let Some(named) = transfer.before.as_ref().and_then(|before| before.named)
            && !exists(tx, "accounts", named.0)?
        {
            return Ok(false);
        }
    }
    for &pair in &change.dismissed {
        if !suggestions::is_dismissed(tx, pair)? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn put_back(tx: &Transaction<'_>, change: &Change) -> Result<()> {
    for transaction in &change.transactions {
        set_marks(tx, transaction.id, Marks::default())?;
    }
    let mut under_new_id = BTreeMap::new();
    for transfer in &change.transfers {
        match (&transfer.before, &transfer.after) {
            (Some(before), Some(_)) => name_account(tx, transfer.id, before.named)?,
            (Some(before), None) => {
                under_new_id.insert(transfer.id, insert_transfer(tx, before.named)?);
            }
            (None, Some(_)) => delete_transfer(tx, transfer.id)?,
            (None, None) => {}
        }
    }
    for transaction in &change.transactions {
        let Marks { category, transfer } = transaction.before;
        let transfer = transfer.map(|id| under_new_id.get(&id).copied().unwrap_or(id));
        set_marks(tx, transaction.id, Marks { category, transfer })?;
    }
    for &pair in &change.dismissed {
        suggestions::restore(tx, pair)?;
    }
    if let Some(created) = &change.created
        && find_category(tx, created.id)?.as_ref() == Some(created)
    {
        delete_if_unused(tx, created.id)?;
    }
    Ok(())
}

pub(crate) fn find_marks(conn: &Connection, id: TransactionId) -> Result<Option<Marks>> {
    let mut statement =
        conn.prepare_cached("SELECT category_id, transfer_id FROM transactions WHERE id = ?1")?;
    Ok(statement
        .query_row([id.0], |row| {
            Ok(Marks {
                category: row.get::<_, Option<i64>>(0)?.map(CategoryId),
                transfer: row.get::<_, Option<i64>>(1)?.map(TransferId),
            })
        })
        .optional()?)
}

pub(crate) fn set_marks(
    tx: &Transaction<'_>,
    transaction: TransactionId,
    marks: Marks,
) -> Result<()> {
    tx.prepare_cached("UPDATE transactions SET category_id = ?2, transfer_id = ?3 WHERE id = ?1")?
        .execute(params![
            transaction.0,
            marks.category.map(|category| category.0),
            marks.transfer.map(|transfer| transfer.0),
        ])?;
    Ok(())
}

fn exists(conn: &Connection, table: &str, id: i64) -> Result<bool> {
    let sql = format!("SELECT EXISTS (SELECT 1 FROM {table} WHERE id = ?1)");
    let mut statement = conn.prepare_cached(&sql)?;
    Ok(statement.query_row([id], |row| row.get(0))?)
}

#[cfg(test)]
mod tests;
