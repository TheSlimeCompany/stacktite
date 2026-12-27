use std::collections::BTreeMap;

use rusqlite::types::Type;
use rusqlite::{Connection, params};
use stacktite_core::{Account, Currency, Date, Month, MonthRange};

use crate::accounts::{COUNTS_TOWARDS_BALANCE, balance_minor, exact_sum, read_sum, stored_account};
use crate::{AccountId, Error, Figure, Ledger, Result, Revision, StoredAccount};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MonthEndBalances {
    pub months: MonthRange,
    pub accounts: Vec<AccountMonthEnds>,
    pub totals: Vec<CurrencyMonthEnds>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountMonthEnds {
    pub id: AccountId,
    pub account: Account,
    pub balances: Vec<Option<Figure>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CurrencyMonthEnds {
    pub currency: Currency,
    pub totals: Vec<TotalAtMonthEnd>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TotalAtMonthEnd {
    pub accounts: usize,
    pub total: Option<Figure>,
}

impl Ledger {
    pub fn month_end_balances(
        &self,
        months: MonthRange,
        account: Option<AccountId>,
    ) -> Result<(Revision, MonthEndBalances)> {
        self.read_with_revision(|conn: &Connection| {
            let held = held_accounts(conn, account)?;
            if let (Some(id), true) = (account, held.is_empty()) {
                return Err(Error::UnknownAccount(id));
            }
            let mut sums = month_sums(conn, months, account)?;
            let ends: Vec<Month> = months.iter().collect();
            let mut accounts = Vec::with_capacity(held.len());
            let mut totals: BTreeMap<String, CurrencyRun> = BTreeMap::new();
            for held in held {
                let currency = held.stored.account.currency();
                let sums = sums.remove(&held.stored.id);
                let exact = exact_balances(&held, sums, &ends);
                let run = totals
                    .entry(currency.code().to_owned())
                    .or_insert_with(|| CurrencyRun::new(currency, ends.len()));
                run.add(&exact);
                accounts.push(AccountMonthEnds {
                    id: held.stored.id,
                    balances: exact
                        .iter()
                        .map(|minor| minor.map(|minor| Figure::from_sum(minor, currency)))
                        .collect(),
                    account: held.stored.account,
                });
            }
            Ok(MonthEndBalances {
                months,
                accounts,
                totals: totals.into_values().map(CurrencyRun::finish).collect(),
            })
        })
    }
}

struct HeldAccount {
    stored: StoredAccount,
    first_posted: Option<Month>,
}

struct CurrencyRun {
    currency: Currency,
    months: Vec<(usize, i128)>,
}

impl CurrencyRun {
    fn new(currency: Currency, months: usize) -> Self {
        CurrencyRun {
            currency,
            months: vec![(0, 0); months],
        }
    }

    fn add(&mut self, balances: &[Option<i128>]) {
        for ((accounts, sum), balance) in self.months.iter_mut().zip(balances) {
            if let Some(minor) = balance {
                *accounts += 1;
                *sum += minor;
            }
        }
    }

    fn finish(self) -> CurrencyMonthEnds {
        let currency = self.currency;
        CurrencyMonthEnds {
            currency,
            totals: self
                .months
                .into_iter()
                .map(|(accounts, sum)| TotalAtMonthEnd {
                    accounts,
                    total: (accounts > 0).then(|| Figure::from_sum(sum, currency)),
                })
                .collect(),
        }
    }
}

fn held_accounts(conn: &Connection, account: Option<AccountId>) -> Result<Vec<HeldAccount>> {
    let mut statement = conn.prepare(
        "SELECT a.id, a.name, a.kind, a.currency, a.opening_balance_minor, a.opening_balance_on,
                (SELECT min(t.posted) FROM transactions t WHERE t.account_id = a.id)
         FROM accounts a
         WHERE ?1 IS NULL OR a.id = ?1
         ORDER BY a.name_key, a.id",
    )?;
    let rows = statement.query_map([account.map(|id| id.0)], |row| {
        let first_posted = row
            .get::<_, Option<String>>(6)?
            .map(|posted| Date::from_iso(&posted))
            .transpose()
            .map_err(|e| rusqlite::Error::FromSqlConversionFailure(6, Type::Text, e.into()))?;
        Ok(HeldAccount {
            stored: stored_account(row)?,
            first_posted: first_posted.map(Month::from),
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn month_sums_query() -> String {
    format!(
        "SELECT a.id,
                max(0, CAST(substr(t.posted, 1, 4) AS INTEGER) * 12
                       + CAST(substr(t.posted, 6, 2) AS INTEGER) - 1 - ?2),
                {}
         FROM accounts a
         CROSS JOIN transactions t ON t.account_id = a.id
              AND {COUNTS_TOWARDS_BALANCE} AND t.posted <= ?3
         WHERE ?1 IS NULL OR a.id = ?1
         GROUP BY a.id, 2",
        exact_sum("t.amount_minor")
    )
}

fn first_month_index(months: MonthRange) -> i64 {
    let first = months.first();
    i64::from(first.year()) * 12 + i64::from(first.number()) - 1
}

fn month_sums(
    conn: &Connection,
    months: MonthRange,
    account: Option<AccountId>,
) -> Result<BTreeMap<AccountId, Vec<i128>>> {
    let mut statement = conn.prepare(&month_sums_query())?;
    let rows = statement.query_map(
        params![
            account.map(|id| id.0),
            first_month_index(months),
            months.last().last_day().to_iso_string()
        ],
        |row| {
            Ok((
                AccountId(row.get(0)?),
                row.get::<_, i64>(1)?,
                read_sum(row, 2)?,
            ))
        },
    )?;
    let length = usize::try_from(months.months()).unwrap_or(0);
    let mut sums: BTreeMap<AccountId, Vec<i128>> = BTreeMap::new();
    for row in rows {
        let (id, bucket, sum) = row?;
        let bucket = usize::try_from(bucket).unwrap_or(0).min(length - 1);
        sums.entry(id).or_insert_with(|| vec![0; length])[bucket] += sum;
    }
    Ok(sums)
}

fn exact_balances(
    held: &HeldAccount,
    sums: Option<Vec<i128>>,
    ends: &[Month],
) -> Vec<Option<i128>> {
    let account = &held.stored.account;
    let mut sums = sums.unwrap_or_else(|| vec![0; ends.len()]).into_iter();
    let mut running = 0;
    ends.iter()
        .map(|&month| {
            running += sums.next().unwrap_or(0);
            has_balance(account, held.first_posted, month).then(|| balance_minor(account, running))
        })
        .collect()
}

fn has_balance(account: &Account, first_posted: Option<Month>, month: Month) -> bool {
    match (account.opening_balance(), first_posted) {
        (Some(opening), _) => month.last_day() >= opening.on,
        (None, Some(first)) => month >= first,
        (None, None) => true,
    }
}

#[cfg(test)]
mod tests {
    use stacktite_core::{AccountKind, Fingerprint, Money, OpeningBalance, Transaction};

    use super::*;

    fn currency(code: &str) -> Currency {
        Currency::new(code).unwrap()
    }

    fn month(iso: &str) -> Month {
        Month::from_iso(iso).unwrap()
    }

    fn range(first: &str, last: &str) -> MonthRange {
        MonthRange::between(month(first), month(last))
    }

    fn plain(name: &str, code: &str) -> Account {
        Account::new(name, AccountKind::Current, currency(code), None).unwrap()
    }

    fn opened(name: &str, code: &str, minor: i64, on: &str) -> Account {
        let currency = currency(code);
        let opening = OpeningBalance {
            amount: Money::from_minor(minor, currency),
            on: Date::from_iso(on).unwrap(),
        };
        Account::new(name, AccountKind::Current, currency, Some(opening)).unwrap()
    }

    fn add(ledger: &Ledger, account: &Account, transactions: &[(&str, i64)]) -> AccountId {
        let id = ledger.create_account(account).unwrap();
        add_to(ledger, id, account, transactions);
        id
    }

    fn add_to(ledger: &Ledger, id: AccountId, account: &Account, transactions: &[(&str, i64)]) {
        let taken: i64 = ledger
            .read(|conn| {
                Ok(conn.query_row("SELECT count(*) FROM transactions", [], |row| row.get(0))?)
            })
            .unwrap();
        let transactions: Vec<_> = transactions
            .iter()
            .zip(taken..)
            .map(|(&(posted, minor), n)| Transaction {
                posted: Date::from_iso(posted).unwrap(),
                amount: Money::from_minor(minor, account.currency()),
                payee: "Shop".to_owned(),
                memo: None,
                fingerprint: Fingerprint::from_text(format!("print {n}")),
                bank_transaction_id: None,
            })
            .collect();
        ledger
            .write(|tx| crate::transactions::insert_transactions(tx, id, None, &transactions))
            .unwrap();
    }

    fn report(ledger: &Ledger, months: MonthRange, account: Option<AccountId>) -> MonthEndBalances {
        ledger.month_end_balances(months, account).unwrap().1
    }

    fn minor_of(figure: &Figure) -> i64 {
        match figure {
            Figure::Exact(money) => money.minor(),
            Figure::TooLarge(currency) => panic!("too large in {currency}"),
        }
    }

    fn minors(balances: &[Option<Figure>]) -> Vec<Option<i64>> {
        balances
            .iter()
            .map(|figure| figure.as_ref().map(minor_of))
            .collect()
    }

    fn totals(report: &MonthEndBalances, code: &str) -> Vec<(usize, Option<i64>)> {
        let run = report
            .totals
            .iter()
            .find(|run| run.currency == currency(code))
            .unwrap();
        run.totals
            .iter()
            .map(|total| (total.accounts, total.total.as_ref().map(minor_of)))
            .collect()
    }

    fn assert_last_point_matches_accounts(ledger: &Ledger, months: MonthRange) {
        let report = report(ledger, months, None);
        let (_, shown) = ledger.list_account_balances().unwrap();
        assert_eq!(report.accounts.len(), shown.accounts.len());
        for (ends, shown) in report.accounts.iter().zip(&shown.accounts) {
            assert_eq!(ends.id, shown.id);
            assert_eq!(ends.account, shown.account);
            assert_eq!(ends.balances.last().unwrap(), &Some(shown.balance));
        }
        assert_eq!(report.totals.len(), shown.totals.len());
        for (run, shown) in report.totals.iter().zip(&shown.totals) {
            let last = run.totals.last().unwrap();
            assert_eq!(last.accounts, shown.accounts);
            assert_eq!(last.total, Some(shown.total));
        }
    }

    #[test]
    fn no_accounts_give_a_report_with_no_accounts_and_no_totals() {
        let ledger = Ledger::open_in_memory().unwrap();
        let months = range("2026-01", "2026-03");

        let report = report(&ledger, months, None);

        assert_eq!(report.months, months);
        assert!(report.accounts.is_empty());
        assert!(report.totals.is_empty());
    }

    #[test]
    fn an_unknown_account_is_refused() {
        let ledger = Ledger::open_in_memory().unwrap();
        let id = ledger.create_account(&plain("Gone", "GBP")).unwrap();
        let (_, details) = ledger.account_details(id).unwrap();
        ledger.delete_account(id, &details.contents).unwrap();

        let result = ledger.month_end_balances(range("2026-01", "2026-03"), Some(id));

        assert!(matches!(result, Err(Error::UnknownAccount(unknown)) if unknown == id));
    }

    #[test]
    fn months_without_transactions_carry_the_balance_forward() {
        let ledger = Ledger::open_in_memory().unwrap();
        let account = opened("Everyday", "GBP", 1_000, "2026-01-31");
        let id = add(
            &ledger,
            &account,
            &[("2026-02-10", -300), ("2026-05-02", 50)],
        );

        let report = report(&ledger, range("2026-01", "2026-06"), None);

        assert_eq!(report.accounts[0].id, id);
        assert_eq!(
            minors(&report.accounts[0].balances),
            [
                Some(1_000),
                Some(700),
                Some(700),
                Some(700),
                Some(750),
                Some(750)
            ]
        );
    }

    #[test]
    fn transactions_before_the_range_count_towards_every_month_in_it() {
        let ledger = Ledger::open_in_memory().unwrap();
        add(
            &ledger,
            &plain("Everyday", "GBP"),
            &[("2020-03-04", 500), ("2025-12-31", 20), ("2026-02-01", 7)],
        );

        let report = report(&ledger, range("2026-01", "2026-03"), None);

        assert_eq!(
            minors(&report.accounts[0].balances),
            [Some(520), Some(527), Some(527)]
        );
    }

    #[test]
    fn transactions_after_a_months_end_never_count_towards_it() {
        let ledger = Ledger::open_in_memory().unwrap();
        add(
            &ledger,
            &plain("Everyday", "GBP"),
            &[("2026-01-31", 1), ("2026-02-01", 10), ("2090-01-01", 100)],
        );

        let report = report(&ledger, range("2026-01", "2026-02"), None);

        assert_eq!(minors(&report.accounts[0].balances), [Some(1), Some(11)]);
    }

    #[test]
    fn an_opening_day_on_the_last_day_of_a_month_gives_that_month_the_opening_balance() {
        let ledger = Ledger::open_in_memory().unwrap();
        add(
            &ledger,
            &opened("Everyday", "GBP", 1_000, "2026-02-28"),
            &[("2026-02-28", 999), ("2026-02-20", 5), ("2026-03-01", -1)],
        );

        let report = report(&ledger, range("2026-01", "2026-03"), None);

        assert_eq!(
            minors(&report.accounts[0].balances),
            [None, Some(1_000), Some(999)]
        );
    }

    #[test]
    fn an_opening_day_on_the_first_of_a_month_leaves_the_month_before_without_a_balance() {
        let ledger = Ledger::open_in_memory().unwrap();
        add(
            &ledger,
            &opened("Everyday", "GBP", 1_000, "2026-03-01"),
            &[("2026-03-01", 999), ("2026-03-02", -4)],
        );

        let report = report(&ledger, range("2026-02", "2026-04"), None);

        assert_eq!(
            minors(&report.accounts[0].balances),
            [None, Some(996), Some(996)]
        );
    }

    #[test]
    fn an_opening_day_in_the_middle_of_the_range_starts_the_balance_there() {
        let ledger = Ledger::open_in_memory().unwrap();
        add(
            &ledger,
            &opened("Everyday", "GBP", -50, "2026-04-15"),
            &[("2026-01-10", 80), ("2026-04-15", 8), ("2026-04-16", 1)],
        );

        let report = report(&ledger, range("2026-02", "2026-06"), None);

        assert_eq!(
            minors(&report.accounts[0].balances),
            [None, None, Some(-49), Some(-49), Some(-49)]
        );
        assert_eq!(
            totals(&report, "GBP"),
            [
                (0, None),
                (0, None),
                (1, Some(-49)),
                (1, Some(-49)),
                (1, Some(-49))
            ]
        );
    }

    #[test]
    fn an_account_without_an_opening_balance_starts_at_its_first_transactions_month() {
        let ledger = Ledger::open_in_memory().unwrap();
        add(
            &ledger,
            &plain("Running", "GBP"),
            &[("2026-03-31", 100), ("2026-03-02", 20), ("2026-05-01", -5)],
        );

        let report = report(&ledger, range("2026-01", "2026-06"), None);

        assert!(report.accounts[0].account.opening_balance().is_none());
        assert_eq!(
            minors(&report.accounts[0].balances),
            [None, None, Some(120), Some(120), Some(115), Some(115)]
        );
        assert_eq!(
            totals(&report, "GBP"),
            [
                (0, None),
                (0, None),
                (1, Some(120)),
                (1, Some(120)),
                (1, Some(115)),
                (1, Some(115))
            ]
        );
    }

    #[test]
    fn an_account_without_an_opening_balance_or_transactions_is_zero_in_every_month() {
        let ledger = Ledger::open_in_memory().unwrap();
        add(&ledger, &plain("Empty", "GBP"), &[]);

        let report = report(&ledger, range("2026-01", "2026-03"), None);

        assert_eq!(minors(&report.accounts[0].balances), [Some(0); 3]);
        assert_eq!(totals(&report, "GBP"), [(1, Some(0)); 3]);
    }

    #[test]
    fn an_account_whose_transactions_all_come_after_the_range_has_no_balance_in_it() {
        let ledger = Ledger::open_in_memory().unwrap();
        add(&ledger, &plain("Late", "GBP"), &[("2030-01-01", 5)]);

        let report = report(&ledger, range("2026-01", "2026-02"), None);

        assert_eq!(minors(&report.accounts[0].balances), [None, None]);
    }

    #[test]
    fn an_opening_balance_with_no_transactions_holds_from_its_opening_day() {
        let ledger = Ledger::open_in_memory().unwrap();
        add(&ledger, &opened("Saved", "GBP", 4_200, "2026-02-10"), &[]);

        let report = report(&ledger, range("2026-01", "2026-03"), None);

        assert_eq!(
            minors(&report.accounts[0].balances),
            [None, Some(4_200), Some(4_200)]
        );
    }

    #[test]
    fn a_leap_february_ends_on_the_twenty_ninth() {
        let ledger = Ledger::open_in_memory().unwrap();
        add(
            &ledger,
            &plain("Everyday", "GBP"),
            &[("2028-02-29", 1), ("2028-03-01", 10), ("2027-02-28", 100)],
        );

        let leap = report(&ledger, range("2028-02", "2028-02"), None);
        let years = report(&ledger, range("2027-02", "2028-03"), None);

        assert_eq!(minors(&leap.accounts[0].balances), [Some(101)]);
        let balances = minors(&years.accounts[0].balances);
        assert_eq!(balances[0], Some(100));
        assert_eq!(balances[12], Some(101));
        assert_eq!(balances[13], Some(111));
    }

    #[test]
    fn a_range_of_one_month_holds_one_point() {
        let ledger = Ledger::open_in_memory().unwrap();
        add(&ledger, &plain("Everyday", "GBP"), &[("2026-01-05", 9)]);

        let report = report(&ledger, MonthRange::one(month("2026-01")), None);

        assert_eq!(minors(&report.accounts[0].balances), [Some(9)]);
        assert_eq!(totals(&report, "GBP"), [(1, Some(9))]);
    }

    #[test]
    fn a_range_entirely_before_anything_has_no_balances() {
        let ledger = Ledger::open_in_memory().unwrap();
        add(&ledger, &plain("Running", "GBP"), &[("2026-05-05", 9)]);
        add(
            &ledger,
            &opened("Opened", "GBP", 100, "2026-05-01"),
            &[("2026-05-05", 9)],
        );

        let report = report(&ledger, range("2025-01", "2025-03"), None);

        for account in &report.accounts {
            assert_eq!(minors(&account.balances), [None; 3]);
        }
        assert_eq!(totals(&report, "GBP"), [(0, None); 3]);
    }

    #[test]
    fn a_range_after_everything_holds_the_final_balance_throughout() {
        let ledger = Ledger::open_in_memory().unwrap();
        add(
            &ledger,
            &opened("Opened", "GBP", 100, "2026-05-01"),
            &[("2026-05-05", 9), ("2026-04-05", 900)],
        );

        let report = report(&ledger, range("2030-11", "2031-02"), None);

        assert_eq!(minors(&report.accounts[0].balances), [Some(109); 4]);
    }

    #[test]
    fn year_ends_fall_in_december_and_the_next_january_continues_from_them() {
        let ledger = Ledger::open_in_memory().unwrap();
        add(
            &ledger,
            &plain("Everyday", "GBP"),
            &[("2025-12-31", 1), ("2026-01-01", 2), ("2026-12-31", 4)],
        );

        let report = report(&ledger, range("2025-12", "2027-01"), None);

        let balances = minors(&report.accounts[0].balances);
        assert_eq!(balances.len(), 14);
        assert_eq!(balances[0], Some(1));
        assert_eq!(balances[1], Some(3));
        assert_eq!(balances[12], Some(7));
        assert_eq!(balances[13], Some(7));
    }

    #[test]
    fn the_first_and_last_months_that_exist_can_be_reported() {
        let ledger = Ledger::open_in_memory().unwrap();
        add(
            &ledger,
            &plain("Everyday", "GBP"),
            &[("0001-01-01", 1), ("9999-12-31", 10), ("0001-01-31", 2)],
        );

        let first = report(&ledger, MonthRange::one(Month::MIN), None);
        let last = report(&ledger, MonthRange::one(Month::MAX), None);
        let both = report(&ledger, MonthRange::between(Month::MIN, Month::MAX), None);

        assert_eq!(minors(&first.accounts[0].balances), [Some(3)]);
        assert_eq!(minors(&last.accounts[0].balances), [Some(13)]);
        let balances = &both.accounts[0].balances;
        assert_eq!(balances.len(), 9999 * 12);
        assert_eq!(minors(&balances[..1]), [Some(3)]);
        assert_eq!(minors(&balances[balances.len() - 2..]), [Some(3), Some(13)]);
    }

    #[test]
    fn one_account_alone_is_reported_with_its_own_currency_total() {
        let ledger = Ledger::open_in_memory().unwrap();
        let first = add(&ledger, &plain("Alpha", "GBP"), &[("2026-01-05", 9)]);
        add(&ledger, &plain("Beta", "GBP"), &[("2026-01-06", 90)]);
        add(&ledger, &plain("Gamma", "JPY"), &[("2026-01-06", 900)]);

        let report = report(&ledger, range("2026-01", "2026-02"), Some(first));

        assert_eq!(report.accounts.len(), 1);
        assert_eq!(report.accounts[0].id, first);
        assert_eq!(report.totals.len(), 1);
        assert_eq!(totals(&report, "GBP"), [(1, Some(9)), (1, Some(9))]);
    }

    #[test]
    fn currencies_are_totalled_separately_in_code_order() {
        let ledger = Ledger::open_in_memory().unwrap();
        add(&ledger, &plain("A yen", "JPY"), &[("2026-01-05", 1_000)]);
        add(&ledger, &plain("B dinar", "KWD"), &[("2026-01-05", 1_234)]);
        add(&ledger, &plain("C pounds", "GBP"), &[("2026-01-05", 150)]);
        add(
            &ledger,
            &opened("D more pounds", "GBP", 10, "2026-01-31"),
            &[("2026-02-01", -20)],
        );

        let report = report(&ledger, range("2026-01", "2026-02"), None);

        let codes: Vec<&str> = report
            .totals
            .iter()
            .map(|run| run.currency.code())
            .collect();
        assert_eq!(codes, ["GBP", "JPY", "KWD"]);
        assert_eq!(totals(&report, "GBP"), [(2, Some(160)), (2, Some(140))]);
        assert_eq!(totals(&report, "JPY"), [(1, Some(1_000)); 2]);
        assert_eq!(totals(&report, "KWD"), [(1, Some(1_234)); 2]);
    }

    #[test]
    fn a_sum_past_i64_is_too_large_only_in_the_months_it_lasts() {
        let ledger = Ledger::open_in_memory().unwrap();
        add(
            &ledger,
            &plain("Big", "GBP"),
            &[
                ("2026-01-10", i64::MAX),
                ("2026-02-10", i64::MAX),
                ("2026-03-10", i64::MIN),
                ("2026-03-11", i64::MIN),
            ],
        );
        add(&ledger, &plain("Small", "GBP"), &[("2026-01-10", 1)]);

        let report = report(&ledger, range("2026-01", "2026-04"), None);

        let gbp = currency("GBP");
        let big = &report.accounts[0].balances;
        assert_eq!(
            big[0],
            Some(Figure::Exact(Money::from_minor(i64::MAX, gbp)))
        );
        assert_eq!(big[1], Some(Figure::TooLarge(gbp)));
        assert_eq!(big[2], Some(Figure::Exact(Money::from_minor(-2, gbp))));
        let total = &report.totals[0].totals;
        assert_eq!(total[0].total, Some(Figure::TooLarge(gbp)));
        assert_eq!(total[1].total, Some(Figure::TooLarge(gbp)));
        assert_eq!(
            total[2].total,
            Some(Figure::Exact(Money::from_minor(-1, gbp)))
        );
    }

    #[test]
    fn a_total_is_added_from_exact_sums_not_from_figures() {
        let ledger = Ledger::open_in_memory().unwrap();
        add(
            &ledger,
            &plain("Up", "GBP"),
            &[("2026-01-10", i64::MAX), ("2026-01-11", i64::MAX)],
        );
        add(
            &ledger,
            &plain("Down", "GBP"),
            &[("2026-01-10", i64::MIN), ("2026-01-11", i64::MIN)],
        );

        let report = report(&ledger, MonthRange::one(month("2026-01")), None);

        let gbp = currency("GBP");
        assert_eq!(report.accounts[0].balances[0], Some(Figure::TooLarge(gbp)));
        assert_eq!(report.accounts[1].balances[0], Some(Figure::TooLarge(gbp)));
        assert_eq!(
            report.totals[0].totals[0].total,
            Some(Figure::Exact(Money::from_minor(-2, gbp)))
        );
    }

    #[test]
    fn the_revision_is_the_one_the_report_was_read_at() {
        let ledger = Ledger::open_in_memory().unwrap();
        add(&ledger, &plain("Everyday", "GBP"), &[("2026-01-05", 9)]);

        let (revision, _) = ledger
            .month_end_balances(range("2026-01", "2026-02"), None)
            .unwrap();
        assert_eq!(revision, ledger.revision().unwrap());

        add(&ledger, &plain("Another", "GBP"), &[]);
        let (later, _) = ledger
            .month_end_balances(range("2026-01", "2026-02"), None)
            .unwrap();
        assert_ne!(later, revision);
        assert_eq!(later, ledger.revision().unwrap());
    }

    #[test]
    fn the_last_point_is_the_balance_the_accounts_place_shows() {
        let ledger = Ledger::open_in_memory().unwrap();
        add(
            &ledger,
            &opened("Everyday", "GBP", 1_000, "2026-02-14"),
            &[("2026-02-14", 70), ("2026-02-15", -30), ("2026-04-01", 5)],
        );
        add(&ledger, &plain("Running", "GBP"), &[("2026-03-03", 12)]);
        add(
            &ledger,
            &opened("Yen", "JPY", 500, "2026-03-31"),
            &[("2026-04-01", 5)],
        );
        add(&ledger, &plain("Empty", "KWD"), &[]);

        assert_last_point_matches_accounts(&ledger, range("2025-06", "2026-04"));
        assert_last_point_matches_accounts(&ledger, range("2026-04", "2026-04"));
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
    }

    struct Modelled {
        account: Account,
        transactions: Vec<(Date, i64)>,
    }

    fn modelled_balance(model: &Modelled, month: Month) -> Option<i128> {
        let account = &model.account;
        let first = model.transactions.iter().map(|&(posted, _)| posted).min();
        let held = match (account.opening_balance(), first) {
            (Some(opening), _) => month.last_day() >= opening.on,
            (None, Some(first)) => Month::from(first) <= month,
            (None, None) => true,
        };
        held.then(|| {
            let counted: i128 = model
                .transactions
                .iter()
                .filter(|&&(posted, _)| posted <= month.last_day())
                .filter(|&&(posted, _)| {
                    account
                        .opening_balance()
                        .is_none_or(|opening| posted > opening.on)
                })
                .map(|&(_, minor)| i128::from(minor))
                .sum();
            counted
                + account
                    .opening_balance()
                    .map_or(0, |opening| i128::from(opening.amount.minor()))
        })
    }

    fn random_model(random: &mut Random, ledger: &Ledger, number: usize) -> Modelled {
        const AMOUNTS: [i64; 10] = [
            0,
            1,
            -1,
            250,
            -4_999,
            1_000_000,
            -1_000_000,
            i64::MAX / 2,
            i64::MIN / 2,
            i64::MAX,
        ];
        let code = ["GBP", "JPY", "KWD"][random.below(3)];
        let name = format!("Account {number}");
        let account = if random.below(3) == 0 {
            plain(&name, code)
        } else {
            let on = format!(
                "2026-{:02}-{:02}",
                1 + random.below(12),
                1 + random.below(28)
            );
            opened(&name, code, AMOUNTS[random.below(AMOUNTS.len())] / 4, &on)
        };
        let mut transactions = Vec::new();
        for _ in 0..random.below(40) {
            let posted = Date::new(
                2025 + u16::try_from(random.below(3)).unwrap(),
                u8::try_from(1 + random.below(12)).unwrap(),
                u8::try_from(1 + random.below(28)).unwrap(),
            )
            .unwrap();
            transactions.push((posted, AMOUNTS[random.below(AMOUNTS.len())]));
        }
        let rows: Vec<(String, i64)> = transactions
            .iter()
            .map(|&(posted, minor)| (posted.to_iso_string(), minor))
            .collect();
        let rows: Vec<(&str, i64)> = rows
            .iter()
            .map(|(posted, minor)| (posted.as_str(), *minor))
            .collect();
        add(ledger, &account, &rows);
        Modelled {
            account,
            transactions,
        }
    }

    #[test]
    fn random_ledgers_agree_with_a_plain_model_in_every_month_and_with_accounts_at_the_end() {
        let mut random = Random(0xB41A);
        for round in 0..6 {
            let ledger = Ledger::open_in_memory().unwrap();
            let count = 2 + random.below(4);
            let mut models: Vec<Modelled> = (0..count)
                .map(|number| random_model(&mut random, &ledger, number))
                .collect();
            models.sort_by_key(|model| model.account.name().to_owned());
            let months = range("2025-06", "2028-02");

            let report = report(&ledger, months, None);

            assert_eq!(report.accounts.len(), models.len(), "round {round}");
            for (ends, model) in report.accounts.iter().zip(&models) {
                let currency = model.account.currency();
                let expected: Vec<Option<Figure>> = months
                    .iter()
                    .map(|month| {
                        modelled_balance(model, month)
                            .map(|minor| Figure::from_sum(minor, currency))
                    })
                    .collect();
                assert_eq!(
                    ends.balances,
                    expected,
                    "round {round} {}",
                    model.account.name()
                );
            }
            for run in &report.totals {
                for (index, month) in months.iter().enumerate() {
                    let held: Vec<i128> = models
                        .iter()
                        .filter(|model| model.account.currency() == run.currency)
                        .filter_map(|model| modelled_balance(model, month))
                        .collect();
                    let expected = TotalAtMonthEnd {
                        accounts: held.len(),
                        total: (!held.is_empty())
                            .then(|| Figure::from_sum(held.iter().sum(), run.currency)),
                    };
                    assert_eq!(run.totals[index], expected, "round {round} {month}");
                }
            }
            assert_last_point_matches_accounts(&ledger, months);
        }
    }

    #[test]
    fn the_report_adds_up_amounts_without_reading_the_transactions_table() {
        let ledger = Ledger::open_in_memory().unwrap();
        let plan: Vec<String> = ledger
            .read(|conn| {
                let mut statement =
                    conn.prepare(&format!("EXPLAIN QUERY PLAN {}", month_sums_query()))?;
                let rows = statement
                    .query_map(params![None::<i64>, 24_000, "2026-12-31"], |row| row.get(3))?;
                Ok(rows.collect::<rusqlite::Result<_>>()?)
            })
            .unwrap();
        let transactions: Vec<&String> = plan
            .iter()
            .filter(|step| step.split_whitespace().nth(1) == Some("t"))
            .collect();
        assert!(
            matches!(transactions[..], [step] if step.starts_with(
                "SEARCH t USING COVERING INDEX transactions_account_posted_amount "
            )),
            "{plan:?}"
        );
    }
}
