//! How the app writes amounts: a currency symbol or code, thousands grouped
//! with commas, and a true minus sign (U+2212) for money out, as in
//! "−£1,204.62".
//!
//! The digits always come from [`Money::to_decimal_string`], the canonical
//! amount, so the app shows the same figure the ledger and the MCP server
//! report; this module only decorates it. It also reads amounts a person
//! types, which may be grouped and may use either minus sign.
//!
//! This module formats and parses text only. It must not draw anything.

use stacktite_core::{Currency, Money, ParseAmountError};

/// The minus sign the design uses for negative amounts.
pub const MINUS: char = '\u{2212}';

/// The symbol written before amounts in `currency`, for the currencies whose
/// symbol can't be mistaken for another's. Any other currency is written
/// with its code, so "$" always means US dollars.
pub fn symbol(currency: Currency) -> Option<&'static str> {
    match currency.code() {
        "GBP" => Some("£"),
        "EUR" => Some("€"),
        "USD" => Some("$"),
        "JPY" => Some("¥"),
        _ => None,
    }
}

/// What goes before the digits: the symbol, or the code and a space.
fn prefix(currency: Currency) -> String {
    match symbol(currency) {
        Some(symbol) => symbol.to_owned(),
        None => format!("{} ", currency.code()),
    }
}

/// `money` as the app shows it: "£2,148.36", "−£1,204.62", "¥1,000",
/// "CHF 12.50", "KWD 1.234". Zero has no sign.
pub fn format(money: Money) -> String {
    let canonical = money.to_decimal_string();
    let (negative, digits) = match canonical.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, canonical.as_str()),
    };
    let (whole, fraction) = match digits.split_once('.') {
        Some((whole, fraction)) => (whole, Some(fraction)),
        None => (digits, None),
    };
    let mut text = String::new();
    if negative {
        text.push(MINUS);
    }
    text.push_str(&prefix(money.currency()));
    text.push_str(&group(whole));
    if let Some(fraction) = fraction {
        text.push('.');
        text.push_str(fraction);
    }
    text
}

/// `whole`, a run of ASCII digits, with a comma between each group of three.
pub(crate) fn group(whole: &str) -> String {
    let mut grouped = String::with_capacity(whole.len() + whole.len() / 3);
    for (index, digit) in whole.chars().enumerate() {
        if index > 0 && (whole.len() - index).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    grouped
}

/// Why typed text is not an amount.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AmountError {
    /// It isn't a number the app can read.
    NotANumber,
    /// It has more decimal places than the currency allows.
    TooPrecise { currency: Currency },
    /// It is too large to store.
    TooLarge,
}

impl std::fmt::Display for AmountError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AmountError::NotANumber => {
                f.write_str("Write the amount as a number, such as 1,234.56 or −20.")
            }
            AmountError::TooPrecise { currency } => match currency.minor_exponent() {
                0 => write!(f, "{currency} has no decimal places. Round the amount."),
                1 => write!(f, "{currency} has one decimal place. Round the amount."),
                places => write!(
                    f,
                    "{currency} has {places} decimal places. Round the amount."
                ),
            },
            AmountError::TooLarge => f.write_str("That amount is too large. Check the figure."),
        }
    }
}

/// Reads an amount typed into a money field, in `currency`.
///
/// Accepts what a person types: surrounding spaces, a leading `-`, `−`
/// (U+2212) or `+`, and commas between groups of three digits
/// (`1,234,567.89`). A comma anywhere else is refused rather than guessed
/// at, so `10,50` is never read as a thousand and fifty.
pub fn parse_amount(text: &str, currency: Currency) -> Result<Money, AmountError> {
    let text = text.trim();
    let (negative, unsigned) = match text.chars().next() {
        Some('-' | MINUS) => (true, &text[text.chars().next().map_or(0, char::len_utf8)..]),
        Some('+') => (false, &text[1..]),
        _ => (false, text),
    };
    // `Money::from_decimal` reads a sign of its own, so a second one is
    // refused here rather than read as `+-20`.
    if unsigned.starts_with(['+', '-', MINUS]) {
        return Err(AmountError::NotANumber);
    }
    let (whole, fraction) = match unsigned.split_once('.') {
        Some((whole, fraction)) => (whole, Some(fraction)),
        None => (unsigned, None),
    };
    let whole = ungroup(whole).ok_or(AmountError::NotANumber)?;
    let mut canonical = String::new();
    if negative {
        canonical.push('-');
    }
    canonical.push_str(&whole);
    if let Some(fraction) = fraction {
        canonical.push('.');
        canonical.push_str(fraction);
    }
    Money::from_decimal(&canonical, currency).map_err(|error| match error {
        ParseAmountError::TooPrecise { .. } => AmountError::TooPrecise { currency },
        ParseAmountError::Overflow(_) => AmountError::TooLarge,
        _ => AmountError::NotANumber,
    })
}

/// `whole` with its grouping commas removed, or `None` if it has a comma that
/// doesn't sit between groups of three digits. Whether the digits are digits
/// is left to [`Money::from_decimal`].
fn ungroup(whole: &str) -> Option<String> {
    if !whole.contains(',') {
        return Some(whole.to_owned());
    }
    let mut groups = whole.split(',');
    let first = groups.next()?;
    let digits = |group: &str| group.bytes().all(|b| b.is_ascii_digit());
    if first.is_empty() || first.len() > 3 || !digits(first) {
        return None;
    }
    let mut ungrouped = first.to_owned();
    for group in groups {
        if group.len() != 3 || !digits(group) {
            return None;
        }
        ungrouped.push_str(group);
    }
    Some(ungrouped)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn money(minor: i64, code: &str) -> Money {
        Money::from_minor(minor, Currency::new(code).unwrap())
    }

    fn currency(code: &str) -> Currency {
        Currency::new(code).unwrap()
    }

    #[test]
    fn writes_amounts_with_a_symbol_and_grouped_thousands() {
        assert_eq!(format(money(214_836, "GBP")), "£2,148.36");
        assert_eq!(format(money(1_101_582, "GBP")), "£11,015.82");
        assert_eq!(format(money(12_345_678_900, "EUR")), "€123,456,789.00");
        assert_eq!(format(money(5, "USD")), "$0.05");
        assert_eq!(format(money(100, "GBP")), "£1.00");
    }

    #[test]
    fn writes_money_out_with_a_true_minus_before_the_symbol() {
        assert_eq!(format(money(-120_462, "GBP")), "\u{2212}£1,204.62");
        assert_eq!(format(money(-1, "GBP")), "\u{2212}£0.01");
    }

    #[test]
    fn zero_has_no_sign() {
        assert_eq!(format(money(0, "GBP")), "£0.00");
    }

    #[test]
    fn follows_each_currencys_decimal_places() {
        assert_eq!(format(money(1_000, "JPY")), "¥1,000");
        assert_eq!(format(money(1_234, "KWD")), "KWD 1.234");
        assert_eq!(format(money(-1_234_567, "KWD")), "\u{2212}KWD 1,234.567");
    }

    #[test]
    fn writes_currencies_without_a_clear_symbol_by_code() {
        assert_eq!(format(money(1_250, "CHF")), "CHF 12.50");
        assert_eq!(format(money(1_250, "AUD")), "AUD 12.50");
        assert_eq!(symbol(currency("CAD")), None);
    }

    #[test]
    fn writes_the_largest_amounts_without_overflowing() {
        assert_eq!(
            format(money(i64::MIN, "GBP")),
            "\u{2212}£92,233,720,368,547,758.08"
        );
    }

    #[test]
    fn reads_plain_grouped_and_signed_amounts() {
        let gbp = currency("GBP");
        for (text, minor) in [
            ("2148.36", 214_836),
            ("2,148.36", 214_836),
            ("1,234,567", 123_456_700),
            ("  12.5 ", 1_250),
            ("-20", -2_000),
            ("\u{2212}1,204.62", -120_462),
            ("+3", 300),
            ("0", 0),
        ] {
            assert_eq!(
                parse_amount(text, gbp),
                Ok(Money::from_minor(minor, gbp)),
                "{text:?}"
            );
        }
    }

    #[test]
    fn refuses_commas_that_are_not_thousands_separators() {
        let eur = currency("EUR");
        for text in ["10,50", "1,23", "1234,567", ",123", "1,,234", "1,234,56"] {
            assert_eq!(
                parse_amount(text, eur),
                Err(AmountError::NotANumber),
                "{text:?}"
            );
        }
    }

    #[test]
    fn refuses_text_that_is_not_a_number() {
        let gbp = currency("GBP");
        for text in [
            "", " ", "-", "£12", "12p", "1.2.3", "--1", "+-20", "++20", "-+1", "1e3", "twelve",
        ] {
            assert_eq!(
                parse_amount(text, gbp),
                Err(AmountError::NotANumber),
                "{text:?}"
            );
        }
    }

    #[test]
    fn refuses_more_decimal_places_than_the_currency_has() {
        let jpy = currency("JPY");
        assert_eq!(
            parse_amount("10.5", jpy),
            Err(AmountError::TooPrecise { currency: jpy })
        );
        let kwd = currency("KWD");
        assert_eq!(
            parse_amount("1.234", kwd),
            Ok(Money::from_minor(1_234, kwd))
        );
        assert_eq!(
            parse_amount("1.2345", kwd),
            Err(AmountError::TooPrecise { currency: kwd })
        );
    }

    #[test]
    fn refuses_an_amount_too_large_to_store() {
        assert_eq!(
            parse_amount("99,999,999,999,999,999,999", currency("GBP")),
            Err(AmountError::TooLarge)
        );
    }

    #[test]
    fn says_how_many_decimal_places_a_currency_has() {
        let message = |code| {
            AmountError::TooPrecise {
                currency: currency(code),
            }
            .to_string()
        };
        assert_eq!(
            message("JPY"),
            "JPY has no decimal places. Round the amount."
        );
        assert_eq!(
            message("GBP"),
            "GBP has 2 decimal places. Round the amount."
        );
    }

    #[test]
    fn a_formatted_amount_reads_back_as_the_same_money() {
        for (minor, code) in [(214_836, "GBP"), (-120_462, "GBP"), (1_000, "JPY")] {
            let original = money(minor, code);
            let shown = format(original);
            let digits = shown.trim_start_matches(|c: char| !c.is_ascii_digit() && c != MINUS);
            let digits = digits.replace(['£', '¥'], "");
            assert_eq!(
                parse_amount(&digits, original.currency()),
                Ok(original),
                "{shown}"
            );
        }
    }
}
