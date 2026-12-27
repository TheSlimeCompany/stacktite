use stacktite_core::{CategoryName, Money};

use super::*;
use crate::transfers::tests::{add, create_account};
use crate::{AccountId, StoredTransaction, TempLedger};

fn gbp() -> Currency {
    Currency::new("GBP").unwrap()
}

fn month(iso: &str) -> Month {
    Month::from_iso(iso).unwrap()
}

fn range(first: &str, last: &str) -> MonthRange {
    MonthRange::between(month(first), month(last))
}

fn in_month(iso: &str) -> Period {
    MonthRange::one(month(iso)).into()
}

fn exact(minor: i64) -> Figure {
    Figure::Exact(Money::from_minor(minor, gbp()))
}

fn named(ledger: &Ledger, name: &str) -> CategoryId {
    let (_, categories) = ledger.list_categories().unwrap();
    categories
        .iter()
        .find(|stored| stored.category.name.as_str() == name)
        .unwrap()
        .id
}

fn spend(ledger: &Ledger, account: AccountId, category: &str, posted: &str, minor: i64) {
    let id = add(ledger, account, posted, minor);
    ledger
        .set_category(&[id], Some(named(ledger, category)))
        .unwrap();
}

fn report(ledger: &Ledger, period: Period) -> CurrencySpending {
    let (_, report) = ledger.spending(period).unwrap();
    assert_eq!(report.period, period);
    report
        .currencies
        .into_iter()
        .find(|spending| spending.currency == gbp())
        .unwrap()
}

fn spent(report: &CurrencySpending, name: &str) -> Spent {
    report
        .categories
        .iter()
        .find(|category| category.stored.category.name.as_str() == name)
        .unwrap()
        .spent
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

const MONTHS: [&str; 10] = [
    "2025-12", "2026-01", "2026-02", "2026-03", "2026-04", "2026-05", "2026-06", "2026-07",
    "2026-08", "2026-09",
];

fn random_ledger(seed: u64) -> Ledger {
    let ledger = Ledger::open_in_memory().unwrap();
    let mut random = Random(seed);
    let accounts = [
        ("Everyday", "GBP"),
        ("Savings", "GBP"),
        ("Tokyo", "JPY"),
        ("Kuwait", "KWD"),
        ("Unused", "EUR"),
    ]
    .map(|(name, code)| create_account(&ledger, name, code));
    let interest = ledger
        .create_category(&CategoryName::new("Interest").unwrap())
        .unwrap()
        .id;
    ledger
        .set_category_kind(interest, CategoryKind::Income)
        .unwrap();
    let categories = [
        named(&ledger, "Groceries"),
        named(&ledger, "Shopping"),
        named(&ledger, "Income"),
        interest,
    ];
    for n in 0..220 {
        let day = format!(
            "{}-{:02}",
            random.pick(&MONTHS),
            random.pick(&[1, 2, 15, 28])
        );
        let minor = i64::try_from(random.below(20_000)).unwrap() - 12_000;
        let minor = if n % 17 == 0 { 0 } else { minor };
        let id = add(&ledger, accounts[random.below(4)], &day, minor);
        match random.below(6) {
            0 => {
                ledger.mark_transfers(&[id], None).unwrap();
            }
            1..=3 => {
                let category = random.pick(&categories);
                ledger.set_category(&[id], Some(category)).unwrap();
            }
            _ => {}
        }
        if n % 20 == 0 {
            let out = add(&ledger, accounts[0], &day, -500 - n);
            let into = add(&ledger, accounts[1], &day, 500 + n);
            if n % 40 == 0 {
                ledger.link_transfer(out, into).unwrap();
            }
        }
    }
    ledger
}

fn all_rows(ledger: &Ledger) -> Vec<StoredTransaction> {
    let (_, page) = ledger
        .list_transactions(&TransactionFilter::everything(), None, 500)
        .unwrap();
    assert!(page.next.is_none());
    page.transactions
}

struct Plain<'a> {
    rows: Vec<&'a StoredTransaction>,
    income: Vec<CategoryId>,
}

impl<'a> Plain<'a> {
    fn new(ledger: &Ledger, rows: &'a [StoredTransaction], code: &str) -> Self {
        let (_, categories) = ledger.list_categories().unwrap();
        Plain {
            rows: rows
                .iter()
                .filter(|row| row.transaction.amount.currency().code() == code)
                .collect(),
            income: categories
                .iter()
                .filter(|stored| stored.kind == CategoryKind::Income)
                .map(|stored| stored.id)
                .collect(),
        }
    }

    fn total(&self, figure: SpendingFigure, period: Period) -> (usize, i64) {
        let went_out = |row: &StoredTransaction| match row.category {
            Some(category) => !self.income.contains(&category),
            None => row.transaction.amount.minor() < 0,
        };
        let amounts: Vec<i64> = self
            .rows
            .iter()
            .filter(|row| (period.first()..=period.last()).contains(&row.transaction.posted))
            .filter(|row| row.transfer.is_none())
            .filter(|row| match figure {
                SpendingFigure::CameIn => !went_out(row),
                SpendingFigure::WentOut => went_out(row),
                SpendingFigure::LeftOver => true,
                SpendingFigure::Category(category) => row.category == Some(category),
                SpendingFigure::Uncategorised => row.category.is_none() && went_out(row),
            })
            .map(|row| row.transaction.amount.minor())
            .collect();
        (amounts.len(), amounts.iter().sum())
    }

    fn usual(&self, figure: SpendingFigure, before: Month, newest: Date) -> Option<i64> {
        let oldest = self.rows.iter().map(|row| row.transaction.posted).min()?;
        let mut totals: Vec<i64> = (1..)
            .map_while(|back| before.plus(-back))
            .take_while(|month| month.first_day() >= oldest)
            .filter(|month| month.last_day() <= newest)
            .take(6)
            .map(|month| self.total(figure, MonthRange::one(month).into()).1)
            .collect();
        totals.sort_unstable();
        match totals.len() {
            0..=2 => None,
            count if count % 2 == 1 => Some(totals[count / 2]),
            count => {
                let twice = totals[count / 2 - 1] + totals[count / 2];
                let away_from_zero = (twice.abs() + 1) / 2;
                Some(away_from_zero * twice.signum())
            }
        }
    }
}

fn minor(figure: Figure) -> i64 {
    match figure {
        Figure::Exact(money) => money.minor(),
        Figure::TooLarge(currency) => panic!("too large in {currency:?}"),
    }
}

fn assert_filter_lists(
    ledger: &Ledger,
    figure: SpendingFigure,
    currency: Currency,
    period: Period,
    shown: Figure,
) {
    let filter = figure.filter(currency, period);
    assert_eq!(filter.to_string().parse(), Ok(filter.clone()));
    let (_, page) = ledger.list_transactions(&filter, None, 500).unwrap();
    let listed: i64 = page
        .transactions
        .iter()
        .map(|row| {
            assert_eq!(row.transaction.amount.currency(), currency);
            row.transaction.amount.minor()
        })
        .sum();
    assert_eq!(listed, minor(shown), "{filter}");
    let (_, totals) = ledger.transaction_totals(&filter).unwrap();
    let total = totals.totals.first().map_or(0, |total| minor(total.total));
    assert_eq!(total, minor(shown), "{filter}");
    assert!(totals.totals.len() <= 1, "{filter}");
}

#[test]
fn every_figure_matches_a_plain_model_and_adds_up_from_the_rows_its_filter_lists() {
    for seed in 1..=4 {
        let ledger = random_ledger(seed);
        let rows = all_rows(&ledger);
        let newest = rows[0].transaction.posted;
        let day = |iso| Date::from_iso(iso).unwrap();
        let periods = [
            in_month("2026-08"),
            in_month("2026-03"),
            in_month("2025-12"),
            in_month("2027-02"),
            range("2026-06", "2026-08").into(),
            range("2025-01", "2027-12").into(),
            Period::new(day("2026-07-02"), day("2026-08-15")).unwrap(),
            Period::new(day("2026-07-15"), day("2026-07-15")).unwrap(),
        ];
        for period in periods {
            let (_, report) = ledger.spending(period).unwrap();
            let codes: Vec<_> = report.currencies.iter().map(|c| c.currency).collect();
            assert_eq!(
                codes,
                ["EUR", "GBP", "JPY", "KWD"].map(|c| Currency::new(c).unwrap())
            );
            for shown in report.currencies {
                let plain = Plain::new(&ledger, &rows, shown.currency.code());
                let before = Month::from(period.first());
                let mut parts = minor(shown.uncategorised.total);
                let flow = shown.cash_flow;
                for (figure, total) in [
                    (SpendingFigure::CameIn, flow.came_in),
                    (SpendingFigure::WentOut, flow.went_out),
                    (SpendingFigure::LeftOver, flow.left_over),
                    (SpendingFigure::Uncategorised, shown.uncategorised.total),
                ] {
                    assert_eq!(minor(total), plain.total(figure, period).1, "{figure:?}");
                    assert_filter_lists(&ledger, figure, shown.currency, period, total);
                }
                assert_eq!(
                    flow.usual_went_out.map(minor),
                    plain.usual(SpendingFigure::WentOut, before, newest)
                );
                assert_eq!(
                    shown.uncategorised.transactions,
                    plain.total(SpendingFigure::Uncategorised, period).0
                );
                assert_eq!(shown.categories.len(), 8);
                for category in &shown.categories {
                    let figure = SpendingFigure::Category(category.stored.id);
                    let spent = category.spent;
                    assert_eq!(
                        (spent.transactions, minor(spent.total)),
                        plain.total(figure, period)
                    );
                    assert_eq!(spent.usual.map(minor), plain.usual(figure, before, newest));
                    assert_filter_lists(&ledger, figure, shown.currency, period, spent.total);
                    parts += minor(spent.total);
                }
                assert_eq!(parts, minor(flow.went_out));
                assert!(
                    shown
                        .categories
                        .is_sorted_by_key(|category| minor(category.spent.total))
                );
            }
        }
    }
}

#[test]
fn each_month_of_a_range_is_what_that_month_gives_alone() {
    for seed in 1..=4 {
        let ledger = random_ledger(seed);
        for months in [
            range("2025-11", "2026-10"),
            range("2026-08", "2026-08"),
            range("2027-01", "2027-03"),
        ] {
            let (_, report) = ledger.spending_by_month(months).unwrap();
            assert_eq!(report.months, months);
            let whole = ledger.spending(months.into()).unwrap().1;
            for (shown, whole) in report.currencies.iter().zip(&whole.currencies) {
                assert_eq!(shown.likely_pairs, whole.likely_pairs);
                let length = usize::try_from(months.months()).unwrap();
                assert_eq!(shown.cash_flow.len(), length);
                assert_eq!(shown.uncategorised.len(), length);
            }
            for (n, month) in months.iter().enumerate() {
                let (_, alone) = ledger.spending(MonthRange::one(month).into()).unwrap();
                assert_eq!(report.currencies.len(), alone.currencies.len());
                for (shown, alone) in report.currencies.iter().zip(&alone.currencies) {
                    assert_eq!(shown.currency, alone.currency);
                    assert_eq!(shown.cash_flow[n], alone.cash_flow);
                    assert_eq!(shown.uncategorised[n], alone.uncategorised);
                    assert_eq!(shown.categories.len(), alone.categories.len());
                    for category in &shown.categories {
                        let alone = alone
                            .categories
                            .iter()
                            .find(|other| other.stored == category.stored)
                            .unwrap();
                        assert_eq!(category.months[n], alone.spent);
                    }
                }
            }
        }
    }
}

#[test]
fn a_refund_takes_its_spending_back_and_an_uncategorised_payment_in_came_in() {
    let ledger = Ledger::open_in_memory().unwrap();
    let everyday = create_account(&ledger, "Everyday", "GBP");
    spend(&ledger, everyday, "Shopping", "2026-11-03", -5_000);
    spend(&ledger, everyday, "Shopping", "2026-11-20", 5_000);
    add(&ledger, everyday, "2026-11-21", 700);

    let shown = report(&ledger, in_month("2026-11"));

    assert_eq!(spent(&shown, "Shopping").total, exact(0));
    assert_eq!(spent(&shown, "Shopping").transactions, 2);
    assert_eq!(shown.cash_flow.came_in, exact(700));
    assert_eq!(shown.cash_flow.went_out, exact(0));
    assert_eq!(shown.cash_flow.left_over, exact(700));
    assert_eq!(shown.uncategorised.transactions, 0);
}

#[test]
fn money_out_of_an_income_category_lowers_what_came_in() {
    let ledger = Ledger::open_in_memory().unwrap();
    let everyday = create_account(&ledger, "Everyday", "GBP");
    spend(&ledger, everyday, "Income", "2026-11-03", 200_000);
    spend(&ledger, everyday, "Income", "2026-11-20", -15_000);

    let shown = report(&ledger, in_month("2026-11"));

    assert_eq!(shown.cash_flow.came_in, exact(185_000));
    assert_eq!(shown.cash_flow.went_out, exact(0));
    assert!(
        shown
            .categories
            .iter()
            .all(|category| category.stored.kind == CategoryKind::Spending)
    );
}

#[test]
fn transfers_count_nowhere_with_one_side_or_two() {
    let ledger = Ledger::open_in_memory().unwrap();
    let everyday = create_account(&ledger, "Everyday", "GBP");
    let card = create_account(&ledger, "Card", "GBP");
    let out = add(&ledger, everyday, "2026-11-03", -5_000);
    let into = add(&ledger, card, "2026-11-04", 5_000);
    let lone = add(&ledger, everyday, "2026-11-05", -900);
    add(&ledger, everyday, "2026-11-06", -1);

    let waiting = report(&ledger, in_month("2026-11"));
    assert_eq!(waiting.cash_flow.went_out, exact(-5_901));
    assert_eq!(waiting.cash_flow.came_in, exact(5_000));
    assert_eq!(
        waiting.likely_pairs,
        LikelyPairs {
            pairs: 1,
            total: exact(5_000)
        }
    );

    ledger.link_transfer(out, into).unwrap();
    ledger.mark_transfers(&[lone], None).unwrap();

    let shown = report(&ledger, in_month("2026-11"));
    assert_eq!(shown.cash_flow.went_out, exact(-1));
    assert_eq!(shown.cash_flow.came_in, exact(0));
    assert_eq!(shown.uncategorised.transactions, 1);
    assert_eq!(shown.likely_pairs.pairs, 0);
}

#[test]
fn a_likely_pair_waits_in_every_period_that_holds_either_side_and_no_other() {
    let ledger = Ledger::open_in_memory().unwrap();
    let everyday = create_account(&ledger, "Everyday", "GBP");
    let card = create_account(&ledger, "Card", "GBP");
    create_account(&ledger, "Tokyo", "JPY");
    add(&ledger, everyday, "2026-10-31", -5_000);
    add(&ledger, card, "2026-11-02", 5_000);

    for (month, pairs) in [
        ("2026-09", 0),
        ("2026-10", 1),
        ("2026-11", 1),
        ("2026-12", 0),
    ] {
        let (_, report) = ledger.spending(in_month(month)).unwrap();
        let counts: Vec<_> = report
            .currencies
            .iter()
            .map(|shown| (shown.currency.code().to_owned(), shown.likely_pairs.pairs))
            .collect();
        assert_eq!(
            counts,
            [("GBP".to_owned(), pairs), ("JPY".to_owned(), 0)],
            "{month}"
        );
    }
    let between = Date::from_iso("2026-11-01").unwrap();
    let shown = report(&ledger, Period::new(between, between).unwrap());
    assert_eq!(shown.likely_pairs.pairs, 0);
}

#[test]
fn a_likely_pair_waits_only_where_accepting_it_would_change_the_figures() {
    let ledger = Ledger::open_in_memory().unwrap();
    let everyday = create_account(&ledger, "Everyday", "GBP");
    let card = create_account(&ledger, "Card", "GBP");
    let out = add(&ledger, everyday, "2026-10-31", -5_000);
    let into = add(&ledger, card, "2026-11-02", 5_000);
    let waiting =
        || ["2026-10", "2026-11"].map(|month| report(&ledger, in_month(month)).likely_pairs.pairs);
    assert_eq!(waiting(), [1, 1]);

    ledger.mark_transfers(&[out], None).unwrap();
    assert_eq!(waiting(), [0, 1]);

    ledger.mark_transfers(&[into], None).unwrap();
    assert_eq!(waiting(), [0, 0]);
    assert_eq!(ledger.suggested_transfers().unwrap().1.len(), 1);
}

#[test]
fn a_usual_month_needs_three_full_months_and_looks_at_the_last_six() {
    let ledger = Ledger::open_in_memory().unwrap();
    let everyday = create_account(&ledger, "Everyday", "GBP");
    let each = [
        ("2026-01-15", -1),
        ("2026-02-15", -100_000),
        ("2026-03-15", -100),
        ("2026-04-15", -200),
        ("2026-05-15", -300),
        ("2026-06-15", -90_000),
        ("2026-07-15", -400),
        ("2026-08-15", -500),
        ("2026-09-15", -7),
    ];
    for (day, minor) in each {
        spend(&ledger, everyday, "Groceries", day, minor);
    }
    for (month, usual) in [
        ("2026-01", None),
        ("2026-04", None),
        ("2026-05", Some(-200)),
        ("2026-06", Some(-250)),
        ("2026-08", Some(-350)),
        ("2026-09", Some(-350)),
        ("2026-12", Some(-350)),
    ] {
        let shown = report(&ledger, in_month(month));
        let usual = usual.map(exact);
        assert_eq!(shown.cash_flow.usual_went_out, usual, "{month}");
        assert_eq!(spent(&shown, "Groceries").usual, usual, "{month}");
        assert_eq!(
            spent(&shown, "Bills").usual,
            usual.map(|_| exact(0)),
            "{month}"
        );
    }
}

#[test]
fn a_month_counts_as_full_from_its_first_day_to_its_last() {
    let ledger = Ledger::open_in_memory().unwrap();
    let everyday = create_account(&ledger, "Everyday", "GBP");
    for day in ["2026-01-01", "2026-02-10", "2026-03-30"] {
        spend(&ledger, everyday, "Groceries", day, -100);
    }
    let usual = || {
        report(&ledger, in_month("2026-04"))
            .cash_flow
            .usual_went_out
    };
    assert_eq!(usual(), None);

    spend(&ledger, everyday, "Groceries", "2026-03-31", -100);

    assert_eq!(usual(), Some(exact(-100)));
}

#[test]
fn a_currency_that_started_later_is_not_judged_by_months_before_it() {
    let ledger = Ledger::open_in_memory().unwrap();
    let everyday = create_account(&ledger, "Everyday", "GBP");
    let tokyo = create_account(&ledger, "Tokyo", "JPY");
    for month in 1..=9 {
        add(&ledger, everyday, &format!("2026-{month:02}-01"), -100);
    }
    for month in 5..=8 {
        add(&ledger, tokyo, &format!("2026-{month:02}-02"), -300);
    }
    let yen = |period| {
        let (_, report) = ledger.spending(period).unwrap();
        report.currencies[1].cash_flow.usual_went_out.map(minor)
    };

    assert_eq!(yen(in_month("2026-08")), None);
    assert_eq!(yen(in_month("2026-09")), Some(-300));
}

#[test]
fn half_a_minor_unit_rounds_away_from_zero() {
    for (values, expected) in [
        (vec![-3, -2, -1], -2),
        (vec![-1, -2, -9, 0], -2),
        (vec![1, 2, 9, 0], 2),
        (vec![-4, -2, -2, -4], -3),
        (vec![-1, 0, 0, 1], 0),
        (vec![-1, -1, 0, 0], -1),
    ] {
        assert_eq!(median(values.clone()), expected, "{values:?}");
    }
}

#[test]
fn a_ledger_with_no_accounts_or_no_transactions_still_gives_a_report() {
    let ledger = Ledger::open_in_memory().unwrap();
    let period = in_month("2026-11");
    assert!(ledger.spending(period).unwrap().1.currencies.is_empty());
    let first = range("0001-01", "0001-02");
    assert!(
        ledger
            .spending_by_month(first)
            .unwrap()
            .1
            .currencies
            .is_empty()
    );

    let everyday = create_account(&ledger, "Everyday", "GBP");
    let shown = report(&ledger, period);
    assert_eq!(shown.cash_flow.left_over, exact(0));
    assert_eq!(shown.cash_flow.usual_went_out, None);

    add(&ledger, everyday, "0001-01-01", -100);
    let (_, shown) = ledger.spending_by_month(first).unwrap();
    assert_eq!(shown.currencies[0].cash_flow[0].went_out, exact(-100));
    let last = MonthRange::one(Month::MAX);
    ledger.spending_by_month(last).unwrap();
}

#[test]
fn a_figure_past_the_largest_amount_says_so_and_the_others_stay_exact() {
    let ledger = Ledger::open_in_memory().unwrap();
    let everyday = create_account(&ledger, "Everyday", "GBP");
    spend(&ledger, everyday, "Groceries", "2026-11-01", i64::MIN);
    spend(&ledger, everyday, "Bills", "2026-11-01", -1);
    spend(&ledger, everyday, "Income", "2026-11-01", 5);

    let shown = report(&ledger, in_month("2026-11"));

    assert_eq!(shown.cash_flow.went_out, Figure::TooLarge(gbp()));
    assert_eq!(shown.cash_flow.came_in, exact(5));
    assert_eq!(shown.categories[0].spent.total, exact(i64::MIN));
    assert_eq!(shown.categories[1].spent.total, exact(-1));
}

#[test]
fn marking_a_category_as_income_moves_its_rows_to_what_came_in() {
    let file = TempLedger::new();
    let everyday = create_account(&file.ledger, "Everyday", "GBP");
    spend(&file.ledger, everyday, "Other", "2026-11-01", 4_000);
    let period = in_month("2026-11");
    let (before, _) = file.ledger.spending(period).unwrap();
    assert_eq!(
        report(&file.ledger, period).cash_flow.went_out,
        exact(4_000)
    );

    let other = named(&file.ledger, "Other");
    file.ledger
        .set_category_kind(other, CategoryKind::Income)
        .unwrap();

    let (after, _) = file.ledger.spending(period).unwrap();
    assert_ne!(before, after);
    assert_eq!(after, file.ledger.revision().unwrap());
    let shown = report(&file.ledger, period);
    assert_eq!(shown.cash_flow.came_in, exact(4_000));
    assert_eq!(shown.cash_flow.went_out, exact(0));
}
