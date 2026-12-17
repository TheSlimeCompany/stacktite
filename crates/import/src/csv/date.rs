use stacktite_core::{Date, DateOrder};

pub(super) fn parse_date(text: &str, order: DateOrder) -> Option<Date> {
    let text = text.trim();
    let mut parts: Vec<&str> = Vec::with_capacity(3);
    let mut rest = text;
    while parts.len() < 3 {
        if !parts.is_empty() {
            rest = rest.strip_prefix(['/', '-', '.', ' '])?;
        }
        let first = rest.chars().next()?;
        let end = if first.is_ascii_digit() {
            rest.find(|c: char| !c.is_ascii_digit())
        } else if first.is_ascii_alphabetic() {
            rest.find(|c: char| !c.is_ascii_alphabetic())
        } else {
            return None;
        }
        .unwrap_or(rest.len());
        parts.push(&rest[..end]);
        rest = &rest[end..];
    }
    if !rest.is_empty() && !is_time_of_day(rest) {
        return None;
    }

    let (day, month, year) = match order {
        DateOrder::DayMonthYear => (parts[0], parts[1], parts[2]),
        DateOrder::MonthDayYear => (parts[1], parts[0], parts[2]),
        DateOrder::YearMonthDay => (parts[2], parts[1], parts[0]),
    };
    let day = number(day, 1..=2)?;
    let month = month_number(month)?;
    let year = match year.len() {
        4 => number(year, 4..=4)?,
        2 => 2000 + number(year, 2..=2)?,
        _ => return None,
    };
    Date::new(year, u8::try_from(month).ok()?, u8::try_from(day).ok()?).ok()
}

fn is_time_of_day(rest: &str) -> bool {
    rest.strip_prefix([' ', 'T'])
        .is_some_and(|time| time.starts_with(|c: char| c.is_ascii_digit()) && time.contains(':'))
}

fn number(digits: &str, lengths: std::ops::RangeInclusive<usize>) -> Option<u16> {
    if !lengths.contains(&digits.len()) || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

fn month_number(part: &str) -> Option<u16> {
    if part.starts_with(|c: char| c.is_ascii_digit()) {
        return number(part, 1..=2);
    }
    const NAMES: [&str; 12] = [
        "january",
        "february",
        "march",
        "april",
        "may",
        "june",
        "july",
        "august",
        "september",
        "october",
        "november",
        "december",
    ];
    let lower = part.to_ascii_lowercase();
    if lower == "sept" {
        return Some(9);
    }
    NAMES
        .iter()
        .position(|name| lower == *name || (lower.len() == 3 && name.starts_with(&lower)))
        .and_then(|index| u16::try_from(index + 1).ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    use DateOrder::*;

    fn date(text: &str, order: DateOrder) -> Option<String> {
        parse_date(text, order).map(|d| d.to_iso_string())
    }

    #[test]
    fn reads_each_order() {
        assert_eq!(date("03/04/2026", DayMonthYear).unwrap(), "2026-04-03");
        assert_eq!(date("04/03/2026", MonthDayYear).unwrap(), "2026-04-03");
        assert_eq!(date("2026-04-03", YearMonthDay).unwrap(), "2026-04-03");
    }

    #[test]
    fn accepts_any_of_the_usual_separators_and_unpadded_parts() {
        for text in ["3/4/2026", "03-04-2026", "3.4.2026", "03 04 2026"] {
            assert_eq!(date(text, DayMonthYear).unwrap(), "2026-04-03", "{text}");
        }
    }

    #[test]
    fn reads_month_names_in_any_case() {
        assert_eq!(date("03 Apr 2026", DayMonthYear).unwrap(), "2026-04-03");
        assert_eq!(date("03-APR-2026", DayMonthYear).unwrap(), "2026-04-03");
        assert_eq!(date("3 april 2026", DayMonthYear).unwrap(), "2026-04-03");
        assert_eq!(date("Sept 30 2026", MonthDayYear).unwrap(), "2026-09-30");
        assert_eq!(date("2026-Dec-12", YearMonthDay).unwrap(), "2026-12-12");
        assert_eq!(date("03 Ap 2026", DayMonthYear), None);
        assert_eq!(date("03 Aprl 2026", DayMonthYear), None);
    }

    #[test]
    fn reads_a_two_digit_year_as_this_century() {
        assert_eq!(date("03/04/26", DayMonthYear).unwrap(), "2026-04-03");
        assert_eq!(date("03/04/99", DayMonthYear).unwrap(), "2099-04-03");
        assert_eq!(date("03/04/026", DayMonthYear), None);
    }

    #[test]
    fn ignores_a_time_of_day() {
        assert_eq!(
            date("2026-04-03T23:59:59Z", YearMonthDay).unwrap(),
            "2026-04-03"
        );
        assert_eq!(
            date("2026-04-03 23:59:59+01:00", YearMonthDay).unwrap(),
            "2026-04-03"
        );
        assert_eq!(
            date("03/04/2026 08:15", DayMonthYear).unwrap(),
            "2026-04-03"
        );
        assert_eq!(
            date("03 Oct 2026 08:15", DayMonthYear).unwrap(),
            "2026-10-03"
        );
    }

    #[test]
    fn refuses_trailing_text_that_is_not_a_time() {
        assert_eq!(date("03/04/2026 pending", DayMonthYear), None);
        assert_eq!(date("03/04/2026 note: 1", DayMonthYear), None);
        assert_eq!(date("03/04/20261", DayMonthYear), None);
        assert_eq!(date("03/04/2026/05", DayMonthYear), None);
    }

    #[test]
    fn refuses_days_that_do_not_exist_or_parts_in_the_wrong_order() {
        assert_eq!(date("30/02/2026", DayMonthYear), None);
        assert_eq!(date("13/25/2026", MonthDayYear), None);
        assert_eq!(date("2026-04-03", DayMonthYear), None);
        assert_eq!(date("29/02/2024", DayMonthYear).unwrap(), "2024-02-29");
    }

    #[test]
    fn refuses_text_that_is_not_a_date() {
        for text in [
            "",
            "Total",
            "03/04",
            "03//04/2026",
            "-03/04/2026",
            "٠٣/٠٤/٢٠٢٦",
        ] {
            assert_eq!(date(text, DayMonthYear), None, "{text:?}");
        }
    }

    #[test]
    fn trims_surrounding_whitespace() {
        assert_eq!(date("  03/04/2026 ", DayMonthYear).unwrap(), "2026-04-03");
    }
}
