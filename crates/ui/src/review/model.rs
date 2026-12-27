use std::collections::HashMap;

use gpui::SharedString;
use stacktite_core::{Date, MonthRange};
use stacktite_ledger::{
    AccountId, CategoryId, Ledger, Period, Revision, StoredCategory, StoredTransaction,
    SuggestedTransfer, ToReview, TransactionId,
};

use super::list::Entry;
use crate::money;
use crate::period::months;
use crate::places::ledger::{current_month, date_label, description};
use crate::transfer_menu::Direction;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Key {
    Row(TransactionId),
    Pair(TransactionId, TransactionId),
}

impl Key {
    pub(super) fn is_all_of(self, transactions: &[TransactionId]) -> bool {
        match (self, transactions) {
            (Key::Row(id), [only]) => id == *only,
            (Key::Pair(out, into), [one, other]) => {
                (out, into) == (*one, *other) || (out, into) == (*other, *one)
            }
            _ => false,
        }
    }

    pub(super) fn touches(self, transactions: &[TransactionId]) -> bool {
        match self {
            Key::Row(id) => transactions.contains(&id),
            Key::Pair(out, into) => transactions.contains(&out) || transactions.contains(&into),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Row {
    pub(super) id: TransactionId,
    pub(super) posted: Date,
    pub(super) held_in: AccountId,
    pub(super) date: SharedString,
    pub(super) description: SharedString,
    pub(super) account: SharedString,
    pub(super) amount: SharedString,
    pub(super) direction: Direction,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Pair {
    pub(super) money_out: TransactionId,
    pub(super) money_in: TransactionId,
    pub(super) posted: Date,
    pub(super) date: SharedString,
    pub(super) description: SharedString,
    pub(super) detail: SharedString,
    pub(super) amount: SharedString,
    pub(super) if_dismissed: Vec<Row>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Item {
    Row(Row),
    Pair(Pair),
}

impl Entry for Item {
    type Key = Key;
    type Place = (Date, TransactionId);

    fn key(&self) -> Key {
        match self {
            Item::Row(row) => Key::Row(row.id),
            Item::Pair(pair) => Key::Pair(pair.money_out, pair.money_in),
        }
    }

    fn place(&self) -> (Date, TransactionId) {
        match self {
            Item::Row(row) => (row.posted, row.id),
            Item::Pair(pair) => (pair.posted, pair.money_out),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Scope {
    pub(super) period: Option<MonthRange>,
    pub(super) covered: MonthRange,
    pub(super) widened: bool,
}

impl Scope {
    pub(super) fn is_every_month(self) -> bool {
        self.widened || self.period.is_none()
    }

    fn shown(self) -> MonthRange {
        self.period
            .filter(|_| !self.widened)
            .unwrap_or(self.covered)
    }

    pub(super) fn asks_for(self) -> Option<Period> {
        (!self.is_every_month()).then(|| Period::from(self.shown()))
    }

    pub(super) fn has_years(self) -> bool {
        let shown = self.shown();
        shown.first().year() != shown.last().year()
    }

    pub(super) fn name(self) -> Option<String> {
        let months = self.period?;
        Some(months::name(months, current_month()))
    }

    pub(super) fn title(self) -> String {
        match self.name().filter(|_| !self.widened) {
            Some(name) => format!("Review {name}"),
            None => "Review every month".to_owned(),
        }
    }

    pub(super) fn all_done(self) -> String {
        match self.name().filter(|_| !self.widened) {
            Some(name) => format!("Every row in {name} has a category"),
            None => "Every row has a category".to_owned(),
        }
    }
}

#[derive(Debug)]
pub(super) struct Reading {
    pub(super) revision: Revision,
    pub(super) items: Vec<Item>,
    pub(super) unread: usize,
    pub(super) earlier: usize,
    pub(super) later: usize,
    pub(super) last_import: Option<SharedString>,
    pub(super) categories: Vec<StoredCategory>,
    pub(super) accounts: Vec<(AccountId, SharedString)>,
}

struct Names {
    accounts: HashMap<AccountId, SharedString>,
    categories: HashMap<CategoryId, SharedString>,
    this_year: Option<u16>,
}

impl Names {
    fn date(&self, date: Date) -> SharedString {
        date_label(date, self.this_year.unwrap_or(date.year())).into()
    }

    fn account(&self, id: AccountId) -> SharedString {
        self.accounts.get(&id).cloned().unwrap_or_default()
    }

    fn row(&self, stored: &StoredTransaction) -> Row {
        let transaction = &stored.transaction;
        Row {
            id: stored.id,
            posted: transaction.posted,
            held_in: stored.account,
            date: self.date(transaction.posted),
            description: description(transaction),
            account: self.account(stored.account),
            amount: money::format(transaction.amount).into(),
            direction: Direction::of(transaction.amount.minor()),
        }
    }

    fn pair(&self, suggested: &SuggestedTransfer, period: Option<Period>) -> Pair {
        let SuggestedTransfer {
            money_out,
            money_in,
        } = suggested;
        let (left, arrived) = (money_out.transaction.posted, money_in.transaction.posted);
        let mut detail = format!(
            "{} to {}",
            self.account(money_out.account),
            self.account(money_in.account)
        );
        if arrived != left {
            detail.push_str(&format!(", arrived {}", self.date(arrived)));
        }
        let mut clears: Vec<_> = [money_out, money_in]
            .into_iter()
            .filter_map(|side| self.categories.get(&side.category?))
            .collect();
        clears.dedup();
        if let [first, rest @ ..] = &clears[..] {
            detail.push_str(&format!(" \u{b7} clears {first}"));
            for other in rest {
                detail.push_str(&format!(" and {other}"));
            }
        }
        let in_period =
            |day: Date| period.is_none_or(|period| period.first() <= day && day <= period.last());
        let mut if_dismissed: Vec<Row> = [money_out, money_in]
            .into_iter()
            .filter(|side| side.category.is_none() && side.transfer.is_none())
            .filter(|side| in_period(side.transaction.posted))
            .map(|side| self.row(side))
            .collect();
        if_dismissed.sort_by_key(|row| (row.posted, row.id));
        Pair {
            money_out: money_out.id,
            money_in: money_in.id,
            posted: left,
            date: self.date(left),
            description: description(&money_out.transaction),
            detail: detail.into(),
            amount: money::format_unsigned(money_out.transaction.amount).into(),
            if_dismissed,
        }
    }
}

impl Reading {
    pub(super) fn read(
        ledger: &Ledger,
        scope: Scope,
        most: usize,
    ) -> stacktite_ledger::Result<Self> {
        let this_year = current_month().year();
        let period = scope.asks_for();
        let (revision, review) = ledger.review(period, most)?;
        let (_, accounts) = ledger.list_accounts()?;
        let accounts: Vec<(AccountId, SharedString)> = accounts
            .into_iter()
            .map(|stored| (stored.id, stored.account.name().to_owned().into()))
            .collect();
        let (_, categories) = ledger.list_categories()?;
        let names = Names {
            accounts: accounts.iter().cloned().collect(),
            categories: categories
                .iter()
                .map(|stored| (stored.id, stored.category.name.as_str().to_owned().into()))
                .collect(),
            this_year: scope.has_years().then_some(this_year),
        };
        let items: Vec<Item> = review
            .oldest
            .iter()
            .map(|item| match item {
                ToReview::Uncategorised(stored) => Item::Row(names.row(stored)),
                ToReview::Transfer(suggested) => Item::Pair(names.pair(suggested, period)),
            })
            .collect();
        Ok(Reading {
            revision,
            unread: review.count.saturating_sub(items.len()),
            items,
            earlier: review.earlier,
            later: review.later,
            last_import: review
                .last_import
                .map(|on| date_label(on, this_year).into()),
            categories,
            accounts,
        })
    }
}

pub(super) fn nothing_left(last_import: Option<&SharedString>) -> String {
    let still = "You can still change any of them in the Ledger.";
    match last_import {
        Some(on) => format!("{still} Last import {on}."),
        None => still.to_owned(),
    }
}

pub(super) fn left_elsewhere(earlier: usize, later: usize) -> Option<String> {
    let where_else = match (earlier, later) {
        (0, 0) => return None,
        (_, 0) => "earlier months",
        (0, _) => "later months",
        _ => "other months",
    };
    let count = money::group(&(earlier + later).to_string());
    Some(format!("{count} more in {where_else}"))
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use stacktite_core::Month;

    use super::*;
    use crate::synthetic::{account_in, import_lines};

    fn month(iso: &str) -> Month {
        Month::from_iso(iso).unwrap()
    }

    fn range(first: &str, last: &str) -> MonthRange {
        MonthRange::between(month(first), month(last))
    }

    fn scope(period: Option<MonthRange>, widened: bool) -> Scope {
        Scope {
            period,
            covered: range("2025-11", "2026-12"),
            widened,
        }
    }

    fn texts(reading: &Reading) -> Vec<Vec<String>> {
        let of = |item: &Item| match item {
            Item::Row(row) => [&row.date, &row.description, &row.account, &row.amount]
                .map(ToString::to_string)
                .to_vec(),
            Item::Pair(pair) => [&pair.date, &pair.description, &pair.detail, &pair.amount]
                .map(ToString::to_string)
                .to_vec(),
        };
        reading.items.iter().map(of).collect()
    }

    #[test]
    fn a_row_and_a_pair_say_what_the_board_shows() {
        let ledger = Ledger::open_in_memory().unwrap();
        let current = account_in(&ledger, "Current", "GBP");
        let card = account_in(&ledger, "Card", "GBP");
        import_lines(
            &ledger,
            current,
            &[
                ("2026-11-02", -450, "TOWN HALL CAR PARK"),
                ("2026-11-14", -45_000, "CARD PAYMENT"),
                ("2026-11-20", -20_000, "TOP-UP"),
            ],
        );
        import_lines(
            &ledger,
            card,
            &[
                ("2026-11-16", 45_000, "THANK YOU"),
                ("2026-11-20", 20_000, "TOP-UP"),
            ],
        );
        let (_, categories) = ledger.list_categories().unwrap();
        let bills = categories[0].id;
        let suggested = ledger.suggested_transfers().unwrap().1;
        let top_up = &suggested[0];
        for side in [&top_up.money_out, &top_up.money_in] {
            ledger.set_category(&[side.id], Some(bills)).unwrap();
        }

        let november = Some(range("2026-11", "2026-11"));
        let reading = Reading::read(&ledger, scope(november, false), 100).unwrap();
        assert_eq!(
            texts(&reading),
            [
                ["2 Nov", "TOWN HALL CAR PARK", "Current", "\u{2212}£4.50"],
                [
                    "14 Nov",
                    "CARD PAYMENT",
                    "Current to Card, arrived 16 Nov",
                    "£450.00"
                ],
                [
                    "20 Nov",
                    "TOP-UP",
                    "Current to Card \u{b7} clears Bills",
                    "£200.00"
                ],
            ]
        );
        let alone: Vec<usize> = reading
            .items
            .iter()
            .map(|item| match item {
                Item::Row(_) => 0,
                Item::Pair(pair) => pair.if_dismissed.len(),
            })
            .collect();
        assert_eq!(alone, [0, 2, 0]);
        assert_eq!(reading.unread, 0);

        let today = stacktite_ledger::today().unwrap();
        let imported = date_label(today, today.year());
        assert_eq!(
            nothing_left(reading.last_import.as_ref()),
            format!("You can still change any of them in the Ledger. Last import {imported}.")
        );
        assert_eq!(
            nothing_left(None),
            "You can still change any of them in the Ledger."
        );

        let one = Reading::read(&ledger, scope(november, false), 1).unwrap();
        assert_eq!((one.items.len(), one.unread), (1, 2));
    }

    #[test]
    fn a_side_outside_the_period_does_not_come_back_as_a_row_of_it() {
        let ledger = Ledger::open_in_memory().unwrap();
        let current = account_in(&ledger, "Current", "GBP");
        let card = account_in(&ledger, "Card", "GBP");
        import_lines(&ledger, current, &[("2026-10-31", -100, "PAY")]);
        import_lines(&ledger, card, &[("2026-11-02", 100, "PAID")]);
        let november = Some(range("2026-11", "2026-11"));
        let reading = Reading::read(&ledger, scope(november, false), 100).unwrap();
        let Item::Pair(pair) = &reading.items[0] else {
            panic!("not a pair");
        };
        let back: Vec<_> = pair
            .if_dismissed
            .iter()
            .map(|row| &*row.description)
            .collect();
        assert_eq!(back, ["PAID"]);
    }

    #[test]
    fn amounts_in_yen_and_dinar_keep_their_decimal_places() {
        let ledger = Ledger::open_in_memory().unwrap();
        let tokyo = account_in(&ledger, "Tokyo", "JPY");
        let kuwait = account_in(&ledger, "Kuwait", "KWD");
        import_lines(&ledger, tokyo, &[("2026-11-01", -1_000, "A")]);
        import_lines(&ledger, kuwait, &[("2026-11-02", 1_234, "B")]);
        let reading = Reading::read(&ledger, scope(None, false), 100).unwrap();
        let amounts: Vec<_> = texts(&reading)
            .into_iter()
            .map(|row| row[3].clone())
            .collect();
        assert_eq!(amounts, ["\u{2212}¥1,000", "KWD 1.234"]);
    }

    #[test]
    fn dates_carry_a_year_only_when_the_list_spans_two() {
        let one_year = scope(Some(range("2025-11", "2025-12")), false);
        assert!(!one_year.has_years());
        assert!(scope(Some(range("2025-12", "2026-01")), false).has_years());
        assert!(scope(Some(range("2025-11", "2025-12")), true).has_years());
    }

    #[test]
    fn every_month_is_asked_for_without_a_period() {
        let november = Some(range("2026-11", "2026-11"));
        assert_eq!(
            scope(november, false).asks_for(),
            Some(Period::from(range("2026-11", "2026-11")))
        );
        assert_eq!(scope(november, true).asks_for(), None);
        assert_eq!(scope(None, false).asks_for(), None);
        assert_eq!(scope(november, true).title(), "Review every month");
        assert_eq!(scope(None, false).all_done(), "Every row has a category");
    }

    #[test]
    fn the_line_at_the_end_says_which_months_hold_the_rest() {
        assert_eq!(left_elsewhere(0, 0), None);
        let line = |earlier, later| left_elsewhere(earlier, later).unwrap();
        assert_eq!(line(1_038, 0), "1,038 more in earlier months");
        assert_eq!(line(0, 2), "2 more in later months");
        assert_eq!(line(3, 2), "5 more in other months");
    }
}
