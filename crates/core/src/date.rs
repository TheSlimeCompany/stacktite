use std::fmt;

const DAYS_IN_A_WEEK: i32 = 7;

const SATURDAY: i32 = 5;

#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Date {
    year: u16,
    month: u8,
    day: u8,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum DateError {
    #[error("{0:?} is not a date in the form YYYY-MM-DD")]
    Malformed(String),
    #[error("year {0} is outside the supported range 1 to 9999")]
    YearOutOfRange(u16),
    #[error("{year:04}-{month:02}-{day:02} is not a day in the calendar")]
    NoSuchDay { year: u16, month: u8, day: u8 },
}

impl Date {
    pub const MIN: Date = Date {
        year: 1,
        month: 1,
        day: 1,
    };

    pub const MAX: Date = Date {
        year: 9999,
        month: 12,
        day: 31,
    };

    pub fn new(year: u16, month: u8, day: u8) -> Result<Self, DateError> {
        if !(1..=9999).contains(&year) {
            return Err(DateError::YearOutOfRange(year));
        }
        if !(1..=12).contains(&month) || day == 0 || day > days_in_month(year, month) {
            return Err(DateError::NoSuchDay { year, month, day });
        }
        Ok(Self { year, month, day })
    }

    pub fn from_iso(input: &str) -> Result<Self, DateError> {
        let malformed = || DateError::Malformed(input.to_owned());
        let [y1, y2, y3, y4, b'-', m1, m2, b'-', d1, d2] = *input.as_bytes() else {
            return Err(malformed());
        };
        let number = |digits: &[u8]| {
            digits.iter().try_fold(0u16, |acc, &b| {
                b.is_ascii_digit().then(|| acc * 10 + u16::from(b - b'0'))
            })
        };
        let (Some(year), Some(month), Some(day)) = (
            number(&[y1, y2, y3, y4]),
            number(&[m1, m2]),
            number(&[d1, d2]),
        ) else {
            return Err(malformed());
        };
        Self::new(year, month as u8, day as u8)
    }

    pub fn to_iso_string(&self) -> String {
        self.to_string()
    }

    pub fn year(&self) -> u16 {
        self.year
    }

    pub fn month(&self) -> u8 {
        self.month
    }

    pub fn day(&self) -> u8 {
        self.day
    }

    pub fn plus_days(self, days: i32) -> Option<Self> {
        let number = self.day_number().checked_add(days)?;
        if !(0..=Self::MAX.day_number()).contains(&number) {
            return None;
        }
        let mut year = u16::try_from(number / 366 + 1).ok()?;
        while days_before_year(year + 1) <= number {
            year += 1;
        }
        let mut left = number - days_before_year(year);
        let mut month = 1;
        while left >= i32::from(days_in_month(year, month)) {
            left -= i32::from(days_in_month(year, month));
            month += 1;
        }
        let day = u8::try_from(left + 1).ok()?;
        Self::new(year, month, day).ok()
    }

    pub fn days_until(self, later: Self) -> i32 {
        later.day_number() - self.day_number()
    }

    pub fn is_weekend(self) -> bool {
        self.day_number() % DAYS_IN_A_WEEK >= SATURDAY
    }

    fn day_number(self) -> i32 {
        let months: i32 = (1..self.month)
            .map(|month| i32::from(days_in_month(self.year, month)))
            .sum();
        days_before_year(self.year) + months + i32::from(self.day) - 1
    }
}

impl fmt::Display for Date {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }
}

impl fmt::Debug for Date {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Date({self})")
    }
}

fn is_leap_year(year: u16) -> bool {
    year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400))
}

fn days_before_year(year: u16) -> i32 {
    let years = i32::from(year) - 1;
    years * 365 + years / 4 - years / 100 + years / 400
}

fn days_in_month(year: u16, month: u8) -> u8 {
    match month {
        2 if is_leap_year(year) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date(year: u16, month: u8, day: u8) -> Date {
        Date::new(year, month, day).unwrap()
    }

    #[test]
    fn builds_a_date_from_its_parts() {
        let d = date(2026, 12, 12);
        assert_eq!((d.year(), d.month(), d.day()), (2026, 12, 12));
    }

    #[test]
    fn renders_the_canonical_form_with_zero_padding() {
        let cases = [
            (date(2026, 12, 12), "2026-12-12"),
            (date(2026, 1, 5), "2026-01-05"),
            (date(999, 3, 9), "0999-03-09"),
            (Date::MIN, "0001-01-01"),
            (Date::MAX, "9999-12-31"),
        ];
        for (d, text) in cases {
            assert_eq!(d.to_iso_string(), text);
            assert_eq!(d.to_string(), text);
        }
    }

    #[test]
    fn debug_shows_the_canonical_form() {
        assert_eq!(format!("{:?}", date(2026, 2, 3)), "Date(2026-02-03)");
    }

    #[test]
    fn parses_the_canonical_form() {
        assert_eq!(Date::from_iso("2026-12-12"), Ok(date(2026, 12, 12)));
        assert_eq!(Date::from_iso("0001-01-01"), Ok(Date::MIN));
        assert_eq!(Date::from_iso("9999-12-31"), Ok(Date::MAX));
    }

    #[test]
    fn round_trips_through_the_canonical_form() {
        let samples = [
            Date::MIN,
            Date::MAX,
            date(2024, 2, 29),
            date(2000, 2, 29),
            date(2026, 12, 31),
            date(1970, 1, 1),
            date(42, 7, 4),
        ];
        for d in samples {
            assert_eq!(Date::from_iso(&d.to_iso_string()), Ok(d));
        }
    }

    #[test]
    fn round_trips_every_day_of_a_leap_year_and_a_common_year() {
        for year in [2024, 2026] {
            for month in 1..=12 {
                for day in 1..=days_in_month(year, month) {
                    let d = date(year, month, day);
                    assert_eq!(Date::from_iso(&d.to_iso_string()), Ok(d));
                }
            }
        }
    }

    #[test]
    fn refuses_the_thirtieth_of_february() {
        assert_eq!(
            Date::from_iso("2026-02-30"),
            Err(DateError::NoSuchDay {
                year: 2026,
                month: 2,
                day: 30
            })
        );
    }

    #[test]
    fn refuses_days_that_do_not_exist() {
        for (year, month, day) in [
            (2026, 0, 1),
            (2026, 13, 1),
            (2026, 1, 0),
            (2026, 1, 32),
            (2026, 4, 31),
            (2026, 6, 31),
            (2026, 9, 31),
            (2026, 11, 31),
            (2026, 2, 29),
            (2026, 255, 255),
        ] {
            assert_eq!(
                Date::new(year, month, day),
                Err(DateError::NoSuchDay { year, month, day }),
                "{year}-{month}-{day}"
            );
        }
        for text in [
            "2026-00-01",
            "2026-13-01",
            "2026-01-00",
            "2026-04-31",
            "2026-99-99",
        ] {
            assert!(
                matches!(Date::from_iso(text), Err(DateError::NoSuchDay { .. })),
                "{text}"
            );
        }
    }

    #[test]
    fn follows_the_gregorian_leap_year_rules() {
        assert!(Date::new(2024, 2, 29).is_ok(), "divisible by 4");
        assert!(Date::new(2000, 2, 29).is_ok(), "century divisible by 400");
        assert!(Date::new(2023, 2, 29).is_err(), "not divisible by 4");
        assert!(
            Date::new(2100, 2, 29).is_err(),
            "century not divisible by 400"
        );
        assert!(
            Date::new(1900, 2, 29).is_err(),
            "century not divisible by 400"
        );
        assert_eq!(Date::from_iso("2024-02-29"), Ok(date(2024, 2, 29)));
        assert!(Date::from_iso("2100-02-29").is_err());
    }

    #[test]
    fn refuses_years_outside_the_supported_range() {
        assert_eq!(Date::new(0, 1, 1), Err(DateError::YearOutOfRange(0)));
        assert_eq!(
            Date::new(10000, 1, 1),
            Err(DateError::YearOutOfRange(10000))
        );
        assert_eq!(
            Date::from_iso("0000-01-01"),
            Err(DateError::YearOutOfRange(0))
        );
    }

    #[test]
    fn refuses_text_that_is_not_the_canonical_form() {
        for bad in [
            "",
            "2026",
            "2026-12",
            "2026-1-5",
            "2026-01-5",
            "26-01-05",
            "20260105",
            "2026/01/05",
            "2026.01.05",
            "05-01-2026",
            "05/01/2026",
            " 2026-01-05",
            "2026-01-05 ",
            "2026-01-05\n",
            "2026-01-05T00:00",
            "2026-01-05Z",
            "+2026-01-05",
            "-2026-01-05",
            "12026-01-05",
            "2026-+1-05",
            "2026--1-05",
            "2O26-01-05",
            "٢٠٢٦-٠١-٠٥",
            "2026-01-٠٥",
        ] {
            assert_eq!(
                Date::from_iso(bad),
                Err(DateError::Malformed(bad.to_owned())),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn counting_on_a_day_at_a_time_visits_every_day_in_order() {
        for (from, to) in [
            (date(1899, 12, 25), date(1904, 3, 2)),
            (date(1999, 12, 25), date(2004, 3, 2)),
            (Date::MIN, date(5, 1, 1)),
            (date(9996, 1, 1), Date::MAX),
        ] {
            let mut day = from;
            let mut counted = 0;
            while day < to {
                let next = day.plus_days(1).unwrap();
                let follows = Date::new(day.year, day.month, day.day + 1)
                    .or_else(|_| Date::new(day.year, day.month + 1, 1))
                    .or_else(|_| Date::new(day.year + 1, 1, 1))
                    .unwrap();
                assert_eq!(next, follows);
                assert_eq!(next.plus_days(-1), Some(day));
                counted += 1;
                assert_eq!(from.plus_days(counted), Some(next));
                assert_eq!(from.days_until(next), counted);
                assert_eq!(next.days_until(from), -counted);
                day = next;
            }
            assert_eq!(day, to);
        }
    }

    #[test]
    fn counting_past_either_end_of_the_calendar_gives_no_day() {
        assert_eq!(Date::MIN.plus_days(-1), None);
        assert_eq!(Date::MAX.plus_days(1), None);
        assert_eq!(Date::MIN.plus_days(i32::MIN), None);
        assert_eq!(Date::MAX.plus_days(i32::MAX), None);
        let whole = Date::MIN.days_until(Date::MAX);
        assert_eq!(Date::MIN.plus_days(whole), Some(Date::MAX));
        assert_eq!(Date::MAX.plus_days(-whole), Some(Date::MIN));
    }

    #[test]
    fn saturdays_and_sundays_are_the_weekend() {
        let friday = date(2026, 12, 11);
        let weekend: Vec<bool> = (0..9)
            .map(|days| friday.plus_days(days).unwrap().is_weekend())
            .collect();
        assert_eq!(
            weekend,
            [false, true, true, false, false, false, false, false, true]
        );
        assert!(date(2000, 1, 1).is_weekend());
        assert!(!date(2024, 2, 29).is_weekend());
    }

    #[test]
    fn orders_dates_chronologically() {
        let ordered = [
            Date::MIN,
            date(999, 12, 31),
            date(2025, 12, 31),
            date(2026, 1, 1),
            date(2026, 1, 2),
            date(2026, 2, 1),
            date(2026, 10, 1),
            date(2026, 12, 12),
            Date::MAX,
        ];
        assert!(ordered.windows(2).all(|w| w[0] < w[1]));
    }

    #[test]
    fn canonical_text_sorts_in_the_same_order_as_dates() {
        let mut dates = vec![
            date(2026, 12, 12),
            date(999, 12, 31),
            date(2026, 2, 1),
            date(2026, 10, 1),
            Date::MAX,
            date(2026, 1, 2),
            date(10, 1, 1),
            date(2025, 12, 31),
            Date::MIN,
            date(2026, 1, 10),
        ];
        let mut texts: Vec<String> = dates.iter().map(Date::to_iso_string).collect();
        dates.sort();
        texts.sort();
        let sorted_dates_as_text: Vec<String> = dates.iter().map(Date::to_iso_string).collect();
        assert_eq!(texts, sorted_dates_as_text);
    }
}
