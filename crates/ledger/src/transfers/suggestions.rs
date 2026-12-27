use std::cmp::Reverse;
use std::collections::{BTreeSet, HashSet};

use rusqlite::{Connection, Transaction, params};

use super::{Pair, link};
use crate::changes::{Besides, changing};
use crate::transactions::find_transaction;
use crate::{Change, Error, Ledger, Result, Revision, StoredTransaction, TransactionId};

pub(super) const MOST_DAYS_APART: u32 = 4;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SuggestedTransfer {
    pub money_out: StoredTransaction,
    pub money_in: StoredTransaction,
}

impl Ledger {
    pub fn suggested_transfers(&self) -> Result<(Revision, Vec<SuggestedTransfer>)> {
        self.read_with_revision(|conn| {
            chosen_pairs(conn)?
                .into_iter()
                .map(|likely| find_suggested(conn, likely.pair))
                .collect()
        })
    }

    pub fn accept_suggested_transfer(
        &self,
        money_out: TransactionId,
        money_in: TransactionId,
    ) -> Result<Change> {
        self.write(|tx| {
            let pair = Pair {
                money_out,
                money_in,
            };
            if !is_likely(tx, pair)? {
                return Err(Error::SuggestedChanged);
            }
            link(tx, money_out, money_in)
        })
    }

    pub fn dismiss_suggested_transfer(
        &self,
        money_out: TransactionId,
        money_in: TransactionId,
    ) -> Result<Change> {
        self.write(|tx| {
            let pair = Pair {
                money_out,
                money_in,
            };
            if !is_dismissed(tx, pair)? && !is_likely(tx, pair)? {
                return Err(Error::SuggestedChanged);
            }
            changing(tx, &BTreeSet::new(), || {
                let added = dismiss(tx, pair)?;
                Ok(Besides {
                    dismissed: added.then_some(pair).into_iter().collect(),
                    ..Besides::default()
                })
            })
        })
    }

    pub fn restore_suggested_transfer(
        &self,
        money_out: TransactionId,
        money_in: TransactionId,
    ) -> Result<()> {
        self.write(|tx| {
            restore(
                tx,
                Pair {
                    money_out,
                    money_in,
                },
            )
        })
    }
}

pub(crate) struct LikelyPair {
    pub(crate) pair: Pair,
    pub(crate) out_day: i64,
    pub(crate) in_day: i64,
    pub(crate) out_uncategorised: bool,
    pub(crate) in_uncategorised: bool,
    pub(crate) out_in_transfer: bool,
    pub(crate) in_in_transfer: bool,
    pub(crate) minor: i64,
    pub(crate) currency: String,
}

pub(crate) fn find_suggested(conn: &Connection, pair: Pair) -> Result<SuggestedTransfer> {
    Ok(SuggestedTransfer {
        money_out: find_transaction(conn, pair.money_out)?,
        money_in: find_transaction(conn, pair.money_in)?,
    })
}

pub(crate) fn chosen_pairs(conn: &Connection) -> Result<Vec<LikelyPair>> {
    let mut statement = conn.prepare(&likely_pairs(""))?;
    let rows = statement.query_map([], |row| {
        Ok(LikelyPair {
            pair: Pair {
                money_out: TransactionId(row.get(0)?),
                money_in: TransactionId(row.get(1)?),
            },
            out_day: row.get(2)?,
            in_day: row.get(3)?,
            out_uncategorised: row.get(4)?,
            in_uncategorised: row.get(5)?,
            out_in_transfer: row.get(6)?,
            in_in_transfer: row.get(7)?,
            minor: row.get(8)?,
            currency: row.get(9)?,
        })
    })?;
    let mut likely = rows.collect::<rusqlite::Result<Vec<_>>>()?;
    likely.sort_unstable_by_key(|likely| {
        (
            likely.out_day.abs_diff(likely.in_day),
            likely.out_day,
            likely.pair.money_out,
            likely.pair.money_in,
        )
    });

    let mut taken = HashSet::new();
    likely.retain(|LikelyPair { pair, .. }| {
        let free = !taken.contains(&pair.money_out) && !taken.contains(&pair.money_in);
        if free {
            taken.extend([pair.money_out, pair.money_in]);
        }
        free
    });
    likely.sort_unstable_by_key(|likely| {
        Reverse((likely.out_day.max(likely.in_day), likely.pair.money_out))
    });
    Ok(likely)
}

fn is_likely(conn: &Connection, pair: Pair) -> Result<bool> {
    let sql = likely_pairs("AND o.id = ?1 AND i.id = ?2");
    let mut statement = conn.prepare(&sql)?;
    Ok(statement.exists(params![pair.money_out.0, pair.money_in.0])?)
}

fn likely_pairs(only: &str) -> String {
    let could_be_linked = |side: &str, other: &str| {
        format!(
            "({side}.transfer_id IS NULL OR EXISTS (
                 SELECT 1 FROM transfers f
                 WHERE f.id = {side}.transfer_id
                   AND (f.other_account_id IS NULL OR f.other_account_id = {other}.account_id)
                   AND NOT EXISTS (
                       SELECT 1 FROM transactions s
                       WHERE s.transfer_id = f.id AND s.id <> {side}.id
                   )
             ))"
        )
    };
    format!(
        "SELECT o.id, i.id, unixepoch(o.posted) / 86400, unixepoch(i.posted) / 86400,
                o.category_id IS NULL AND o.transfer_id IS NULL,
                i.category_id IS NULL AND i.transfer_id IS NULL,
                o.transfer_id IS NOT NULL, i.transfer_id IS NOT NULL,
                i.amount_minor, ia.currency
         FROM transactions i
         CROSS JOIN transactions o
             ON o.amount_minor = -i.amount_minor
            AND o.posted >= date(i.posted, '-{MOST_DAYS_APART} days')
            AND o.posted <= coalesce(date(i.posted, '+{MOST_DAYS_APART} days'), '9999-12-31')
         CROSS JOIN accounts ia ON ia.id = i.account_id
         CROSS JOIN accounts oa ON oa.id = o.account_id
         WHERE i.amount_minor > 0
           AND o.account_id <> i.account_id
           AND oa.currency = ia.currency
           AND {}
           AND {}
           AND NOT EXISTS (
               SELECT 1 FROM dismissed_transfers d
               WHERE d.money_out_id = o.id AND d.money_in_id = i.id
           )
           {only}",
        could_be_linked("o", "i"),
        could_be_linked("i", "o"),
    )
}

pub(crate) fn is_dismissed(conn: &Connection, pair: Pair) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS (
             SELECT 1 FROM dismissed_transfers WHERE money_out_id = ?1 AND money_in_id = ?2
         )",
        [pair.money_out.0, pair.money_in.0],
        |row| row.get(0),
    )?)
}

pub(crate) fn dismiss(tx: &Transaction<'_>, pair: Pair) -> Result<bool> {
    let added = tx.execute(
        "INSERT INTO dismissed_transfers (money_out_id, money_in_id) VALUES (?1, ?2)
         ON CONFLICT DO NOTHING",
        [pair.money_out.0, pair.money_in.0],
    )?;
    Ok(added > 0)
}

pub(crate) fn restore(tx: &Transaction<'_>, pair: Pair) -> Result<()> {
    tx.execute(
        "DELETE FROM dismissed_transfers WHERE money_out_id = ?1 AND money_in_id = ?2",
        [pair.money_out.0, pair.money_in.0],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests;
