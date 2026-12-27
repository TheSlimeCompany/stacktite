use std::collections::{BTreeMap, BTreeSet};

use rusqlite::{Connection, OptionalExtension, Transaction, params};

use crate::accounts::find_account;
use crate::{AccountId, CategoryId, Error, Ledger, Result, TransactionId};

pub use suggestions::SuggestedTransfer;

mod suggestions;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TransferId(pub(crate) i64);

impl std::fmt::Display for TransferId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TransferSide {
    pub id: TransferId,
    pub other_account: Option<AccountId>,
    pub other_side: Option<TransactionId>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TransferChange {
    transactions: Vec<ChangedTransaction>,
    transfers: Vec<ChangedTransfer>,
    dismissed: Option<Pair>,
}

impl TransferChange {
    pub fn categories_cleared(&self) -> impl Iterator<Item = (TransactionId, CategoryId)> + '_ {
        self.transactions
            .iter()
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Marks {
    category: Option<CategoryId>,
    transfer: Option<TransferId>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ChangedTransfer {
    id: TransferId,
    before: Option<StoredTransfer>,
    after: Option<StoredTransfer>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct StoredTransfer {
    named: Option<AccountId>,
    sides: Vec<TransactionId>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Pair {
    money_out: TransactionId,
    money_in: TransactionId,
}

#[derive(Clone, Copy)]
struct Side {
    id: TransactionId,
    account: AccountId,
    minor: i64,
    transfer: Option<TransferId>,
}

impl Ledger {
    pub fn mark_transfer(
        &self,
        transaction: TransactionId,
        other_account: Option<AccountId>,
    ) -> Result<TransferChange> {
        self.write(|tx| {
            let side = find_side(tx, transaction)?;
            refuse_linked(tx, &side)?;
            if let Some(other) = other_account {
                find_account(tx, other)?;
                if other == side.account {
                    return Err(Error::TransferNamesItsOwnAccount);
                }
            }
            changing(tx, &[transaction], || {
                match side.transfer {
                    Some(transfer) => name_account(tx, transfer, other_account)?,
                    None => {
                        let transfer = insert_transfer(tx, other_account)?;
                        make_side(tx, transaction, transfer)?;
                    }
                }
                Ok(None)
            })
        })
    }

    pub fn link_transfer(
        &self,
        one: TransactionId,
        other: TransactionId,
    ) -> Result<TransferChange> {
        self.write(|tx| link(tx, one, other))
    }

    pub fn unmark_transfer(&self, transaction: TransactionId) -> Result<TransferChange> {
        self.write(|tx| {
            let transfer = find_side(tx, transaction)?
                .transfer
                .ok_or(Error::NotATransfer)?;
            let sides = sides_of(tx, transfer)?;
            changing(tx, &sides, || {
                for &side in &sides {
                    clear_marks(tx, side)?;
                }
                delete_transfer(tx, transfer)?;
                let [one, other] = sides[..] else {
                    return Ok(None);
                };
                let pair = if find_side(tx, one)?.minor < 0 {
                    Pair {
                        money_out: one,
                        money_in: other,
                    }
                } else {
                    Pair {
                        money_out: other,
                        money_in: one,
                    }
                };
                Ok(suggestions::dismiss(tx, pair)?.then_some(pair))
            })
        })
    }

    pub fn undo_transfer_change(&self, change: &TransferChange) -> Result<()> {
        self.write(|tx| {
            if !still_as_left(tx, change)? {
                return Err(Error::TransferChangeOutdated);
            }
            put_back(tx, change)
        })
    }
}

fn link(tx: &Transaction<'_>, one: TransactionId, other: TransactionId) -> Result<TransferChange> {
    let sides = [
        find_side(tx, one.min(other))?,
        find_side(tx, one.max(other))?,
    ];
    let [first, second] = &sides;
    for side in &sides {
        refuse_linked(tx, side)?;
    }
    if first.account == second.account {
        return Err(Error::TransferWithinOneAccount);
    }
    if first.minor == 0 || second.minor == 0 {
        return Err(Error::TransferOfNothing);
    }
    if (first.minor < 0) == (second.minor < 0) {
        return Err(Error::TransferOneWay);
    }
    let mut marked: Vec<TransferId> = sides.iter().filter_map(|side| side.transfer).collect();
    marked.sort_unstable();
    changing(tx, &[first.id, second.id], || {
        let kept = match marked.first() {
            Some(&kept) => {
                name_account(tx, kept, None)?;
                kept
            }
            None => insert_transfer(tx, None)?,
        };
        for side in &sides {
            make_side(tx, side.id, kept)?;
        }
        if let Some(&merged) = marked.get(1) {
            delete_transfer(tx, merged)?;
        }
        Ok(None)
    })
}

fn changing(
    tx: &Transaction<'_>,
    transactions: &[TransactionId],
    change: impl FnOnce() -> Result<Option<Pair>>,
) -> Result<TransferChange> {
    let marks = || -> Result<Vec<Marks>> {
        transactions
            .iter()
            .map(|&id| find_marks(tx, id)?.ok_or(Error::UnknownTransaction(id)))
            .collect()
    };
    let transfers_in = |marks: &[Marks]| -> Result<BTreeMap<TransferId, StoredTransfer>> {
        let ids: BTreeSet<TransferId> = marks.iter().filter_map(|marks| marks.transfer).collect();
        ids.into_iter()
            .filter_map(|id| {
                find_transfer(tx, id)
                    .transpose()
                    .map(|found| Ok((id, found?)))
            })
            .collect()
    };
    let before = marks()?;
    let mut transfers_before = transfers_in(&before)?;
    let dismissed = change()?;
    let after = marks()?;
    let mut transfers_after = transfers_in(&after)?;

    let ids: BTreeSet<TransferId> = transfers_before
        .keys()
        .chain(transfers_after.keys())
        .copied()
        .collect();
    Ok(TransferChange {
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
    })
}

fn still_as_left(tx: &Transaction<'_>, change: &TransferChange) -> Result<bool> {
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
    match change.dismissed {
        Some(pair) => suggestions::is_dismissed(tx, pair),
        None => Ok(true),
    }
}

fn put_back(tx: &Transaction<'_>, change: &TransferChange) -> Result<()> {
    for transaction in &change.transactions {
        clear_marks(tx, transaction.id)?;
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
    if let Some(pair) = change.dismissed {
        suggestions::restore(tx, pair)?;
    }
    Ok(())
}

pub(crate) fn is_transfer(conn: &Connection, transaction: TransactionId) -> Result<bool> {
    Ok(find_marks(conn, transaction)?.is_some_and(|marks| marks.transfer.is_some()))
}

pub(crate) fn delete_transfers_without_a_side(tx: &Transaction<'_>) -> Result<()> {
    tx.execute(
        "DELETE FROM transfers
         WHERE NOT EXISTS (SELECT 1 FROM transactions t WHERE t.transfer_id = transfers.id)",
        [],
    )?;
    Ok(())
}

fn find_side(conn: &Connection, id: TransactionId) -> Result<Side> {
    conn.query_row(
        "SELECT account_id, amount_minor, transfer_id FROM transactions WHERE id = ?1",
        [id.0],
        |row| {
            Ok(Side {
                id,
                account: AccountId(row.get(0)?),
                minor: row.get(1)?,
                transfer: row.get::<_, Option<i64>>(2)?.map(TransferId),
            })
        },
    )
    .optional()?
    .ok_or(Error::UnknownTransaction(id))
}

fn refuse_linked(conn: &Connection, side: &Side) -> Result<()> {
    match side.transfer {
        Some(transfer) if sides_of(conn, transfer)?.len() > 1 => Err(Error::TransferAlreadyLinked),
        _ => Ok(()),
    }
}

fn find_marks(conn: &Connection, id: TransactionId) -> Result<Option<Marks>> {
    Ok(conn
        .query_row(
            "SELECT category_id, transfer_id FROM transactions WHERE id = ?1",
            [id.0],
            |row| {
                Ok(Marks {
                    category: row.get::<_, Option<i64>>(0)?.map(CategoryId),
                    transfer: row.get::<_, Option<i64>>(1)?.map(TransferId),
                })
            },
        )
        .optional()?)
}

fn find_transfer(conn: &Connection, id: TransferId) -> Result<Option<StoredTransfer>> {
    let named = conn
        .query_row(
            "SELECT other_account_id FROM transfers WHERE id = ?1",
            [id.0],
            |row| row.get::<_, Option<i64>>(0),
        )
        .optional()?;
    named
        .map(|named| {
            Ok(StoredTransfer {
                named: named.map(AccountId),
                sides: sides_of(conn, id)?,
            })
        })
        .transpose()
}

fn sides_of(conn: &Connection, transfer: TransferId) -> Result<Vec<TransactionId>> {
    let mut statement =
        conn.prepare_cached("SELECT id FROM transactions WHERE transfer_id = ?1 ORDER BY id")?;
    let rows = statement.query_map([transfer.0], |row| row.get(0).map(TransactionId))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn exists(conn: &Connection, table: &str, id: i64) -> Result<bool> {
    let sql = format!("SELECT EXISTS (SELECT 1 FROM {table} WHERE id = ?1)");
    Ok(conn.query_row(&sql, [id], |row| row.get(0))?)
}

fn insert_transfer(tx: &Transaction<'_>, named: Option<AccountId>) -> Result<TransferId> {
    tx.execute(
        "INSERT INTO transfers (other_account_id) VALUES (?1)",
        [named.map(|account| account.0)],
    )?;
    Ok(TransferId(tx.last_insert_rowid()))
}

fn name_account(tx: &Transaction<'_>, id: TransferId, named: Option<AccountId>) -> Result<()> {
    tx.execute(
        "UPDATE transfers SET other_account_id = ?2 WHERE id = ?1",
        params![id.0, named.map(|account| account.0)],
    )?;
    Ok(())
}

fn delete_transfer(tx: &Transaction<'_>, id: TransferId) -> Result<()> {
    tx.execute("DELETE FROM transfers WHERE id = ?1", [id.0])?;
    Ok(())
}

fn make_side(tx: &Transaction<'_>, transaction: TransactionId, of: TransferId) -> Result<()> {
    let marks = Marks {
        category: None,
        transfer: Some(of),
    };
    set_marks(tx, transaction, marks)
}

fn clear_marks(tx: &Transaction<'_>, transaction: TransactionId) -> Result<()> {
    let marks = Marks {
        category: None,
        transfer: None,
    };
    set_marks(tx, transaction, marks)
}

fn set_marks(tx: &Transaction<'_>, transaction: TransactionId, marks: Marks) -> Result<()> {
    tx.execute(
        "UPDATE transactions SET category_id = ?2, transfer_id = ?3 WHERE id = ?1",
        params![
            transaction.0,
            marks.category.map(|category| category.0),
            marks.transfer.map(|transfer| transfer.0),
        ],
    )?;
    Ok(())
}

#[cfg(test)]
mod histories;

#[cfg(test)]
mod tests;

#[cfg(test)]
pub(crate) use tests::assert_every_transfer_is_sound;
