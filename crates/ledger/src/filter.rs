mod search;

pub use search::{MAX_SEARCH_LENGTH, Search, SearchTooLong};
pub(crate) use search::{fold, register as register_search};

use std::collections::BTreeMap;

use rusqlite::Connection;
use rusqlite::types::{Type, Value};
use stacktite_core::{Currency, Date, MonthRange};

use crate::accounts::{exact_sum, read_sum};
use crate::{AccountId, CategoryId, Figure, Ledger, Result, Revision, TransactionCursor};

pub(crate) const UNCATEGORISED: &str = "t.category_id IS NULL AND t.transfer_id IS NULL";

pub(crate) const CAME_IN: &str = "CASE
    WHEN t.transfer_id IS NOT NULL THEN 0
    WHEN t.category_id IS NULL THEN t.amount_minor > 0
    ELSE t.category_id IN (SELECT id FROM categories WHERE is_income)
END";

pub(crate) const WENT_OUT: &str = "CASE
    WHEN t.transfer_id IS NOT NULL THEN 0
    WHEN t.category_id IS NULL THEN t.amount_minor < 0
    ELSE t.category_id IN (SELECT id FROM categories WHERE NOT is_income)
END";

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct TransactionFilter {
    pub account: Option<AccountId>,
    pub period: Option<Period>,
    pub category: Option<CategoryFilter>,
    pub currency: Option<Currency>,
    pub flow: Option<Flow>,
    pub search: Search,
}

impl TransactionFilter {
    pub fn everything() -> Self {
        TransactionFilter::default()
    }

    pub fn account(account: AccountId) -> Self {
        TransactionFilter {
            account: Some(account),
            ..TransactionFilter::default()
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CategoryFilter {
    Uncategorised,
    In(CategoryId),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Flow {
    CameIn,
    WentOut,
    Both,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Period {
    first: Date,
    last: Date,
}

#[derive(Clone, Copy, Debug, thiserror::Error, PartialEq, Eq)]
#[error("a period can't end on {last}, before it starts on {first}")]
pub struct PeriodEndsBeforeItStarts {
    pub first: Date,
    pub last: Date,
}

impl Period {
    pub fn new(first: Date, last: Date) -> std::result::Result<Self, PeriodEndsBeforeItStarts> {
        if last < first {
            return Err(PeriodEndsBeforeItStarts { first, last });
        }
        Ok(Period { first, last })
    }

    pub fn first(&self) -> Date {
        self.first
    }

    pub fn last(&self) -> Date {
        self.last
    }
}

impl From<MonthRange> for Period {
    fn from(months: MonthRange) -> Self {
        Period {
            first: months.first().first_day(),
            last: months.last().last_day(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TransactionTotal {
    pub transactions: usize,
    pub total: Figure,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TransactionTotals {
    pub transactions: usize,
    pub totals: Vec<TransactionTotal>,
}

impl Ledger {
    pub fn transaction_totals(
        &self,
        filter: &TransactionFilter,
    ) -> Result<(Revision, TransactionTotals)> {
        self.read_with_revision(|conn| totals(conn, filter))
    }
}

fn totals(conn: &Connection, filter: &TransactionFilter) -> Result<TransactionTotals> {
    let (sql, values) = totals_query(filter);
    let mut statement = conn.prepare_cached(&sql)?;
    let rows = statement.query_map(rusqlite::params_from_iter(values), |row| {
        let code: String = row.get(0)?;
        let count: i64 = row.get(1)?;
        Ok((code, count, read_sum(row, 2)?))
    })?;
    let mut by_currency: BTreeMap<String, (i64, i128)> = BTreeMap::new();
    for row in rows {
        let (code, count, sum) = row?;
        let total = by_currency.entry(code).or_default();
        total.0 += count;
        total.1 += sum;
    }
    let totals = by_currency
        .into_iter()
        .map(|(code, (count, sum))| {
            let currency = Currency::new(&code)
                .map_err(|e| rusqlite::Error::FromSqlConversionFailure(0, Type::Text, e.into()))?;
            Ok(TransactionTotal {
                transactions: usize::try_from(count).unwrap_or(usize::MAX),
                total: Figure::from_sum(sum, currency),
            })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(TransactionTotals {
        transactions: totals.iter().map(|total| total.transactions).sum(),
        totals,
    })
}

fn totals_query(filter: &TransactionFilter) -> (String, Vec<Value>) {
    let rows = MatchingRows::new(filter, None);
    let sql = format!(
        "SELECT a.currency, count(*), {}
         {}
         GROUP BY t.account_id",
        exact_sum("t.amount_minor"),
        rows.source()
    );
    (sql, rows.values)
}

pub(crate) struct MatchingRows {
    conditions: Vec<String>,
    pub(crate) values: Vec<Value>,
}

impl MatchingRows {
    pub(crate) fn new(filter: &TransactionFilter, after: Option<TransactionCursor>) -> Self {
        let mut rows = MatchingRows {
            conditions: Vec::new(),
            values: Vec::new(),
        };
        if let Some(account) = filter.account {
            let account = rows.bind(account.0);
            rows.require(format!("t.account_id = {account}"));
        }
        if let Some(period) = filter.period {
            let first = rows.bind(period.first.to_iso_string());
            rows.require(format!("t.posted >= {first}"));
        }
        let last = filter.period.map(|period| period.last);
        match (after, last) {
            (Some(after), last) if last.is_none_or(|last| after.posted <= last) => {
                let posted = rows.bind(after.posted.to_iso_string());
                let id = rows.bind(after.id);
                rows.require(format!("(t.posted, t.id) < ({posted}, {id})"));
            }
            (_, Some(last)) => {
                let last = rows.bind(last.to_iso_string());
                rows.require(format!("t.posted <= {last}"));
            }
            (_, None) => {}
        }
        match filter.category {
            Some(CategoryFilter::Uncategorised) => {
                rows.require(UNCATEGORISED.to_owned());
            }
            Some(CategoryFilter::In(category)) => {
                let category = rows.bind(category.0);
                rows.require(format!("t.category_id = {category}"));
            }
            None => {}
        }
        if let Some(currency) = filter.currency {
            let currency = rows.bind(currency.code().to_owned());
            rows.require(format!("a.currency = {currency}"));
        }
        if let Some(flow) = filter.flow {
            rows.require(
                match flow {
                    Flow::CameIn => CAME_IN,
                    Flow::WentOut => WENT_OUT,
                    Flow::Both => "t.transfer_id IS NULL",
                }
                .to_owned(),
            );
        }
        if !filter.search.is_empty() {
            let search = rows.bind(filter.search.as_str().to_owned());
            rows.require(search::condition(&search));
        }
        rows
    }

    pub(crate) fn bind(&mut self, value: impl Into<Value>) -> String {
        self.values.push(value.into());
        format!("?{}", self.values.len())
    }

    fn require(&mut self, condition: String) {
        self.conditions.push(condition);
    }

    fn source(&self) -> String {
        self.source_with("")
    }

    pub(crate) fn source_with(&self, joins: &str) -> String {
        let mut clause = format!(
            "FROM transactions AS t
         CROSS JOIN accounts AS a ON a.id = t.account_id
         {joins}"
        );
        if !self.conditions.is_empty() {
            clause.push_str("\n         WHERE ");
            clause.push_str(&self.conditions.join(" AND "));
        }
        clause
    }
}

#[cfg(test)]
mod tests {
    use stacktite_core::{
        Account, AccountKind, CategoryKind, CategoryName, Fingerprint, Money, Transaction,
    };

    use super::*;
    use crate::transactions::{insert_transactions, page_query};
    use crate::{StoredTransaction, TempLedger, TransactionId};

    fn currency(code: &str) -> Currency {
        Currency::new(code).unwrap()
    }

    fn date(iso: &str) -> Date {
        Date::from_iso(iso).unwrap()
    }

    fn period(first: &str, last: &str) -> Period {
        Period::new(date(first), date(last)).unwrap()
    }

    fn search(text: &str) -> TransactionFilter {
        TransactionFilter {
            search: Search::new(text).unwrap(),
            ..TransactionFilter::everything()
        }
    }

    fn create_account(ledger: &Ledger, name: &str, code: &str) -> AccountId {
        let account = Account::new(name, AccountKind::Current, currency(code), None).unwrap();
        ledger.create_account(&account).unwrap()
    }

    struct Entry {
        posted: Date,
        minor: i64,
        payee: &'static str,
        memo: Option<&'static str>,
    }

    impl Entry {
        fn new(posted: &str, minor: i64, payee: &'static str) -> Self {
            Entry {
                posted: date(posted),
                minor,
                payee,
                memo: None,
            }
        }
    }

    fn insert(ledger: &Ledger, account: AccountId, code: &str, entry: &Entry) -> TransactionId {
        let taken: i64 = ledger
            .read(|conn| {
                Ok(conn.query_row("SELECT count(*) FROM transactions", [], |row| row.get(0))?)
            })
            .unwrap();
        let transaction = Transaction {
            posted: entry.posted,
            amount: Money::from_minor(entry.minor, currency(code)),
            payee: entry.payee.to_owned(),
            memo: entry.memo.map(str::to_owned),
            fingerprint: Fingerprint::from_text(format!("print {taken}")),
            bank_transaction_id: None,
        };
        ledger
            .write(|tx| insert_transactions(tx, account, None, &[transaction]))
            .unwrap()[0]
    }

    const MOST_PAGES: usize = 100;

    fn every_page(
        ledger: &Ledger,
        filter: &TransactionFilter,
        page_size: usize,
    ) -> Vec<StoredTransaction> {
        let mut all = Vec::new();
        let mut after = None;
        for _ in 0..MOST_PAGES {
            let (_, page) = ledger.list_transactions(filter, after, page_size).unwrap();
            all.extend(page.transactions);
            match page.next {
                Some(next) => after = Some(next.to_string().parse().unwrap()),
                None => return all,
            }
        }
        panic!("{filter} still had pages after {MOST_PAGES}");
    }

    fn payees(ledger: &Ledger, filter: &TransactionFilter) -> Vec<String> {
        every_page(ledger, filter, 10)
            .into_iter()
            .map(|stored| stored.transaction.payee)
            .collect()
    }

    struct Random(u64);

    impl Random {
        fn below(&mut self, bound: usize) -> usize {
            self.0 = self
                .0
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            usize::try_from(self.0 >> 33).unwrap() % bound
        }

        fn pick<T: Copy>(&mut self, from: &[T]) -> T {
            from[self.below(from.len())]
        }
    }

    type Matches = fn(&StoredTransaction) -> bool;

    const SEARCHES: [(&str, Matches); 8] = [
        ("", |_| true),
        ("lantern", |t| t.transaction.payee == "LANTERN COFFEE"),
        ("card lantern", |t| {
            t.transaction.payee == "LANTERN COFFEE"
                && t.transaction.memo.as_deref() == Some("Card 1234")
        }),
        ("CAFÉ", |t| t.transaction.payee == "Cafe\u{301} Lumière"),
        ("7", |t| {
            t.transaction.payee == "7 ELEVEN"
                || match t.transaction.amount.currency().minor_exponent() {
                    0 => (6..=8).contains(&t.transaction.amount.minor().abs()),
                    2 => (699..=701).contains(&t.transaction.amount.minor().abs()),
                    _ => (6_999..=7_001).contains(&t.transaction.amount.minor().abs()),
                }
        }),
        ("£7", |t| {
            t.transaction.amount.currency().code() == "GBP"
                && (699..=701).contains(&t.transaction.amount.minor().abs())
        }),
        ("%", |t| t.transaction.payee == "100% WOOL"),
        ("no such payee", |_| false),
    ];

    #[test]
    fn every_combination_of_filters_lists_counts_and_totals_what_a_plain_model_does() {
        let ledger = &Ledger::open_in_memory().unwrap();
        let accounts = [
            ("Everyday", "GBP"),
            ("Savings", "GBP"),
            ("Tokyo", "JPY"),
            ("Kuwait", "KWD"),
        ]
        .map(|(name, code)| (create_account(ledger, name, code), code));
        let (_, categories) = ledger.list_categories().unwrap();
        let income = categories[2].id;
        ledger
            .set_category_kind(income, CategoryKind::Income)
            .unwrap();
        let came_in = |t: &StoredTransaction| match t.category {
            Some(category) => category == income,
            None => t.transaction.amount.minor() > 0,
        };
        let went_out = |t: &StoredTransaction| match t.category {
            Some(category) => category != income,
            None => t.transaction.amount.minor() < 0,
        };
        let money = [
            (None, None),
            (Some(currency("GBP")), Some(Flow::WentOut)),
            (None, Some(Flow::CameIn)),
            (Some(currency("JPY")), Some(Flow::Both)),
        ];
        let days = [
            "2026-10-31",
            "2026-11-01",
            "2026-11-15",
            "2026-11-30",
            "2026-12-01",
        ];
        let minors = [700, -700, 699, -701, 702, 7, -7_000, 7_001, 0, -45_000];
        let names = [
            "LANTERN COFFEE",
            "Cafe\u{301} Lumière",
            "7 ELEVEN",
            "100% WOOL",
            "RIVERSIDE",
        ];
        let mut random = Random(0x5EED);
        for _ in 0..600 {
            let (account, code) = random.pick(&accounts);
            let entry = Entry {
                posted: date(random.pick(&days)),
                minor: random.pick(&minors),
                payee: random.pick(&names),
                memo: random.pick(&[None, Some("Card 1234"), Some("Weekly")]),
            };
            let id = insert(ledger, account, code, &entry);
            if random.below(3) > 0 {
                let category = categories[random.below(3)].id;
                ledger.set_category(&[id], Some(category)).unwrap();
            } else if random.below(3) == 0 {
                ledger.mark_transfers(&[id], None).unwrap();
            }
        }
        let everything = every_page(ledger, &TransactionFilter::everything(), 500);
        assert_eq!(everything.len(), 600);

        let mut listed = 0;
        for account in [None, Some(accounts[0].0), Some(accounts[2].0)] {
            for period in [
                None,
                Some(period("2026-11-01", "2026-11-30")),
                Some(period("2026-12-01", "2026-12-01")),
                Some(period("2027-01-01", "2027-01-31")),
            ] {
                for category in [
                    None,
                    Some(CategoryFilter::Uncategorised),
                    Some(CategoryFilter::In(categories[0].id)),
                    Some(CategoryFilter::In(categories[8].id)),
                ] {
                    for ((text, matches), (currency, flow)) in SEARCHES
                        .into_iter()
                        .flat_map(|search| money.map(|money| (search, money)))
                    {
                        let filter = TransactionFilter {
                            account,
                            period,
                            category,
                            currency,
                            flow,
                            search: Search::new(text).unwrap(),
                        };
                        let expected: Vec<_> = everything
                            .iter()
                            .filter(|t| account.is_none_or(|account| t.account == account))
                            .filter(|t| {
                                period.is_none_or(|p| {
                                    (p.first()..=p.last()).contains(&t.transaction.posted)
                                })
                            })
                            .filter(|t| match category {
                                None => true,
                                Some(CategoryFilter::Uncategorised) => {
                                    t.category.is_none() && t.transfer.is_none()
                                }
                                Some(CategoryFilter::In(category)) => t.category == Some(category),
                            })
                            .filter(|t| {
                                currency.is_none_or(|c| t.transaction.amount.currency() == c)
                            })
                            .filter(|t| match flow {
                                None => true,
                                Some(_) if t.transfer.is_some() => false,
                                Some(Flow::CameIn) => came_in(t),
                                Some(Flow::WentOut) => went_out(t),
                                Some(Flow::Both) => true,
                            })
                            .filter(|t| matches(t))
                            .cloned()
                            .collect();
                        for page_size in [9, 500] {
                            assert_eq!(
                                every_page(ledger, &filter, page_size),
                                expected,
                                "{filter} {page_size}"
                            );
                        }
                        let (_, totals) = ledger.transaction_totals(&filter).unwrap();
                        assert_eq!(totals, plain_totals(&expected), "{filter}");
                        listed += expected.len();
                    }
                }
            }
        }
        assert!(listed > 5_000, "only {listed} rows were compared");
    }

    fn plain_totals(rows: &[StoredTransaction]) -> TransactionTotals {
        let totals = ["GBP", "JPY", "KWD"]
            .into_iter()
            .filter_map(|code| {
                let amounts: Vec<i64> = rows
                    .iter()
                    .map(|t| t.transaction.amount)
                    .filter(|amount| amount.currency().code() == code)
                    .map(|amount| amount.minor())
                    .collect();
                (!amounts.is_empty()).then(|| TransactionTotal {
                    transactions: amounts.len(),
                    total: Figure::Exact(Money::from_minor(amounts.iter().sum(), currency(code))),
                })
            })
            .collect();
        TransactionTotals {
            transactions: rows.len(),
            totals,
        }
    }

    #[test]
    fn a_period_holds_its_first_and_last_day_and_can_be_one_day() {
        let day = date("2026-11-01");
        let one = Period::new(day, day).unwrap();
        assert_eq!((one.first(), one.last()), (day, day));
        let before = date("2026-10-31");
        assert_eq!(
            Period::new(day, before),
            Err(PeriodEndsBeforeItStarts {
                first: day,
                last: before
            })
        );
    }

    #[test]
    fn rows_added_while_paging_never_repeat_or_hide_a_row_that_was_there() {
        let ledger = &Ledger::open_in_memory().unwrap();
        let account = create_account(ledger, "Everyday", "GBP");
        let days = ["2026-11-01", "2026-11-02", "2026-11-03"];
        let mut before = Vec::new();
        for n in 0..30 {
            before.push(insert(
                ledger,
                account,
                "GBP",
                &Entry::new(days[n % 3], -100, "LANTERN COFFEE"),
            ));
        }
        for filter in [
            TransactionFilter::everything(),
            TransactionFilter::account(account),
            TransactionFilter {
                period: Some(period("2026-11-01", "2026-11-03")),
                category: Some(CategoryFilter::Uncategorised),
                ..search("lantern 1.00")
            },
        ] {
            let mut seen = Vec::new();
            let mut after = None;
            let mut pages = 0;
            loop {
                pages += 1;
                assert!(pages <= MOST_PAGES, "{filter} never ran out of pages");
                let (_, page) = ledger.list_transactions(&filter, after, 4).unwrap();
                seen.extend(page.transactions.iter().map(|t| t.id));
                for day in days {
                    insert(
                        ledger,
                        account,
                        "GBP",
                        &Entry::new(day, -100, "LANTERN COFFEE"),
                    );
                }
                match page.next {
                    Some(next) => after = Some(next),
                    None => break,
                }
            }
            for id in &before {
                let times = seen.iter().filter(|seen| *seen == id).count();
                assert_eq!(times, 1, "{filter} {id}");
            }
            let mut unique = seen.clone();
            unique.sort();
            unique.dedup();
            assert_eq!(unique.len(), seen.len(), "{filter}");
            before = every_page(ledger, &TransactionFilter::everything(), 500)
                .iter()
                .map(|t| t.id)
                .collect();
        }
    }

    #[test]
    fn a_position_marks_a_place_in_the_list_whatever_the_filter() {
        let ledger = Ledger::open_in_memory().unwrap();
        let account = create_account(&ledger, "Everyday", "GBP");
        for (day, payee) in [
            ("2026-11-01", "one"),
            ("2026-11-02", "two"),
            ("2026-11-03", "three"),
            ("2026-11-04", "four"),
        ] {
            insert(&ledger, account, "GBP", &Entry::new(day, -100, payee));
        }
        let (_, page) = ledger
            .list_transactions(&TransactionFilter::everything(), None, 2)
            .unwrap();
        let after_three = page.next.unwrap();
        let listed = |first: &str, last: &str| -> Vec<String> {
            let filter = TransactionFilter {
                period: Some(period(first, last)),
                ..TransactionFilter::everything()
            };
            let (_, page) = ledger
                .list_transactions(&filter, Some(after_three), 10)
                .unwrap();
            page.transactions
                .into_iter()
                .map(|t| t.transaction.payee)
                .collect()
        };

        assert_eq!(listed("2026-11-01", "2026-11-04"), ["two", "one"]);
        assert_eq!(listed("2026-11-01", "2026-11-01"), ["one"]);
        assert!(listed("2026-11-03", "2026-11-04").is_empty());

        ledger
            .write(|tx| Ok(tx.execute("DELETE FROM transactions WHERE payee = 'three'", [])?))
            .unwrap();
        assert_eq!(listed("2026-11-01", "2026-11-04"), ["two", "one"]);
    }

    #[test]
    fn a_deleted_account_or_category_matches_nothing() {
        let ledger = Ledger::open_in_memory().unwrap();
        let account = create_account(&ledger, "Everyday", "GBP");
        let gone = create_account(&ledger, "Gone", "GBP");
        insert(
            &ledger,
            account,
            "GBP",
            &Entry::new("2026-11-01", -100, "RENT"),
        );
        let name = CategoryName::new("Holidays").unwrap();
        let category = ledger
            .create_category(&name, CategoryKind::Spending)
            .unwrap()
            .id;
        ledger.delete_category(category).unwrap();
        let (_, details) = ledger.account_details(gone).unwrap();
        ledger.delete_account(gone, &details.contents).unwrap();

        for filter in [
            TransactionFilter::account(gone),
            TransactionFilter {
                category: Some(CategoryFilter::In(category)),
                ..TransactionFilter::everything()
            },
        ] {
            assert!(every_page(&ledger, &filter, 10).is_empty());
            let (_, totals) = ledger.transaction_totals(&filter).unwrap();
            assert_eq!(totals, TransactionTotals::default());
        }
    }

    #[test]
    fn a_total_too_large_for_an_amount_says_so_instead_of_failing() {
        let ledger = Ledger::open_in_memory().unwrap();
        let account = create_account(&ledger, "Everyday", "GBP");
        let euros = create_account(&ledger, "Euros", "EUR");
        insert(
            &ledger,
            account,
            "GBP",
            &Entry::new("2026-11-01", i64::MIN, "HUGE"),
        );
        insert(
            &ledger,
            account,
            "GBP",
            &Entry::new("2026-11-01", -1, "ONE"),
        );
        insert(&ledger, euros, "EUR", &Entry::new("2026-11-01", 5, "FIVE"));

        let (_, totals) = ledger
            .transaction_totals(&TransactionFilter::everything())
            .unwrap();
        assert_eq!(
            totals,
            TransactionTotals {
                transactions: 3,
                totals: vec![
                    TransactionTotal {
                        transactions: 1,
                        total: Figure::Exact(Money::from_minor(5, currency("EUR"))),
                    },
                    TransactionTotal {
                        transactions: 2,
                        total: Figure::TooLarge(currency("GBP")),
                    },
                ],
            }
        );
        let (_, totals) = ledger.transaction_totals(&search("huge")).unwrap();
        assert_eq!(
            totals.totals[0].total,
            Figure::Exact(Money::from_minor(i64::MIN, currency("GBP")))
        );
    }

    #[test]
    fn totals_come_with_the_revision_they_were_read_at() {
        let file = TempLedger::new();
        for ledger in [file.ledger.clone(), Ledger::open_in_memory().unwrap()] {
            let account = create_account(&ledger, "Everyday", "GBP");
            let (before, _) = ledger
                .transaction_totals(&TransactionFilter::everything())
                .unwrap();
            insert(
                &ledger,
                account,
                "GBP",
                &Entry::new("2026-11-01", -100, "RENT"),
            );
            let (after, totals) = ledger
                .transaction_totals(&TransactionFilter::everything())
                .unwrap();
            assert_ne!(before, after);
            assert_eq!(after, ledger.revision().unwrap());
            assert_eq!(totals.transactions, 1);
        }
    }

    #[test]
    fn search_works_on_every_connection_the_ledger_opens() {
        let file = TempLedger::new();
        let reopened = Ledger::open(&file.path).unwrap();
        let in_memory = Ledger::open_in_memory().unwrap();
        for ledger in [&file.ledger, &in_memory] {
            let account = create_account(ledger, "Everyday", "GBP");
            insert(
                ledger,
                account,
                "GBP",
                &Entry::new("2026-11-01", -100, "ÉCOLE"),
            );
        }
        for ledger in [&file.ledger, &reopened, &in_memory] {
            std::thread::scope(|scope| {
                for _ in 0..8 {
                    scope.spawn(|| assert_eq!(payees(ledger, &search("école")), ["ÉCOLE"]));
                }
            });
            let from_write = ledger
                .write(|tx| totals(tx, &search("école")))
                .unwrap()
                .transactions;
            assert_eq!(from_write, 1);
        }
    }

    #[test]
    fn one_search_never_answers_with_the_words_of_the_last() {
        let ledger = Ledger::open_in_memory().unwrap();
        let account = create_account(&ledger, "Everyday", "GBP");
        for payee in ["RENT", "LANTERN COFFEE"] {
            insert(
                &ledger,
                account,
                "GBP",
                &Entry::new("2026-11-01", -100, payee),
            );
        }
        for (text, payee) in [("rent", "RENT"), ("lantern", "LANTERN COFFEE")].repeat(3) {
            assert_eq!(payees(&ledger, &search(text)), [payee]);
        }
    }

    #[test]
    fn a_page_deep_in_a_period_seeks_to_its_place() {
        let file = TempLedger::new();
        let filter = TransactionFilter {
            period: Some(period("2020-01-01", "2026-12-31")),
            ..TransactionFilter::everything()
        };
        for account in [None, Some(AccountId(1))] {
            let filter = TransactionFilter {
                account,
                ..filter.clone()
            };
            let after = "p.2023-06-15.900.z".parse().unwrap();
            let (sql, values) = page_query(&filter, Some(after), 100);
            assert!(!sql.contains("t.posted <="), "{sql}");
            let plan: Vec<String> = file
                .ledger
                .read(|conn| {
                    let mut statement = conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}"))?;
                    let rows = statement
                        .query_map(rusqlite::params_from_iter(&values), |row| row.get(3))?;
                    Ok(rows.collect::<rusqlite::Result<_>>()?)
                })
                .unwrap();
            assert!(
                plan[0].starts_with("SEARCH") && plan[0].contains("posted>? AND posted<?"),
                "{plan:?}"
            );
            assert!(
                !plan.iter().any(|step| step.contains("TEMP B-TREE")),
                "{plan:?}"
            );
        }
    }
}
