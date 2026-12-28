use std::fmt;

use crate::Date;

const MONTHS_IN_A_YEAR: i32 = 12;

#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Month {
    year: u16,
    month: u8,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum MonthError {
    #[error("{0:?} is not a month in the form YYYY-MM")]
    Malformed(String),
    #[error("{year:04}-{month:02} is not a month in the years 1 to 9999")]
    NoSuchMonth { year: u16, month: u8 },
}

impl Month {
    pub const MIN: Month = Month { year: 1, month: 1 };

    pub const MAX: Month = Month {
        year: 9999,
        month: 12,
    };

    pub fn new(year: u16, month: u8) -> Result<Self, MonthError> {
        if (1..=9999).contains(&year) && (1..=12).contains(&month) {
            Ok(Month { year, month })
        } else {
            Err(MonthError::NoSuchMonth { year, month })
        }
    }

    pub fn from_iso(input: &str) -> Result<Self, MonthError> {
        let malformed = || MonthError::Malformed(input.to_owned());
        let (year, month) = input.split_once('-').ok_or_else(malformed)?;
        let digits = |text: &str, length| {
            text.len() == length && text.bytes().all(|byte| byte.is_ascii_digit())
        };
        if !digits(year, 4) || !digits(month, 2) {
            return Err(malformed());
        }
        let year = year.parse().map_err(|_| malformed())?;
        let month = month.parse().map_err(|_| malformed())?;
        Self::new(year, month)
    }

    pub fn year(self) -> u16 {
        self.year
    }

    pub fn number(self) -> u8 {
        self.month
    }

    pub fn first_day(self) -> Date {
        Date::new(self.year, self.month, 1).expect("every month has a first day")
    }

    pub fn last_day(self) -> Date {
        (28..=31)
            .rev()
            .find_map(|day| Date::new(self.year, self.month, day).ok())
            .expect("every month has a 28th")
    }

    pub fn day_or_last(self, day: u8) -> Date {
        Date::new(self.year, self.month, day.max(1)).unwrap_or_else(|_| self.last_day())
    }

    pub fn plus(self, months: i32) -> Option<Self> {
        let index = self.index().checked_add(months)?;
        let year = u16::try_from(index.div_euclid(MONTHS_IN_A_YEAR)).ok()?;
        let month = u8::try_from(index.rem_euclid(MONTHS_IN_A_YEAR) + 1).ok()?;
        Self::new(year, month).ok()
    }

    pub fn months_until(self, later: Self) -> i32 {
        later.index() - self.index()
    }

    fn index(self) -> i32 {
        i32::from(self.year) * MONTHS_IN_A_YEAR + i32::from(self.month) - 1
    }
}

impl From<Date> for Month {
    fn from(date: Date) -> Self {
        Month {
            year: date.year(),
            month: date.month(),
        }
    }
}

impl fmt::Display for Month {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:04}-{:02}", self.year, self.month)
    }
}

impl fmt::Debug for Month {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Month({self})")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct MonthRange {
    first: Month,
    last: Month,
}

impl MonthRange {
    pub fn between(one: Month, other: Month) -> Self {
        MonthRange {
            first: one.min(other),
            last: one.max(other),
        }
    }

    pub fn one(month: Month) -> Self {
        Self::between(month, month)
    }

    pub fn first(self) -> Month {
        self.first
    }

    pub fn last(self) -> Month {
        self.last
    }

    pub fn months(self) -> i32 {
        self.first.months_until(self.last) + 1
    }

    pub fn contains(self, month: Month) -> bool {
        self.first <= month && month <= self.last
    }

    pub fn iter(self) -> impl Iterator<Item = Month> {
        (0..self.months()).filter_map(move |months| self.first.plus(months))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn month(iso: &str) -> Month {
        Month::from_iso(iso).unwrap()
    }

    #[test]
    fn a_day_the_month_does_not_have_becomes_its_last() {
        let february = Month::new(2026, 2).unwrap();
        for (day, expected) in [(0, 1), (1, 1), (28, 28), (29, 28), (31, 28), (255, 28)] {
            assert_eq!(february.day_or_last(day).day(), expected, "{day}");
        }
        assert_eq!(Month::new(2024, 2).unwrap().day_or_last(31).day(), 29);
        assert_eq!(Month::MAX.day_or_last(31), Date::MAX);
    }

    #[test]
    fn reads_back_the_text_it_shows() {
        for iso in ["0001-01", "0999-03", "2026-12", "9999-12"] {
            assert_eq!(month(iso).to_string(), iso);
        }
    }

    #[test]
    fn refuses_text_that_is_not_a_month() {
        for text in [
            "",
            "2026",
            "2026-1",
            "26-01",
            "2026-001",
            "2026-01-01",
            "2026/01",
            "+026-01",
            "2026-+1",
            "٢٠٢٦-01",
        ] {
            assert_eq!(
                Month::from_iso(text),
                Err(MonthError::Malformed(text.to_owned()))
            );
        }
        for (text, year, month) in [
            ("2026-13", 2026, 13),
            ("2026-00", 2026, 0),
            ("0000-01", 0, 1),
        ] {
            assert_eq!(
                Month::from_iso(text),
                Err(MonthError::NoSuchMonth { year, month })
            );
        }
    }

    #[test]
    fn ends_on_its_last_day_in_every_kind_of_year() {
        for (iso, last) in [
            ("2026-01", "2026-01-31"),
            ("2026-02", "2026-02-28"),
            ("2024-02", "2024-02-29"),
            ("1900-02", "1900-02-28"),
            ("2000-02", "2000-02-29"),
            ("2026-04", "2026-04-30"),
            ("9999-12", "9999-12-31"),
        ] {
            assert_eq!(month(iso).last_day().to_string(), last);
            assert_eq!(month(iso).first_day().to_string(), format!("{iso}-01"));
            assert_eq!(Month::from(month(iso).last_day()), month(iso));
        }
    }

    #[test]
    fn steps_over_the_end_of_a_year_and_stops_at_the_ends_of_the_calendar() {
        assert_eq!(month("2026-11").plus(3), Some(month("2027-02")));
        assert_eq!(month("2026-02").plus(-3), Some(month("2025-11")));
        assert_eq!(month("2026-02").plus(0), Some(month("2026-02")));
        assert_eq!(Month::MAX.plus(1), None);
        assert_eq!(Month::MIN.plus(-1), None);
        assert_eq!(Month::MIN.plus(i32::MIN), None);
        assert_eq!(Month::MAX.plus(i32::MAX), None);
        assert_eq!(month("2025-11").months_until(month("2026-02")), 3);
        assert_eq!(month("2026-02").months_until(month("2025-11")), -3);
    }

    #[test]
    fn a_range_runs_from_the_earlier_month_whichever_is_given_first() {
        let range = MonthRange::between(month("2026-02"), month("2025-11"));
        assert_eq!(
            range,
            MonthRange::between(month("2025-11"), month("2026-02"))
        );
        assert_eq!(
            (range.first(), range.last()),
            (month("2025-11"), month("2026-02"))
        );
        assert_eq!(range.months(), 4);
        let listed: Vec<_> = range.iter().map(|month| month.to_string()).collect();
        assert_eq!(listed, ["2025-11", "2025-12", "2026-01", "2026-02"]);
        assert!(range.contains(month("2026-01")));
        assert!(!range.contains(month("2026-03")));
        assert_eq!(MonthRange::one(month("2026-01")).months(), 1);
    }
}
