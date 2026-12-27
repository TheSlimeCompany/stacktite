use gpui::{FontWeight, Rgba, SharedString};
use stacktite_core::{CategoryKind, Currency, Money, Month, MonthRange};
use stacktite_ledger::{
    CategoryFilter, CurrencySpending, Figure, Flow, Ledger, StoredCategory, TransactionFilter,
    TransactionTotals,
};

use crate::money;
use crate::theme;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Tone {
    Key,
    Plain,
    Quiet,
    Attention,
}

impl Tone {
    pub(super) fn weight(self) -> FontWeight {
        match self {
            Tone::Key | Tone::Attention => theme::FONT_WEIGHT_MEDIUM,
            Tone::Plain | Tone::Quiet => theme::FONT_WEIGHT_REGULAR,
        }
    }

    pub(super) fn colour(self) -> Rgba {
        match self {
            Tone::Key | Tone::Plain => theme::COLOR_INK,
            Tone::Quiet => theme::COLOR_INK_2,
            Tone::Attention => theme::COLOR_ATTENTION,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Shown {
    pub(super) label: SharedString,
    pub(super) value: SharedString,
    pub(super) tone: Tone,
}

impl Shown {
    pub(super) fn new(
        label: impl Into<SharedString>,
        value: impl Into<SharedString>,
        tone: Tone,
    ) -> Self {
        Shown {
            label: label.into(),
            value: value.into(),
            tone,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Matched {
    pub(super) rows: usize,
    pub(super) totals: Vec<SharedString>,
}

impl Matched {
    pub(super) fn new(totals: &TransactionTotals) -> Self {
        Matched {
            rows: totals.transactions,
            totals: totals
                .totals
                .iter()
                .map(|total| money::format_figure(total.total).into())
                .collect(),
        }
    }

    pub(super) fn count(&self) -> String {
        let rows = money::group(&self.rows.to_string());
        if self.rows == 1 {
            format!("{rows} row")
        } else {
            format!("{rows} rows")
        }
    }

    pub(super) fn count_and_totals(&self) -> String {
        let mut line = self.count();
        for total in &self.totals {
            line.push_str(" \u{b7} ");
            line.push_str(total);
        }
        line
    }
}

pub(super) fn for_category(
    ledger: &Ledger,
    filter: &TransactionFilter,
    categories: &[StoredCategory],
    totals: &TransactionTotals,
    now: Month,
) -> stacktite_ledger::Result<Vec<Shown>> {
    let stored = match filter.category {
        Some(CategoryFilter::In(id)) => categories.iter().find(|stored| stored.id == id),
        Some(CategoryFilter::Uncategorised) | None => None,
    };
    let mut shown = Vec::new();
    if let Some(period) = filter.period {
        let (_, report) = ledger.spending(period)?;
        let months = MonthRange::between(Month::from(period.first()), Month::from(period.last()));
        let wanted: Vec<_> = report
            .currencies
            .iter()
            .filter(|held| filter.currency.is_none_or(|only| only == held.currency))
            .collect();
        for held in &wanted {
            let total = total_in(totals, held.currency);
            let target = stored
                .and_then(|stored| stored.target)
                .filter(|target| target.amount().currency() == held.currency);
            if total.is_some() || target.is_some() || wanted.len() == 1 {
                let total =
                    total.unwrap_or_else(|| Figure::Exact(Money::from_minor(0, held.currency)));
                match stored {
                    Some(stored) if stored.kind == CategoryKind::Spending => {
                        shown.extend(spending(stored, total, held, months, now));
                    }
                    Some(_) => shown.push(Shown::new(
                        "Received",
                        money::format_figure(total),
                        Tone::Key,
                    )),
                    None => shown.push(uncategorised(filter, total)),
                }
            }
        }
    }
    let rows = money::group(&totals.transactions.to_string());
    shown.push(Shown::new("Rows", rows, Tone::Quiet));
    Ok(shown)
}

fn total_in(totals: &TransactionTotals, currency: Currency) -> Option<Figure> {
    totals
        .totals
        .iter()
        .map(|total| total.total)
        .find(|total| total.currency() == currency)
}

fn uncategorised(filter: &TransactionFilter, total: Figure) -> Shown {
    if filter.flow == Some(Flow::WentOut) {
        Shown::new("Spent", money::format_figure(taken(total)), Tone::Key)
    } else {
        Shown::new("Total", money::format_figure(total), Tone::Key)
    }
}

fn spending(
    stored: &StoredCategory,
    total: Figure,
    held: &CurrencySpending,
    months: MonthRange,
    now: Month,
) -> Vec<Shown> {
    let spent = taken(total);
    let mut shown = vec![Shown::new("Spent", money::format_figure(spent), Tone::Key)];
    let target = stored
        .target
        .map(|target| target.amount())
        .filter(|target| target.currency() == held.currency);
    if let (Some(target), Figure::Exact(spent)) = (target, spent) {
        shown.extend(against_target(target, spent, months, now));
    }
    let usual = held
        .categories
        .iter()
        .find(|category| category.stored.id == stored.id)
        .and_then(|category| category.spent.usual);
    if let Some(usual) = usual {
        let usual = money::format_figure(taken(usual));
        shown.push(Shown::new("Usual month", usual, Tone::Quiet));
    }
    shown
}

fn against_target(monthly: Money, spent: Money, months: MonthRange, now: Month) -> Option<Shown> {
    let currency = monthly.currency();
    let target = monthly.minor().checked_mul(i64::from(months.months()))?;
    let left = target.checked_sub(spent.minor())?;
    let amount = short(Money::from_minor(left.checked_abs()?, currency));
    let (words, tone) = if left < 0 {
        (format!("{amount} over"), Tone::Attention)
    } else if left == 0 {
        ("On target".to_owned(), Tone::Quiet)
    } else if months.last() >= now {
        (format!("{amount} left"), Tone::Quiet)
    } else {
        (format!("{amount} under"), Tone::Quiet)
    };
    let label = format!("Target {}", whole(Money::from_minor(target, currency)));
    Some(Shown::new(label, words, tone))
}

fn taken(total: Figure) -> Figure {
    match total {
        Figure::Exact(money) => money
            .minor()
            .checked_neg()
            .map_or(Figure::TooLarge(money.currency()), |minor| {
                Figure::Exact(Money::from_minor(minor, money.currency()))
            }),
        Figure::TooLarge(_) => total,
    }
}

fn unit(currency: Currency) -> i64 {
    10_i64.pow(currency.minor_exponent().into())
}

fn short(money: Money) -> String {
    let unit = unit(money.currency());
    if money.minor() < unit {
        return money::format(money);
    }
    let units = money.minor() / unit + i64::from(money.minor() % unit * 2 >= unit);
    match units.checked_mul(unit) {
        Some(minor) => whole(Money::from_minor(minor, money.currency())),
        None => money::format(money),
    }
}

fn whole(money: Money) -> String {
    let text = money::format(money);
    if money.minor() % unit(money.currency()) == 0 {
        match text.split_once('.') {
            Some((whole, _)) => whole.to_owned(),
            None => text,
        }
    } else {
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn money(minor: i64, code: &str) -> Money {
        Money::from_minor(minor, Currency::new(code).unwrap())
    }

    fn month(iso: &str) -> Month {
        Month::from_iso(iso).unwrap()
    }

    fn against(target: Money, spent: i64, first: &str, last: &str, now: &str) -> Shown {
        let months = MonthRange::between(month(first), month(last));
        let spent = Money::from_minor(spent, target.currency());
        against_target(target, spent, months, month(now)).unwrap()
    }

    fn in_november(target: Money, spent: i64, now: &str) -> Shown {
        against(target, spent, "2026-11", "2026-11", now)
    }

    #[test]
    fn a_target_says_what_is_left_until_its_month_has_ended() {
        let target = money(45_000, "GBP");
        let words = |spent, now| in_november(target, spent, now).value;
        assert_eq!(words(41_500, "2026-11"), "£35 left");
        assert_eq!(words(41_500, "2026-12"), "£35 under");
        assert_eq!(words(45_000, "2026-11"), "On target");
        assert_eq!(words(48_632, "2026-12"), "£36 over");
        assert_eq!(words(-1_000, "2026-11"), "£460 left");
    }

    #[test]
    fn only_going_over_a_target_needs_attention() {
        let target = money(45_000, "GBP");
        for (spent, tone) in [
            (44_999, Tone::Quiet),
            (45_000, Tone::Quiet),
            (45_001, Tone::Attention),
        ] {
            assert_eq!(in_november(target, spent, "2026-12").tone, tone);
        }
    }

    #[test]
    fn several_months_have_a_target_for_each() {
        let target = money(45_000, "GBP");
        let shown = against(target, 130_000, "2026-09", "2026-11", "2026-12");
        assert_eq!(shown.label, "Target £1,350");
        assert_eq!(shown.value, "£50 under");
    }

    #[test]
    fn amounts_beside_a_target_are_whole_until_that_would_say_nothing() {
        for (minor, code, text) in [
            (3_632, "GBP", "£36"),
            (3_650, "GBP", "£37"),
            (100, "GBP", "£1"),
            (99, "GBP", "£0.99"),
            (1, "GBP", "£0.01"),
            (123_456, "JPY", "¥123,456"),
            (1_499, "KWD", "KWD 1"),
            (999, "KWD", "KWD 0.999"),
        ] {
            assert_eq!(short(money(minor, code)), text);
        }
        assert_eq!(whole(money(45_000, "GBP")), "£450");
        assert_eq!(whole(money(45_050, "GBP")), "£450.50");
        assert_eq!(whole(money(500, "JPY")), "¥500");
        assert_eq!(short(money(i64::MAX, "GBP")), "£92,233,720,368,547,758");
    }

    #[test]
    fn money_out_reads_as_spent_and_a_refund_as_less_than_nothing() {
        let gbp = Currency::new("GBP").unwrap();
        let spent = |minor| money::format_figure(taken(Figure::Exact(money(minor, "GBP"))));
        assert_eq!(spent(-48_632), "£486.32");
        assert_eq!(spent(2_000), "\u{2212}£20.00");
        assert_eq!(
            taken(Figure::Exact(money(i64::MIN, "GBP"))),
            Figure::TooLarge(gbp)
        );
    }

    #[test]
    fn the_count_line_has_one_total_for_each_currency() {
        let matched = |rows, totals: &[&'static str]| Matched {
            rows,
            totals: totals.iter().copied().map(SharedString::from).collect(),
        };
        assert_eq!(matched(1, &[]).count(), "1 row");
        assert_eq!(matched(0, &[]).count_and_totals(), "0 rows");
        assert_eq!(
            matched(12_345, &["\u{2212}£291.84", "€3.00"]).count_and_totals(),
            "12,345 rows \u{b7} \u{2212}£291.84 \u{b7} €3.00"
        );
    }
}
