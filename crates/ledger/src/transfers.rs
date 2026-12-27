use std::collections::{BTreeMap, BTreeSet};

use rusqlite::{Connection, OptionalExtension, Transaction, params};

use crate::accounts::find_account;
use crate::changes::{Besides, Marks, changing, set_marks};
use crate::{AccountId, Change, Error, Ledger, Result, SetBy, TransactionId};

pub use suggestions::SuggestedTransfer;

pub(crate) mod suggestions;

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
pub(crate) struct StoredTransfer {
    pub(crate) named: Option<AccountId>,
    pub(crate) sides: Vec<TransactionId>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Pair {
    pub(crate) money_out: TransactionId,
    pub(crate) money_in: TransactionId,
}

#[derive(Clone, Copy)]
struct Side {
    id: TransactionId,
    account: AccountId,
    minor: i64,
    transfer: Option<TransferId>,
}

const NOT_A_TRANSFER: Marks = Marks {
    category: None,
    transfer: None,
    by: Some(SetBy::Hand),
};

impl Ledger {
    pub fn mark_transfers(
        &self,
        transactions: &[TransactionId],
        other_account: Option<AccountId>,
    ) -> Result<Change> {
        let transactions: BTreeSet<TransactionId> = transactions.iter().copied().collect();
        self.write(|tx| {
            if let Some(other) = other_account {
                find_account(tx, other)?;
            }
            let mut sides = Vec::with_capacity(transactions.len());
            for &transaction in &transactions {
                let side = find_side(tx, transaction)?;
                refuse_linked(tx, &side)?;
                if other_account == Some(side.account) {
                    return Err(Error::TransferNamesItsOwnAccount);
                }
                sides.push(side);
            }
            changing(tx, &transactions, || {
                for side in &sides {
                    let transfer = match side.transfer {
                        Some(transfer) => {
                            name_account(tx, transfer, other_account)?;
                            transfer
                        }
                        None => insert_transfer(tx, other_account)?,
                    };
                    make_side(tx, side.id, transfer)?;
                }
                Ok(Besides::default())
            })
        })
    }

    pub fn link_transfer(&self, one: TransactionId, other: TransactionId) -> Result<Change> {
        self.write(|tx| link(tx, one, other))
    }

    pub fn unmark_transfers(&self, transactions: &[TransactionId]) -> Result<Change> {
        self.write(|tx| {
            let mut transfers = BTreeMap::new();
            for &transaction in transactions {
                let transfer = find_side(tx, transaction)?
                    .transfer
                    .ok_or(Error::NotATransfer)?;
                transfers.insert(transfer, sides_of(tx, transfer)?);
            }
            let sides = transfers.values().flatten().copied().collect();
            changing(tx, &sides, || {
                let mut dismissed = Vec::new();
                for (&transfer, sides) in &transfers {
                    for &side in sides {
                        set_marks(tx, side, NOT_A_TRANSFER)?;
                    }
                    delete_transfer(tx, transfer)?;
                    if let [one, other] = sides[..] {
                        let pair = pair_of(tx, one, other)?;
                        if suggestions::dismiss(tx, pair)? {
                            dismissed.push(pair);
                        }
                    }
                }
                Ok(Besides {
                    dismissed,
                    ..Besides::default()
                })
            })
        })
    }
}

fn pair_of(conn: &Connection, one: TransactionId, other: TransactionId) -> Result<Pair> {
    let (money_out, money_in) = if find_side(conn, one)?.minor < 0 {
        (one, other)
    } else {
        (other, one)
    };
    Ok(Pair {
        money_out,
        money_in,
    })
}

fn link(tx: &Transaction<'_>, one: TransactionId, other: TransactionId) -> Result<Change> {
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
    changing(tx, &BTreeSet::from([first.id, second.id]), || {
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
        Ok(Besides::default())
    })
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

pub(crate) fn find_transfer(conn: &Connection, id: TransferId) -> Result<Option<StoredTransfer>> {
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

pub(crate) fn insert_transfer(
    tx: &Transaction<'_>,
    named: Option<AccountId>,
) -> Result<TransferId> {
    tx.execute(
        "INSERT INTO transfers (other_account_id) VALUES (?1)",
        [named.map(|account| account.0)],
    )?;
    Ok(TransferId(tx.last_insert_rowid()))
}

pub(crate) fn name_account(
    tx: &Transaction<'_>,
    id: TransferId,
    named: Option<AccountId>,
) -> Result<()> {
    tx.execute(
        "UPDATE transfers SET other_account_id = ?2 WHERE id = ?1",
        params![id.0, named.map(|account| account.0)],
    )?;
    Ok(())
}

pub(crate) fn delete_transfer(tx: &Transaction<'_>, id: TransferId) -> Result<()> {
    tx.execute("DELETE FROM transfers WHERE id = ?1", [id.0])?;
    Ok(())
}

fn make_side(tx: &Transaction<'_>, transaction: TransactionId, of: TransferId) -> Result<()> {
    let marks = Marks {
        category: None,
        transfer: Some(of),
        by: Some(SetBy::Hand),
    };
    set_marks(tx, transaction, marks)
}

#[cfg(test)]
mod histories;

#[cfg(test)]
pub(crate) mod tests;

#[cfg(test)]
pub(crate) use tests::assert_every_transfer_is_sound;
