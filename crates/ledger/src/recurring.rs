mod answers;
mod pattern;
mod text;

use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap};

use rusqlite::types::Type;
use rusqlite::{Connection, params};
use stacktite_core::{Currency, Date};

use crate::filter::WENT_OUT;
use crate::{AccountId, CategoryId, Change, Error, Figure, Ledger, Result, Revision};

pub use answers::RecurringPaymentId;
use answers::{Answer, StoredAnswer, all_answers, set_answer};
pub(crate) use answers::{ChangedAnswer, put_back, still_as_left};
pub use pattern::{Cadence, NextDue, PaymentState};
use pattern::{Paid, last_change};
use text::without_digits;

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PaymentPattern {
    source: Source,
    cadence: Cadence,
}

impl PaymentPattern {
    pub fn account(&self) -> AccountId {
        self.source.account
    }

    pub fn cadence(&self) -> Cadence {
        self.cadence
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SuggestedPayment {
    pub pattern: PaymentPattern,
    pub history: PaymentHistory,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecurringPayment {
    pub id: RecurringPaymentId,
    pub account: AccountId,
    pub cadence: Cadence,
    pub history: PaymentHistory,
    pub state: PaymentState,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PaymentHistory {
    pub payee: String,
    pub category: Option<CategoryId>,
    pub payments: usize,
    pub first_paid: Date,
    pub last_paid: Date,
    pub each_time: Figure,
    pub a_year: Figure,
    pub last_change: Option<PriceChange>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PriceChange {
    pub on: Date,
    pub before: Figure,
    pub by: Figure,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct Source {
    account: AccountId,
    text: String,
}

impl Ledger {
    pub fn suggested_recurring_payments(&self) -> Result<(Revision, Vec<SuggestedPayment>)> {
        self.read_with_revision(|conn| {
            let answers = all_answers(conn)?;
            let newest_days = newest_days(conn)?;
            let mut suggested: Vec<SuggestedPayment> = Series::load(conn, None)?
                .into_iter()
                .filter(|(source, _)| !answers.contains_key(source))
                .filter_map(|(source, series)| {
                    let cadence = Cadence::found_in(&series.paid)?;
                    let paid = cadence.on_schedule(&series.paid);
                    let newest_day = *newest_days.get(&source.account)?;
                    let state = cadence.state(&paid, newest_day, newest_day);
                    if matches!(state, PaymentState::LooksStopped { .. }) {
                        return None;
                    }
                    Some(SuggestedPayment {
                        history: series.history(cadence, &paid)?,
                        pattern: PaymentPattern { source, cadence },
                    })
                })
                .collect();
            suggested.sort_by(|one, other| {
                let place = |suggested: &SuggestedPayment| Reverse(suggested.history.last_paid);
                (place(one), &one.pattern).cmp(&(place(other), &other.pattern))
            });
            Ok(suggested)
        })
    }

    pub fn confirm_recurring_payment(&self, pattern: &PaymentPattern) -> Result<Change> {
        self.answer(pattern, Answer::Confirmed)
    }

    pub fn dismiss_recurring_payment(&self, pattern: &PaymentPattern) -> Result<Change> {
        self.answer(pattern, Answer::Dismissed)
    }

    pub fn remove_recurring_payment(&self, id: RecurringPaymentId) -> Result<Change> {
        self.write(|tx| {
            let (source, stored) =
                answers::find_answer(tx, id)?.ok_or(Error::UnknownRecurringPayment(id))?;
            if stored.answer != Answer::Confirmed {
                return Err(Error::UnknownRecurringPayment(id));
            }
            let changed = set_answer(tx, &source, stored.cadence, Answer::Dismissed)?;
            Ok(Change::of_recurring_payment(changed))
        })
    }

    pub fn recurring_payments(&self, today: Date) -> Result<(Revision, Vec<RecurringPayment>)> {
        self.read_with_revision(|conn| {
            let mut answers = all_answers(conn)?;
            answers.retain(|_, stored| stored.answer == Answer::Confirmed);
            if answers.is_empty() {
                return Ok(Vec::new());
            }
            let newest_days = newest_days(conn)?;
            let mut series = Series::load(conn, None)?;
            let mut payments: Vec<RecurringPayment> = answers
                .into_iter()
                .filter_map(|(source, StoredAnswer { id, cadence, .. })| {
                    let series = series.remove(&source)?;
                    let paid = cadence.on_schedule(&series.paid);
                    let newest_day = *newest_days.get(&source.account)?;
                    Some(RecurringPayment {
                        id,
                        account: source.account,
                        cadence,
                        history: series.history(cadence, &paid)?,
                        state: cadence.state(&paid, newest_day, today),
                    })
                })
                .collect();
            payments.sort_by_key(|payment| {
                let a_year = match payment.history.a_year {
                    Figure::Exact(money) => money.minor(),
                    Figure::TooLarge(_) => i64::MIN,
                };
                (
                    matches!(payment.state, PaymentState::LooksStopped { .. }),
                    payment.history.a_year.currency(),
                    a_year,
                    payment.id,
                )
            });
            Ok(payments)
        })
    }

    fn answer(&self, pattern: &PaymentPattern, answer: Answer) -> Result<Change> {
        let PaymentPattern { source, cadence } = pattern;
        let found = self.read(|conn| {
            let series = Series::load(conn, Some(source.account))?;
            Ok(series
                .get(source)
                .and_then(|series| Cadence::found_in(&series.paid)))
        })?;
        if found != Some(*cadence) {
            return Err(Error::PaymentPatternChanged);
        }
        self.write(|tx| {
            crate::accounts::find_account(tx, source.account)?;
            let changed = set_answer(tx, source, *cadence, answer)?;
            Ok(Change::of_recurring_payment(changed))
        })
    }
}

struct Series {
    currency: Currency,
    payee: String,
    category: Option<CategoryId>,
    paid: Vec<Paid>,
}

impl Series {
    fn load(conn: &Connection, only: Option<AccountId>) -> Result<BTreeMap<Source, Series>> {
        let mut statement = conn.prepare_cached(&format!(
            "SELECT t.account_id, a.currency, t.payee, t.posted, t.amount_minor, t.category_id
             FROM accounts AS a
             CROSS JOIN transactions AS t ON t.account_id = a.id
             WHERE (?1 IS NULL OR a.id = ?1) AND t.amount_minor < 0 AND {WENT_OUT}
             ORDER BY t.account_id, t.posted, t.id"
        ))?;
        let mut rows = statement.query(params![only.map(|account| account.0)])?;
        let mut texts: HashMap<String, Option<String>> = HashMap::new();
        let mut found: BTreeMap<Source, Series> = BTreeMap::new();
        while let Some(row) = rows.next()? {
            let payee: String = row.get(2)?;
            let text = texts
                .entry(payee)
                .or_insert_with_key(|payee| without_digits(payee));
            let Some(text) = text.clone() else {
                continue;
            };
            let source = Source {
                account: AccountId(row.get(0)?),
                text,
            };
            let code: String = row.get(1)?;
            let currency = Currency::new(&code)
                .map_err(|e| rusqlite::Error::FromSqlConversionFailure(1, Type::Text, e.into()))?;
            let on = date(row, 3)?;
            let minor = i128::from(row.get::<_, i64>(4)?);
            let series = found.entry(source).or_insert_with(|| Series {
                currency,
                payee: String::new(),
                category: None,
                paid: Vec::new(),
            });
            series.payee = row.get(2)?;
            series.category = row.get::<_, Option<i64>>(5)?.map(CategoryId);
            match series.paid.last_mut() {
                Some(last) if last.on == on => last.minor += minor,
                _ => series.paid.push(Paid { on, minor }),
            }
        }
        Ok(found)
    }

    fn history(self, cadence: Cadence, paid: &[Paid]) -> Option<PaymentHistory> {
        let (first, last) = (paid.first()?, paid.last()?);
        let figure = |minor| Figure::from_sum(minor, self.currency);
        Some(PaymentHistory {
            payments: paid.len(),
            first_paid: first.on,
            last_paid: last.on,
            each_time: figure(last.minor),
            a_year: figure(last.minor * i128::from(cadence.times_a_year())),
            last_change: last_change(paid).map(|changed| PriceChange {
                on: changed.on,
                before: figure(changed.before),
                by: figure(last.minor - changed.before),
            }),
            payee: self.payee,
            category: self.category,
        })
    }
}

fn newest_days(conn: &Connection) -> Result<HashMap<AccountId, Date>> {
    let mut statement = conn.prepare_cached(
        "SELECT a.id, max(t.posted)
         FROM accounts AS a CROSS JOIN transactions AS t ON t.account_id = a.id
         GROUP BY a.id",
    )?;
    let rows = statement.query_map([], |row| Ok((AccountId(row.get(0)?), date(row, 1)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn date(row: &rusqlite::Row<'_>, column: usize) -> rusqlite::Result<Date> {
    let text = row
        .get_ref(column)?
        .as_str()
        .map_err(|e| rusqlite::Error::FromSqlConversionFailure(column, Type::Text, e.into()))?;
    Date::from_iso(text)
        .map_err(|e| rusqlite::Error::FromSqlConversionFailure(column, Type::Text, e.into()))
}

#[cfg(test)]
mod tests;
