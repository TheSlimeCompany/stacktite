use std::cmp::Ordering;
use std::collections::BTreeMap;

use rusqlite::types::Type;
use rusqlite::{Connection, Row};
use stacktite_core::{CategoryKind, Currency, Date, Month, MonthRange};

use crate::accounts::{exact_sum, read_sum};
use crate::categories::all_categories;
use crate::filter::{CAME_IN, WENT_OUT};
use crate::review::Span;
use crate::transfers::suggestions::chosen_pairs;
use crate::{
    CategoryFilter, CategoryId, Figure, Flow, Ledger, Period, Result, Revision, StoredCategory,
    TransactionFilter,
};

const MOST_USUAL_MONTHS: i32 = 6;

const FEWEST_USUAL_MONTHS: usize = 3;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpendingReport {
    pub period: Period,
    pub currencies: Vec<CurrencySpending>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CurrencySpending {
    pub currency: Currency,
    pub cash_flow: CashFlow,
    pub categories: Vec<CategorySpending>,
    pub uncategorised: UncategorisedSpending,
    pub likely_pairs: LikelyPairs,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CashFlow {
    pub came_in: Figure,
    pub went_out: Figure,
    pub left_over: Figure,
    pub usual_went_out: Option<Figure>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CategorySpending {
    pub stored: StoredCategory,
    pub spent: Spent,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Spent {
    pub transactions: usize,
    pub total: Figure,
    pub usual: Option<Figure>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UncategorisedSpending {
    pub transactions: usize,
    pub total: Figure,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LikelyPairs {
    pub pairs: usize,
    pub total: Figure,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MonthlySpending {
    pub months: MonthRange,
    pub currencies: Vec<CurrencyMonths>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CurrencyMonths {
    pub currency: Currency,
    pub cash_flow: Vec<CashFlow>,
    pub categories: Vec<CategoryMonths>,
    pub uncategorised: Vec<UncategorisedSpending>,
    pub likely_pairs: LikelyPairs,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CategoryMonths {
    pub stored: StoredCategory,
    pub months: Vec<Spent>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpendingFigure {
    CameIn,
    WentOut,
    LeftOver,
    Category(CategoryId),
    Uncategorised,
}

impl SpendingFigure {
    pub fn filter(self, currency: Currency, period: Period) -> TransactionFilter {
        let (flow, category) = match self {
            SpendingFigure::CameIn => (Some(Flow::CameIn), None),
            SpendingFigure::WentOut => (Some(Flow::WentOut), None),
            SpendingFigure::LeftOver => (Some(Flow::Both), None),
            SpendingFigure::Category(category) => (None, Some(CategoryFilter::In(category))),
            SpendingFigure::Uncategorised => {
                (Some(Flow::WentOut), Some(CategoryFilter::Uncategorised))
            }
        };
        TransactionFilter {
            period: Some(period),
            category,
            currency: Some(currency),
            flow,
            ..TransactionFilter::everything()
        }
    }
}

impl Ledger {
    pub fn spending(&self, period: Period) -> Result<(Revision, SpendingReport)> {
        self.read_with_revision(|conn| spending(conn, period))
    }

    pub fn spending_by_month(&self, months: MonthRange) -> Result<(Revision, MonthlySpending)> {
        self.read_with_revision(|conn| spending_by_month(conn, months))
    }
}

fn spending(conn: &Connection, period: Period) -> Result<SpendingReport> {
    let covered = Covered::read(conn)?;
    let spending = spending_categories(conn)?;
    let likely = LikelyTotals::read(conn, period)?;
    let within = MonthSums::read(conn, period)?;
    let usual = covered.months_before(Month::from(period.first()));
    let before = match usual {
        Some(months) => MonthSums::read(conn, Period::from(months))?,
        None => MonthSums::default(),
    };
    let currencies = covered
        .currencies
        .iter()
        .map(|held| {
            let currency = held.currency;
            let sums = within.all(currency);
            let usual = Usual::new(&before, held, usual);
            let mut categories: Vec<(i128, CategorySpending)> = spending
                .iter()
                .map(|stored| {
                    let spent = CategorySpending {
                        stored: stored.clone(),
                        spent: sums.spent(currency, &usual, stored.id),
                    };
                    (sums.in_category(Some(stored.id)).minor, spent)
                })
                .collect();
            categories.sort_by_key(|(minor, _)| *minor);
            CurrencySpending {
                currency,
                cash_flow: sums.cash_flow(currency, &usual),
                categories: categories.into_iter().map(|(_, spent)| spent).collect(),
                uncategorised: sums.uncategorised(currency),
                likely_pairs: likely.of(currency),
            }
        })
        .collect();
    Ok(SpendingReport { period, currencies })
}

fn spending_by_month(conn: &Connection, months: MonthRange) -> Result<MonthlySpending> {
    let covered = Covered::read(conn)?;
    let spending = spending_categories(conn)?;
    let likely = LikelyTotals::read(conn, Period::from(months))?;
    let first = covered
        .months_before(months.first())
        .map_or(months.first(), |usual| usual.first());
    let sums = MonthSums::read(conn, MonthRange::between(first, months.last()).into())?;
    let currencies = covered
        .currencies
        .iter()
        .map(|held| {
            let currency = held.currency;
            let each: Vec<(Sums, Usual<'_>)> = months
                .iter()
                .map(|month| {
                    (
                        sums.of(currency, month).cloned().unwrap_or_default(),
                        Usual::new(&sums, held, covered.months_before(month)),
                    )
                })
                .collect();
            CurrencyMonths {
                currency,
                cash_flow: each
                    .iter()
                    .map(|(sums, usual)| sums.cash_flow(currency, usual))
                    .collect(),
                categories: spending
                    .iter()
                    .map(|stored| CategoryMonths {
                        stored: stored.clone(),
                        months: each
                            .iter()
                            .map(|(sums, usual)| sums.spent(currency, usual, stored.id))
                            .collect(),
                    })
                    .collect(),
                uncategorised: each
                    .iter()
                    .map(|(sums, _)| sums.uncategorised(currency))
                    .collect(),
                likely_pairs: likely.of(currency),
            }
        })
        .collect();
    Ok(MonthlySpending { months, currencies })
}

fn spending_categories(conn: &Connection) -> Result<Vec<StoredCategory>> {
    let mut categories = all_categories(conn)?;
    categories.retain(|stored| stored.kind == CategoryKind::Spending);
    Ok(categories)
}

#[derive(Clone, Copy, Default)]
struct Tally {
    transactions: usize,
    minor: i128,
}

impl Tally {
    fn add(&mut self, other: Tally) {
        self.transactions += other.transactions;
        self.minor += other.minor;
    }
}

#[derive(Clone, Default)]
struct Sums {
    came_in: i128,
    went_out: BTreeMap<Option<CategoryId>, Tally>,
}

impl Sums {
    fn add(&mut self, other: &Sums) {
        self.came_in += other.came_in;
        for (&category, &tally) in &other.went_out {
            self.went_out.entry(category).or_default().add(tally);
        }
    }

    fn total_out(&self) -> i128 {
        self.went_out.values().map(|tally| tally.minor).sum()
    }

    fn in_category(&self, category: Option<CategoryId>) -> Tally {
        self.went_out.get(&category).copied().unwrap_or_default()
    }

    fn cash_flow(&self, currency: Currency, usual: &Usual<'_>) -> CashFlow {
        let went_out = self.total_out();
        CashFlow {
            came_in: Figure::from_sum(self.came_in, currency),
            went_out: Figure::from_sum(went_out, currency),
            left_over: Figure::from_sum(self.came_in + went_out, currency),
            usual_went_out: usual.of(currency, Sums::total_out),
        }
    }

    fn spent(&self, currency: Currency, usual: &Usual<'_>, category: CategoryId) -> Spent {
        let tally = self.in_category(Some(category));
        Spent {
            transactions: tally.transactions,
            total: Figure::from_sum(tally.minor, currency),
            usual: usual.of(currency, |sums| sums.in_category(Some(category)).minor),
        }
    }

    fn uncategorised(&self, currency: Currency) -> UncategorisedSpending {
        let tally = self.in_category(None);
        UncategorisedSpending {
            transactions: tally.transactions,
            total: Figure::from_sum(tally.minor, currency),
        }
    }
}

#[derive(Default)]
struct MonthSums(BTreeMap<Currency, BTreeMap<Month, Sums>>);

impl MonthSums {
    fn read(conn: &Connection, period: Period) -> Result<Self> {
        let mut statement = conn.prepare_cached(&format!(
            "SELECT a.currency, substr(t.posted, 1, 7), t.category_id, {CAME_IN}, count(*), {}
             FROM accounts AS a
             CROSS JOIN transactions AS t ON t.account_id = a.id
             WHERE t.posted >= ?1 AND t.posted <= ?2 AND ({CAME_IN} OR {WENT_OUT})
             GROUP BY 1, 2, 3, 4",
            exact_sum("t.amount_minor")
        ))?;
        let mut rows = statement.query([
            period.first().to_iso_string(),
            period.last().to_iso_string(),
        ])?;
        let mut sums = MonthSums::default();
        while let Some(row) = rows.next()? {
            let month: String = row.get(1)?;
            let month = Month::from_iso(&month).map_err(|e| unreadable(1, e))?;
            let category = row.get::<_, Option<i64>>(2)?.map(CategoryId);
            let transactions: i64 = row.get(4)?;
            let tally = Tally {
                transactions: usize::try_from(transactions).unwrap_or(usize::MAX),
                minor: read_sum(row, 5)?,
            };
            let months = sums.0.entry(currency(row, 0)?).or_default();
            let sums = months.entry(month).or_default();
            if row.get(3)? {
                sums.came_in += tally.minor;
            } else {
                sums.went_out.entry(category).or_default().add(tally);
            }
        }
        Ok(sums)
    }

    fn of(&self, currency: Currency, month: Month) -> Option<&Sums> {
        self.0.get(&currency)?.get(&month)
    }

    fn all(&self, currency: Currency) -> Sums {
        let mut all = Sums::default();
        for sums in self.0.get(&currency).into_iter().flat_map(BTreeMap::values) {
            all.add(sums);
        }
        all
    }
}

struct HeldCurrency {
    currency: Currency,
    first_full: Option<Month>,
}

struct Covered {
    currencies: Vec<HeldCurrency>,
    last_full: Option<Month>,
}

impl Covered {
    fn read(conn: &Connection) -> Result<Self> {
        let mut statement = conn.prepare_cached(
            "SELECT a.currency,
                    min((SELECT min(posted) FROM transactions WHERE account_id = a.id)),
                    max((SELECT max(posted) FROM transactions WHERE account_id = a.id))
             FROM accounts AS a
             GROUP BY a.currency
             ORDER BY a.currency",
        )?;
        let mut rows = statement.query([])?;
        let mut currencies = Vec::new();
        let mut newest = None;
        while let Some(row) = rows.next()? {
            newest = newest.max(date(row, 2)?);
            currencies.push(HeldCurrency {
                currency: currency(row, 0)?,
                first_full: date(row, 1)?.and_then(first_full_month),
            });
        }
        Ok(Covered {
            currencies,
            last_full: newest.and_then(last_full_month),
        })
    }

    fn months_before(&self, month: Month) -> Option<MonthRange> {
        let last = month.plus(-1)?.min(self.last_full?);
        let first = last.plus(1 - MOST_USUAL_MONTHS).unwrap_or(Month::MIN);
        Some(MonthRange::between(first, last))
    }
}

fn first_full_month(oldest: Date) -> Option<Month> {
    let month = Month::from(oldest);
    if oldest == month.first_day() {
        Some(month)
    } else {
        month.plus(1)
    }
}

fn last_full_month(newest: Date) -> Option<Month> {
    let month = Month::from(newest);
    if newest == month.last_day() {
        Some(month)
    } else {
        month.plus(-1)
    }
}

struct Usual<'a> {
    months: Vec<Option<&'a Sums>>,
}

impl<'a> Usual<'a> {
    fn new(sums: &'a MonthSums, held: &HeldCurrency, months: Option<MonthRange>) -> Self {
        let first_full = held.first_full;
        Usual {
            months: months
                .into_iter()
                .flat_map(MonthRange::iter)
                .filter(|&month| first_full.is_some_and(|first| first <= month))
                .map(|month| sums.of(held.currency, month))
                .collect(),
        }
    }

    fn of(&self, currency: Currency, minor: impl Fn(&Sums) -> i128) -> Option<Figure> {
        if self.months.len() < FEWEST_USUAL_MONTHS {
            return None;
        }
        let totals = self
            .months
            .iter()
            .map(|sums| sums.map_or(0, &minor))
            .collect();
        Some(Figure::from_sum(median(totals), currency))
    }
}

fn median(mut values: Vec<i128>) -> i128 {
    values.sort_unstable();
    let middle = values.len() / 2;
    if values.len() % 2 == 1 {
        return values[middle];
    }
    let twice = values[middle - 1] + values[middle];
    twice / 2 + twice % 2
}

struct LikelyTotals(BTreeMap<String, Tally>);

impl LikelyTotals {
    fn read(conn: &Connection, period: Period) -> Result<Self> {
        let span = Span::new(conn, Some(period))?;
        let mut totals: BTreeMap<String, Tally> = BTreeMap::new();
        for likely in chosen_pairs(conn)? {
            let counted = [
                (likely.out_day, likely.out_in_transfer),
                (likely.in_day, likely.in_in_transfer),
            ]
            .into_iter()
            .any(|(day, in_transfer)| !in_transfer && span.place(day) == Ordering::Equal);
            if counted {
                totals.entry(likely.currency).or_default().add(Tally {
                    transactions: 1,
                    minor: likely.minor.into(),
                });
            }
        }
        Ok(LikelyTotals(totals))
    }

    fn of(&self, currency: Currency) -> LikelyPairs {
        let tally = self.0.get(currency.code()).copied().unwrap_or_default();
        LikelyPairs {
            pairs: tally.transactions,
            total: Figure::from_sum(tally.minor, currency),
        }
    }
}

fn currency(row: &Row<'_>, column: usize) -> rusqlite::Result<Currency> {
    let code: String = row.get(column)?;
    Currency::new(&code).map_err(|e| unreadable(column, e))
}

fn date(row: &Row<'_>, column: usize) -> rusqlite::Result<Option<Date>> {
    row.get::<_, Option<String>>(column)?
        .map(|day| Date::from_iso(&day))
        .transpose()
        .map_err(|e| unreadable(column, e))
}

fn unreadable(
    column: usize,
    error: impl std::error::Error + Send + Sync + 'static,
) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(column, Type::Text, Box::new(error))
}

#[cfg(test)]
mod tests;
