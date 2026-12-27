use stacktite_core::{Month, MonthRange};
use stacktite_ledger::{ChosenPeriod, LedgerPeriod};

use crate::places::ledger::MONTHS;

const MONTH_NAMES: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Back,
    Forward,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Months {
    covered: MonthRange,
    shown: MonthRange,
}

impl Months {
    pub fn new(period: LedgerPeriod) -> Option<Self> {
        let covered = period.covered?;
        let shown = match period.chosen {
            None => MonthRange::one(covered.last()),
            Some(ChosenPeriod::AllTime) => covered,
            Some(ChosenPeriod::Months(chosen)) => cut(chosen, covered),
        };
        Some(Months { covered, shown })
    }

    pub fn covered(self) -> MonthRange {
        self.covered
    }

    pub fn shown(self) -> MonthRange {
        self.shown
    }

    pub fn stepped(self, step: Step) -> Option<MonthRange> {
        let length = self.shown.months();
        let by = match step {
            Step::Back => -length.min(self.covered.first().months_until(self.shown.first())),
            Step::Forward => length.min(self.shown.last().months_until(self.covered.last())),
        };
        if by == 0 {
            return None;
        }
        let first = self.shown.first().plus(by)?;
        let last = self.shown.last().plus(by)?;
        Some(MonthRange::between(first, last))
    }
}

fn cut(chosen: MonthRange, covered: MonthRange) -> MonthRange {
    let nearest = |month: Month| month.clamp(covered.first(), covered.last());
    MonthRange::between(nearest(chosen.first()), nearest(chosen.last()))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shortcut {
    ThisMonth,
    LastThreeMonths,
    YearToDate,
    AllTime,
}

impl Shortcut {
    pub const ALL: [Shortcut; 4] = [
        Shortcut::ThisMonth,
        Shortcut::LastThreeMonths,
        Shortcut::YearToDate,
        Shortcut::AllTime,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Shortcut::ThisMonth => "This month",
            Shortcut::LastThreeMonths => "Last 3 months",
            Shortcut::YearToDate => "Year to date",
            Shortcut::AllTime => "All time",
        }
    }

    pub fn period(self, covered: MonthRange, today: Month) -> Option<ChosenPeriod> {
        match self {
            Shortcut::AllTime => Some(ChosenPeriod::AllTime),
            Shortcut::ThisMonth if !covered.contains(today) => None,
            _ => Some(ChosenPeriod::Months(self.months(covered, today))),
        }
    }

    pub fn detail(self, covered: MonthRange, today: Month) -> String {
        let months = self.months(covered, today);
        match self {
            Shortcut::AllTime => {
                let since = MonthRange::one(months.first());
                format!("Since {}", short_label(since, today))
            }
            _ => short_label(months, today),
        }
    }

    fn months(self, covered: MonthRange, today: Month) -> MonthRange {
        let newest = covered.last();
        let from = |first: Option<Month>| {
            let first = first.map_or(covered.first(), |first| first.max(covered.first()));
            MonthRange::between(first, newest)
        };
        match self {
            Shortcut::ThisMonth => MonthRange::one(today),
            Shortcut::LastThreeMonths => from(newest.plus(-2)),
            Shortcut::YearToDate => from(Month::new(newest.year(), 1).ok()),
            Shortcut::AllTime => covered,
        }
    }
}

pub fn short_name(month: Month) -> &'static str {
    MONTHS[usize::from(month.number() - 1)]
}

pub fn label(months: MonthRange) -> String {
    let (first, last) = (months.first(), months.last());
    if first == last {
        let name = MONTH_NAMES[usize::from(first.number() - 1)];
        format!("{name} {}", first.year())
    } else {
        short_label_with_year(months)
    }
}

pub fn name(months: MonthRange, today: Month) -> String {
    let (first, last) = (months.first(), months.last());
    if first == last && first.year() == today.year() {
        MONTH_NAMES[usize::from(first.number() - 1)].to_owned()
    } else {
        label(months)
    }
}

fn short_label(months: MonthRange, today: Month) -> String {
    if months.first().year() == today.year() && months.last().year() == today.year() {
        short_names(months)
    } else {
        short_label_with_year(months)
    }
}

fn short_label_with_year(months: MonthRange) -> String {
    let (first, last) = (months.first(), months.last());
    if first.year() == last.year() {
        format!("{} {}", short_names(months), last.year())
    } else {
        format!(
            "{} {} \u{2013} {} {}",
            short_name(first),
            first.year(),
            short_name(last),
            last.year()
        )
    }
}

fn short_names(months: MonthRange) -> String {
    let (first, last) = (months.first(), months.last());
    if first == last {
        short_name(first).to_owned()
    } else {
        format!("{} \u{2013} {}", short_name(first), short_name(last))
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn month(iso: &str) -> Month {
        Month::from_iso(iso).unwrap()
    }

    pub(crate) fn range(first: &str, last: &str) -> MonthRange {
        MonthRange::between(month(first), month(last))
    }

    pub(crate) fn chosen(first: &str, last: &str) -> Option<ChosenPeriod> {
        Some(ChosenPeriod::Months(range(first, last)))
    }

    pub(crate) fn months(covered: (&str, &str), chosen: Option<ChosenPeriod>) -> Months {
        let covered = Some(range(covered.0, covered.1));
        Months::new(LedgerPeriod { covered, chosen }).unwrap()
    }

    #[test]
    fn a_name_leaves_out_this_year_for_one_month_only() {
        let today = month("2026-12");
        assert_eq!(name(range("2026-11", "2026-11"), today), "November");
        assert_eq!(name(range("2025-11", "2025-11"), today), "November 2025");
        let three = name(range("2026-09", "2026-11"), today);
        assert_eq!(three, "Sep \u{2013} Nov 2026");
    }

    #[test]
    fn with_no_transactions_there_is_no_period_whatever_was_chosen() {
        for chosen in [
            None,
            Some(ChosenPeriod::AllTime),
            chosen("2026-01", "2026-02"),
        ] {
            let covered = None;
            assert_eq!(Months::new(LedgerPeriod { covered, chosen }), None);
        }
    }

    #[test]
    fn until_something_is_chosen_the_newest_month_is_shown() {
        for newest in ["2026-11", "2026-12"] {
            let shown = months(("2024-03", newest), None).shown();
            assert_eq!(shown, range(newest, newest));
        }
    }

    #[test]
    fn all_time_grows_with_the_months_covered() {
        for newest in ["2026-11", "2026-12"] {
            let shown = months(("2024-03", newest), Some(ChosenPeriod::AllTime)).shown();
            assert_eq!(shown, range("2024-03", newest));
        }
    }

    #[test]
    fn a_chosen_period_is_cut_to_the_months_covered() {
        let covered = ("2026-03", "2026-10");
        for (choice, shown) in [
            (chosen("2026-04", "2026-05"), range("2026-04", "2026-05")),
            (chosen("2026-01", "2026-05"), range("2026-03", "2026-05")),
            (chosen("2026-09", "2027-02"), range("2026-09", "2026-10")),
            (chosen("2025-01", "2025-06"), range("2026-03", "2026-03")),
            (chosen("2026-11", "2026-12"), range("2026-10", "2026-10")),
        ] {
            assert_eq!(months(covered, choice).shown(), shown, "{choice:?}");
        }
    }

    #[test]
    fn a_step_moves_a_range_by_its_length() {
        let covered = ("2024-03", "2026-12");
        let quarter = months(covered, chosen("2026-04", "2026-06"));
        assert_eq!(
            quarter.stepped(Step::Forward),
            Some(range("2026-07", "2026-09"))
        );
        assert_eq!(
            quarter.stepped(Step::Back),
            Some(range("2026-01", "2026-03"))
        );
        let january = months(covered, chosen("2026-01", "2026-01"));
        assert_eq!(
            january.stepped(Step::Back),
            Some(range("2025-12", "2025-12"))
        );
    }

    #[test]
    fn a_step_with_too_few_months_left_goes_as_far_as_it_can_and_keeps_its_length() {
        let covered = ("2024-03", "2026-12");
        let autumn = months(covered, chosen("2026-09", "2026-11"));
        assert_eq!(
            autumn.stepped(Step::Forward),
            Some(range("2026-10", "2026-12"))
        );
        let spring = months(covered, chosen("2024-04", "2024-07"));
        assert_eq!(
            spring.stepped(Step::Back),
            Some(range("2024-03", "2024-06"))
        );
    }

    #[test]
    fn no_step_leaves_the_months_covered() {
        let covered = ("2024-03", "2026-12");
        let newest = months(covered, chosen("2026-10", "2026-12"));
        assert_eq!(newest.stepped(Step::Forward), None);
        let oldest = months(covered, chosen("2024-03", "2024-03"));
        assert_eq!(oldest.stepped(Step::Back), None);
        let all = months(covered, Some(ChosenPeriod::AllTime));
        assert_eq!(all.stepped(Step::Back), None);
        assert_eq!(all.stepped(Step::Forward), None);
    }

    #[test]
    fn a_label_names_one_month_in_full_and_a_range_in_short() {
        for (months, text) in [
            (range("2026-11", "2026-11"), "November 2026"),
            (range("2026-09", "2026-11"), "Sep \u{2013} Nov 2026"),
            (range("2025-11", "2026-01"), "Nov 2025 \u{2013} Jan 2026"),
        ] {
            assert_eq!(label(months), text);
        }
    }

    #[test]
    fn shortcuts_end_at_the_newest_month_and_say_which_months_they_mean() {
        let covered = range("2024-03", "2026-12");
        let today = month("2026-12");
        let all = Some(ChosenPeriod::AllTime);
        for (shortcut, period, detail) in [
            (Shortcut::ThisMonth, chosen("2026-12", "2026-12"), "Dec"),
            (
                Shortcut::LastThreeMonths,
                chosen("2026-10", "2026-12"),
                "Oct \u{2013} Dec",
            ),
            (
                Shortcut::YearToDate,
                chosen("2026-01", "2026-12"),
                "Jan \u{2013} Dec",
            ),
            (Shortcut::AllTime, all, "Since Mar 2024"),
        ] {
            assert_eq!(shortcut.period(covered, today), period);
            assert_eq!(shortcut.detail(covered, today), detail);
        }
    }

    #[test]
    fn shortcuts_name_any_year_but_this_one() {
        let covered = range("2024-03", "2025-12");
        let today = month("2026-01");
        assert_eq!(
            Shortcut::ALL.map(|shortcut| shortcut.detail(covered, today)),
            [
                "Jan",
                "Oct \u{2013} Dec 2025",
                "Jan \u{2013} Dec 2025",
                "Since Mar 2024"
            ]
        );
        let across = range("2025-11", "2026-01");
        assert_eq!(
            Shortcut::LastThreeMonths.detail(across, today),
            "Nov 2025 \u{2013} Jan 2026"
        );
    }

    #[test]
    fn this_month_can_be_picked_only_when_the_transactions_reach_it() {
        let covered = range("2026-03", "2026-10");
        for (today, reached) in [("2026-10", true), ("2026-11", false), ("2026-02", false)] {
            let period = Shortcut::ThisMonth.period(covered, month(today));
            assert_eq!(period.is_some(), reached, "{today}");
        }
        let detail = Shortcut::ThisMonth.detail(covered, month("2026-11"));
        assert_eq!(detail, "Nov");
    }

    #[test]
    fn shortcuts_start_no_earlier_than_the_first_month_covered() {
        let covered = range("2026-11", "2026-12");
        let today = month("2026-12");
        for shortcut in [Shortcut::LastThreeMonths, Shortcut::YearToDate] {
            assert_eq!(
                shortcut.period(covered, today),
                chosen("2026-11", "2026-12")
            );
        }
        let one = range("0001-01", "0001-01");
        assert_eq!(
            Shortcut::LastThreeMonths.period(one, today),
            chosen("0001-01", "0001-01")
        );
    }
}
