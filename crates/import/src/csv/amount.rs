use stacktite_core::{Currency, DecimalSeparator, Money, ParseAmountError};

#[derive(Clone, Debug, thiserror::Error, PartialEq, Eq)]
pub enum AmountError {
    #[error("{0:?} is not an amount written with the mapped decimal separator")]
    Malformed(String),
    #[error(transparent)]
    Money(#[from] ParseAmountError),
}

const SYMBOLS: [char; 15] = [
    '£', '€', '$', '¥', '₹', '₩', '₽', '₺', '₪', '₱', '฿', '₦', '₴', '₫', '¢',
];

pub(super) fn parse_amount(
    text: &str,
    separator: DecimalSeparator,
    currency: Currency,
) -> Result<Money, AmountError> {
    let malformed = || AmountError::Malformed(text.to_owned());
    let mut rest = text.trim();
    let mut negative = false;
    let mut signed = false;

    if let Some(inner) = rest.strip_prefix('(').and_then(|r| r.strip_suffix(')')) {
        rest = inner.trim();
        negative = true;
        signed = true;
    }
    rest = take_sign(rest, leading_sign, &mut negative, &mut signed);
    rest = strip_currency_prefix(rest, currency).trim();
    rest = take_sign(rest, leading_sign, &mut negative, &mut signed);
    rest = take_sign(rest, trailing_sign, &mut negative, &mut signed);
    rest = strip_currency_suffix(rest, currency).trim();
    rest = take_sign(rest, trailing_sign, &mut negative, &mut signed);

    let (decimal, grouping): (char, &[char]) = match separator {
        DecimalSeparator::Point => ('.', &[',', '\'']),
        DecimalSeparator::Comma => (',', &['.', '\'']),
    };
    let (whole, fraction) = match rest.split_once(decimal) {
        Some((whole, fraction)) => (whole, Some(fraction)),
        None => (rest, None),
    };
    let whole = ungroup(whole, grouping).ok_or_else(malformed)?;
    let whole = match (whole.as_str(), fraction) {
        ("", Some(_)) => "0".to_owned(),
        _ => whole,
    };
    let mut plain = String::with_capacity(whole.len() + 4);
    if negative {
        plain.push('-');
    }
    plain.push_str(&whole);
    if let Some(fraction) = fraction {
        if fraction.is_empty() || !fraction.bytes().all(|b| b.is_ascii_digit()) {
            return Err(malformed());
        }
        plain.push('.');
        plain.push_str(fraction);
    }
    Money::from_decimal(&plain, currency).map_err(|error| match error {
        ParseAmountError::Malformed(_) => malformed(),
        other => AmountError::Money(other),
    })
}

fn take_sign<'a>(
    text: &'a str,
    find: fn(&'a str) -> Option<(bool, &'a str)>,
    negative: &mut bool,
    signed: &mut bool,
) -> &'a str {
    if *signed {
        return text;
    }
    match find(text) {
        Some((is_negative, rest)) => {
            *negative = is_negative;
            *signed = true;
            rest.trim()
        }
        None => text,
    }
}

fn leading_sign(text: &str) -> Option<(bool, &str)> {
    let first = text.chars().next()?;
    match first {
        '-' | '\u{2212}' => Some((true, &text[first.len_utf8()..])),
        '+' => Some((false, &text[1..])),
        _ => None,
    }
}

fn trailing_sign(text: &str) -> Option<(bool, &str)> {
    if let Some(before) = text.strip_suffix('-') {
        Some((true, before))
    } else {
        text.strip_suffix('+').map(|before| (false, before))
    }
}

fn strip_currency_prefix(text: &str, currency: Currency) -> &str {
    text.strip_prefix(SYMBOLS)
        .or_else(|| text.strip_prefix(currency.code()))
        .unwrap_or(text)
}

fn strip_currency_suffix(text: &str, currency: Currency) -> &str {
    text.strip_suffix(SYMBOLS)
        .or_else(|| text.strip_suffix(currency.code()))
        .unwrap_or(text)
}

fn ungroup(whole: &str, grouping: &[char]) -> Option<String> {
    let is_group_separator = |c: char| grouping.contains(&c) || c.is_whitespace();
    let mut separator = None;
    for c in whole.chars().filter(|&c| is_group_separator(c)) {
        let kind = if c.is_whitespace() { ' ' } else { c };
        if separator.is_some_and(|s| s != kind) {
            return None;
        }
        separator = Some(kind);
    }
    let groups: Vec<&str> = match separator {
        Some(_) => whole.split(is_group_separator).collect(),
        None => vec![whole],
    };
    let all_digits = |g: &str| g.bytes().all(|b| b.is_ascii_digit());
    let (first, others) = groups.split_first()?;
    if !all_digits(first) {
        return None;
    }
    if separator.is_some()
        && (!(1..=3).contains(&first.len())
            || others.iter().any(|g| g.len() != 3 || !all_digits(g)))
    {
        return None;
    }
    Some(groups.concat())
}

#[cfg(test)]
mod tests {
    use super::*;

    use DecimalSeparator::*;

    fn gbp() -> Currency {
        Currency::new("GBP").unwrap()
    }

    fn amount(text: &str, separator: DecimalSeparator) -> Option<String> {
        parse_amount(text, separator, gbp())
            .ok()
            .map(|m| m.to_decimal_string())
    }

    fn amount_in(text: &str, code: &str) -> Option<String> {
        parse_amount(text, Point, Currency::new(code).unwrap())
            .ok()
            .map(|m| m.to_decimal_string())
    }

    #[test]
    fn reads_plain_amounts() {
        assert_eq!(amount("-4.50", Point).unwrap(), "-4.50");
        assert_eq!(amount("4.5", Point).unwrap(), "4.50");
        assert_eq!(amount("+12", Point).unwrap(), "12.00");
        assert_eq!(amount("0.00", Point).unwrap(), "0.00");
        assert_eq!(amount(".50", Point).unwrap(), "0.50");
        assert_eq!(amount("  -4.50 ", Point).unwrap(), "-4.50");
    }

    #[test]
    fn reads_a_decimal_comma() {
        assert_eq!(amount("-4,50", Comma).unwrap(), "-4.50");
        assert_eq!(amount("1.234,56", Comma).unwrap(), "1234.56");
        assert_eq!(amount("1 234 567,89", Comma).unwrap(), "1234567.89");
    }

    #[test]
    fn reads_thousands_separators_as_grouping_not_decimals() {
        assert_eq!(amount("1,234.56", Point).unwrap(), "1234.56");
        assert_eq!(amount("1,234,567", Point).unwrap(), "1234567.00");
        assert_eq!(amount("1'234.56", Point).unwrap(), "1234.56");
        assert_eq!(amount("1\u{a0}234.56", Point).unwrap(), "1234.56");
        assert_eq!(amount("1\u{202f}234,56", Comma).unwrap(), "1234.56");
        assert_eq!(amount("1,234", Point).unwrap(), "1234.00");
        assert_eq!(amount("1.234", Comma).unwrap(), "1234.00");
    }

    #[test]
    fn refuses_a_decimal_separator_read_as_grouping() {
        assert_eq!(amount("4,50", Point), None);
        assert_eq!(amount("-1.234,56", Point), None);
        assert_eq!(amount("1,234.56", Comma), None);
    }

    #[test]
    fn refuses_badly_grouped_or_mixed_separators() {
        for text in [
            "1,23.45",
            "12,3456",
            "1234,567",
            ",123",
            "1,234 567",
            "1,,234",
        ] {
            assert_eq!(amount(text, Point), None, "{text:?}");
        }
    }

    #[test]
    fn reads_trailing_and_bracketed_signs() {
        assert_eq!(amount("4.50-", Point).unwrap(), "-4.50");
        assert_eq!(amount("4.50+", Point).unwrap(), "4.50");
        assert_eq!(amount("(4.50)", Point).unwrap(), "-4.50");
        assert_eq!(amount("\u{2212}4.50", Point).unwrap(), "-4.50");
    }

    #[test]
    fn refuses_more_than_one_sign() {
        for text in ["--4.50", "-4.50-", "(-4.50)", "+-4.50", "-(4.50)"] {
            assert_eq!(amount(text, Point), None, "{text:?}");
        }
    }

    #[test]
    fn strips_a_currency_symbol_or_code_on_either_side_of_the_sign() {
        assert_eq!(amount("£4.50", Point).unwrap(), "4.50");
        assert_eq!(amount("-£4.50", Point).unwrap(), "-4.50");
        assert_eq!(amount("£-4.50", Point).unwrap(), "-4.50");
        assert_eq!(amount("£ 1,234.50", Point).unwrap(), "1234.50");
        assert_eq!(amount("4,50 €", Comma).unwrap(), "4.50");
        assert_eq!(amount("4,50- €", Comma).unwrap(), "-4.50");
        assert_eq!(amount("4,50 €-", Comma).unwrap(), "-4.50");
        assert_eq!(amount("-4.50 GBP", Point).unwrap(), "-4.50");
        assert_eq!(amount("GBP 4.50", Point).unwrap(), "4.50");
        assert_eq!(amount("4.50 EUR", Point), None);
        assert_eq!(amount("££4.50", Point), None);
    }

    #[test]
    fn uses_the_currency_s_own_decimal_places() {
        assert_eq!(amount_in("1,050", "JPY").unwrap(), "1050");
        assert_eq!(amount_in("-1.234", "KWD").unwrap(), "-1.234");
        assert_eq!(amount_in("1.5", "KWD").unwrap(), "1.500");
    }

    #[test]
    fn refuses_more_decimal_places_than_the_currency_has() {
        assert!(matches!(
            parse_amount("4.505", Point, gbp()),
            Err(AmountError::Money(ParseAmountError::TooPrecise { .. }))
        ));
        assert!(matches!(
            parse_amount("10.5", Point, Currency::new("JPY").unwrap()),
            Err(AmountError::Money(ParseAmountError::TooPrecise { .. }))
        ));
    }

    #[test]
    fn refuses_amounts_too_large_to_store() {
        assert!(matches!(
            parse_amount("99,999,999,999,999,999,999.00", Point, gbp()),
            Err(AmountError::Money(ParseAmountError::Overflow(_)))
        ));
    }

    #[test]
    fn refuses_text_that_is_not_an_amount() {
        for text in [
            "", "-", "£", "4.50.1", "4.", "4.5a", "four", "1e3", "0x10", "٤٫٥٠",
        ] {
            assert!(
                matches!(
                    parse_amount(text, Point, gbp()),
                    Err(AmountError::Malformed(_))
                ),
                "{text:?}"
            );
        }
    }
}
