use std::cmp::Ordering;
use std::collections::HashSet;

use rusqlite::{Connection, OptionalExtension, params};
use stacktite_core::Date;

use crate::filter::UNCATEGORISED;
use crate::transactions::{OTHER_SIDE, STORED_COLUMNS, stored_transaction};
use crate::transfers::suggestions::{LikelyPair, chosen_pairs, find_suggested};
use crate::{Ledger, Period, Result, Revision, StoredTransaction, SuggestedTransfer};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ToReview {
    Uncategorised(StoredTransaction),
    Transfer(Box<SuggestedTransfer>),
}

impl ToReview {
    pub fn dated_by(&self) -> &StoredTransaction {
        match self {
            ToReview::Uncategorised(transaction) => transaction,
            ToReview::Transfer(suggested) => &suggested.money_out,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Review {
    pub oldest: Vec<ToReview>,
    pub count: usize,
    pub earlier: usize,
    pub later: usize,
    pub last_import: Option<Date>,
}

impl Ledger {
    pub fn review(&self, period: Option<Period>, most: usize) -> Result<(Revision, Review)> {
        self.read_with_revision(|conn| review(conn, period, most))
    }
}

pub(crate) struct Span {
    first: String,
    last: String,
    first_day: i64,
    last_day: i64,
}

impl Span {
    pub(crate) fn new(conn: &Connection, period: Option<Period>) -> Result<Self> {
        let (first, last) = match period {
            Some(period) => (
                period.first().to_iso_string(),
                period.last().to_iso_string(),
            ),
            None => ("0001-01-01".to_owned(), "9999-12-31".to_owned()),
        };
        let (first_day, last_day) = conn.query_row(
            "SELECT unixepoch(?1) / 86400, unixepoch(?2) / 86400",
            [&first, &last],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        Ok(Span {
            first,
            last,
            first_day,
            last_day,
        })
    }

    pub(crate) fn place(&self, day: i64) -> Ordering {
        if day < self.first_day {
            Ordering::Less
        } else if day > self.last_day {
            Ordering::Greater
        } else {
            Ordering::Equal
        }
    }

    fn place_of_pair(&self, pair: &LikelyPair) -> Ordering {
        let (out, into) = (self.place(pair.out_day), self.place(pair.in_day));
        if out == into { out } else { Ordering::Equal }
    }
}

#[derive(Default)]
struct Counts {
    earlier: i64,
    within: i64,
    later: i64,
}

impl Counts {
    fn add(&mut self, place: Ordering, by: i64) {
        *match place {
            Ordering::Less => &mut self.earlier,
            Ordering::Equal => &mut self.within,
            Ordering::Greater => &mut self.later,
        } += by;
    }
}

fn review(conn: &Connection, period: Option<Period>, most: usize) -> Result<Review> {
    let span = Span::new(conn, period)?;
    let mut counts = count_uncategorised(conn, &span)?;
    let mut paired = HashSet::new();
    let mut within = Vec::new();
    for likely in chosen_pairs(conn)? {
        let place = span.place_of_pair(&likely);
        counts.add(place, 1);
        for (uncategorised, id, day) in [
            (
                likely.out_uncategorised,
                likely.pair.money_out,
                likely.out_day,
            ),
            (likely.in_uncategorised, likely.pair.money_in, likely.in_day),
        ] {
            if uncategorised {
                counts.add(span.place(day), -1);
                paired.insert(id);
            }
        }
        if place == Ordering::Equal {
            within.push(likely);
        }
    }
    within.sort_unstable_by_key(|likely| (likely.out_day, likely.pair.money_out));

    let mut oldest = Vec::new();
    if most > 0 {
        let sql = format!(
            "SELECT {STORED_COLUMNS}
             FROM transactions AS t
             CROSS JOIN accounts AS a ON a.id = t.account_id
             {OTHER_SIDE}
             WHERE t.posted >= ?1 AND t.posted <= ?2 AND {UNCATEGORISED}
             ORDER BY t.posted, t.id"
        );
        let mut statement = conn.prepare_cached(&sql)?;
        let rows = statement.query_map([&span.first, &span.last], stored_transaction)?;
        for row in rows {
            let transaction = row?;
            if !paired.contains(&transaction.id) {
                oldest.push(ToReview::Uncategorised(transaction));
                if oldest.len() == most {
                    break;
                }
            }
        }
    }
    for likely in within.into_iter().take(most) {
        let suggested = find_suggested(conn, likely.pair)?;
        oldest.push(ToReview::Transfer(Box::new(suggested)));
    }
    oldest.sort_by_key(|item| {
        let dated_by = item.dated_by();
        (dated_by.transaction.posted, dated_by.id)
    });
    oldest.truncate(most);

    let whole = |count: i64| usize::try_from(count).unwrap_or(0);
    Ok(Review {
        oldest,
        count: whole(counts.within),
        earlier: whole(counts.earlier),
        later: whole(counts.later),
        last_import: last_import(conn)?,
    })
}

fn count_uncategorised(conn: &Connection, span: &Span) -> Result<Counts> {
    let sql = format!(
        "SELECT count(*) FILTER (WHERE t.posted < ?1),
                count(*) FILTER (WHERE t.posted >= ?1 AND t.posted <= ?2),
                count(*) FILTER (WHERE t.posted > ?2)
         FROM transactions AS t
         WHERE {UNCATEGORISED}"
    );
    let mut statement = conn.prepare_cached(&sql)?;
    Ok(statement.query_row(params![span.first, span.last], |row| {
        Ok(Counts {
            earlier: row.get(0)?,
            within: row.get(1)?,
            later: row.get(2)?,
        })
    })?)
}

fn last_import(conn: &Connection) -> Result<Option<Date>> {
    let day: Option<String> = conn
        .query_row(
            "SELECT date(imported_at, 'localtime') FROM imports ORDER BY id DESC LIMIT 1",
            [],
            |row| row.get(0),
        )
        .optional()?;
    Ok(day
        .map(|day| Date::from_iso(&day))
        .transpose()
        .map_err(|e| {
            rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, e.into())
        })?)
}

#[cfg(test)]
mod tests;
