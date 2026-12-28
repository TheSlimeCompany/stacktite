use std::collections::BTreeMap;

use rusqlite::types::Type;
use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};

use super::{Cadence, Source};
use crate::{AccountId, Result};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RecurringPaymentId(pub(crate) i64);

impl std::fmt::Display for RecurringPaymentId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Answer {
    Confirmed,
    Dismissed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct StoredAnswer {
    pub(super) id: RecurringPaymentId,
    pub(super) cadence: Cadence,
    pub(super) answer: Answer,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ChangedAnswer {
    before: Option<StoredAnswer>,
    after: StoredAnswer,
}

impl ChangedAnswer {
    pub(crate) fn is_nothing(&self) -> bool {
        self.before == Some(self.after)
    }
}

impl Answer {
    fn code(self) -> &'static str {
        match self {
            Answer::Confirmed => "confirmed",
            Answer::Dismissed => "dismissed",
        }
    }

    fn from_code(code: &str) -> Option<Self> {
        [Answer::Confirmed, Answer::Dismissed]
            .into_iter()
            .find(|answer| answer.code() == code)
    }
}

const ANSWERS: &str = "SELECT id, account_id, payee_text, cadence, answer FROM recurring_payments";

pub(super) fn all_answers(conn: &Connection) -> Result<BTreeMap<Source, StoredAnswer>> {
    let mut statement = conn.prepare_cached(ANSWERS)?;
    let rows = statement.query_map([], stored_answer)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub(super) fn find_answer(
    conn: &Connection,
    id: RecurringPaymentId,
) -> Result<Option<(Source, StoredAnswer)>> {
    Ok(conn
        .query_row(&format!("{ANSWERS} WHERE id = ?1"), [id.0], stored_answer)
        .optional()?)
}

pub(super) fn set_answer(
    tx: &Transaction<'_>,
    source: &Source,
    cadence: Cadence,
    answer: Answer,
) -> Result<ChangedAnswer> {
    let before = tx
        .query_row(
            &format!("{ANSWERS} WHERE account_id = ?1 AND payee_text = ?2"),
            params![source.account.0, source.text],
            stored_answer,
        )
        .optional()?
        .map(|(_, stored)| stored);
    let id = match before {
        Some(stored) => {
            update(tx, stored.id, cadence, answer)?;
            stored.id
        }
        None => {
            tx.execute(
                "INSERT INTO recurring_payments (account_id, payee_text, cadence, answer)
                 VALUES (?1, ?2, ?3, ?4)",
                params![source.account.0, source.text, cadence.code(), answer.code()],
            )?;
            RecurringPaymentId(tx.last_insert_rowid())
        }
    };
    Ok(ChangedAnswer {
        before,
        after: StoredAnswer {
            id,
            cadence,
            answer,
        },
    })
}

pub(crate) fn still_as_left(conn: &Connection, changed: &ChangedAnswer) -> Result<bool> {
    let now = find_answer(conn, changed.after.id)?;
    Ok(now.is_some_and(|(_, stored)| stored == changed.after))
}

pub(crate) fn put_back(tx: &Transaction<'_>, changed: &ChangedAnswer) -> Result<()> {
    match changed.before {
        Some(before) => update(tx, before.id, before.cadence, before.answer),
        None => {
            tx.execute(
                "DELETE FROM recurring_payments WHERE id = ?1",
                [changed.after.id.0],
            )?;
            Ok(())
        }
    }
}

fn update(
    tx: &Transaction<'_>,
    id: RecurringPaymentId,
    cadence: Cadence,
    answer: Answer,
) -> Result<()> {
    tx.execute(
        "UPDATE recurring_payments SET cadence = ?2, answer = ?3 WHERE id = ?1",
        params![id.0, cadence.code(), answer.code()],
    )?;
    Ok(())
}

fn stored_answer(row: &Row<'_>) -> rusqlite::Result<(Source, StoredAnswer)> {
    let unknown = |column: usize, text: &str| {
        rusqlite::Error::FromSqlConversionFailure(
            column,
            Type::Text,
            format!("{text:?} says nothing about a recurring payment").into(),
        )
    };
    let cadence: String = row.get(3)?;
    let answer: String = row.get(4)?;
    Ok((
        Source {
            account: AccountId(row.get(1)?),
            text: row.get(2)?,
        },
        StoredAnswer {
            id: RecurringPaymentId(row.get(0)?),
            cadence: Cadence::from_code(&cadence).ok_or_else(|| unknown(3, &cadence))?,
            answer: Answer::from_code(&answer).ok_or_else(|| unknown(4, &answer))?,
        },
    ))
}
