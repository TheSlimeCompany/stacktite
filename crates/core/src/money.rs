//! Exact money: currencies, amounts in minor units, and the one place that
//! converts between decimal text and minor units.
//!
//! A currency knows its ISO 4217 minor-unit exponent (2 for GBP, 0 for JPY,
//! 3 for KWD), so no caller ever multiplies or divides by 100. Importers hand
//! [`Money::from_decimal`] a plain decimal string and frontends render with
//! [`Money::to_decimal_string`], so the app, the MCP server and dedupe
//! fingerprints all see the same digits. This module never uses floats and
//! does no locale formatting (symbols, grouping): that is a frontend concern
//! layered on top of the canonical string.

use std::fmt;

/// An ISO 4217 currency code, such as `GBP` or `EUR`, with its minor-unit exponent.
///
/// Only codes in Stacktite's ISO 4217 table can be constructed, so every
/// `Currency` has a known exponent. Codes with no minor unit defined (gold,
/// SDRs, testing codes) are refused rather than guessed at.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Currency {
    code: [u8; 3],
    exponent: u8,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum CurrencyError {
    #[error("currency code must be three ASCII letters, got {0:?}")]
    Malformed(String),
    #[error("{0:?} is not an ISO 4217 currency with a known minor unit")]
    Unknown(String),
}

impl Currency {
    /// Parses a three-letter code. Lowercase input is accepted and stored in uppercase.
    ///
    /// Fails if the code is malformed or not in the ISO 4217 table.
    pub fn new(code: &str) -> Result<Self, CurrencyError> {
        let bytes = code.as_bytes();
        let upper = match bytes {
            [a, b, c] if bytes.iter().all(u8::is_ascii_alphabetic) => [
                a.to_ascii_uppercase(),
                b.to_ascii_uppercase(),
                c.to_ascii_uppercase(),
            ],
            _ => return Err(CurrencyError::Malformed(code.to_owned())),
        };
        let index = ISO_4217
            .binary_search_by(|(c, _)| c.cmp(&&upper))
            .map_err(|_| CurrencyError::Unknown(code.to_owned()))?;
        Ok(Self {
            code: upper,
            exponent: ISO_4217[index].1,
        })
    }

    pub fn code(&self) -> &str {
        // Construction guarantees three ASCII letters.
        std::str::from_utf8(&self.code).expect("currency code is ASCII")
    }

    /// The number of decimal places in this currency's minor unit, as ISO 4217
    /// defines it: 2 for GBP (pence), 0 for JPY, 3 for KWD.
    pub fn minor_exponent(&self) -> u8 {
        self.exponent
    }
}

impl fmt::Display for Currency {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
    }
}

impl fmt::Debug for Currency {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Currency({})", self.code())
    }
}

/// An exact amount in a currency's minor units (pence, cents). Never a float.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Money {
    minor: i64,
    currency: Currency,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum MoneyError {
    #[error("cannot combine {left} with {right}")]
    CurrencyMismatch { left: Currency, right: Currency },
    #[error("amount overflowed")]
    Overflow,
}

/// Why a decimal string could not become [`Money`].
#[derive(Clone, Debug, thiserror::Error, PartialEq, Eq)]
pub enum ParseAmountError {
    #[error("{0:?} is not a plain decimal amount such as -1234.56")]
    Malformed(String),
    #[error("{input:?} has more decimal places than {currency} allows ({exponent})")]
    TooPrecise {
        input: String,
        currency: Currency,
        exponent: u8,
    },
    #[error("{0:?} is too large to store")]
    Overflow(String),
}

impl Money {
    /// An amount already in minor units, such as a value read back from storage.
    pub fn from_minor(minor: i64, currency: Currency) -> Self {
        Self { minor, currency }
    }

    /// Parses a plain decimal amount exactly, using the currency's exponent.
    ///
    /// Accepts an optional leading `+` or `-`, at least one digit, and an
    /// optional `.` followed by at least one digit: `"-10.5"` in GBP is
    /// -1050 pence, `"1050"` in JPY is 1050 yen. Extra decimal places are
    /// accepted only if they are zeros (`"10.500"` GBP), because anything
    /// else would silently lose money; `"10.505"` GBP is
    /// [`ParseAmountError::TooPrecise`]. Thousands separators, currency
    /// symbols, spaces and decimal commas are refused: importers normalise
    /// those before calling this.
    pub fn from_decimal(input: &str, currency: Currency) -> Result<Self, ParseAmountError> {
        let malformed = || ParseAmountError::Malformed(input.to_owned());
        let (negative, unsigned) = match input.as_bytes().first() {
            Some(b'-') => (true, &input[1..]),
            Some(b'+') => (false, &input[1..]),
            _ => (false, input),
        };
        let (whole, fraction) = match unsigned.split_once('.') {
            Some((whole, fraction)) => (whole, Some(fraction)),
            None => (unsigned, None),
        };
        let all_digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
        if !all_digits(whole) || fraction.is_some_and(|f| !all_digits(f)) {
            return Err(malformed());
        }

        let exponent = usize::from(currency.minor_exponent());
        let fraction = fraction.unwrap_or("");
        let (kept, dropped) = fraction.split_at(fraction.len().min(exponent));
        if dropped.bytes().any(|b| b != b'0') {
            return Err(ParseAmountError::TooPrecise {
                input: input.to_owned(),
                currency,
                exponent: currency.minor_exponent(),
            });
        }

        // Accumulate in i128 so i64::MIN parses and overflow is detected once.
        let overflow = || ParseAmountError::Overflow(input.to_owned());
        let mut magnitude: i128 = 0;
        let padding = std::iter::repeat_n(b'0', exponent - kept.len());
        for digit in whole.bytes().chain(kept.bytes()).chain(padding) {
            magnitude = magnitude
                .checked_mul(10)
                .and_then(|m| m.checked_add(i128::from(digit - b'0')))
                .ok_or_else(overflow)?;
        }
        let signed = if negative { -magnitude } else { magnitude };
        let minor = i64::try_from(signed).map_err(|_| overflow())?;
        Ok(Self::from_minor(minor, currency))
    }

    /// The canonical decimal rendering: optional `-`, the whole part without
    /// grouping, then exactly the currency's number of decimal places.
    /// `-1050` GBP renders as `"-10.50"`, `1050` JPY as `"1050"`.
    ///
    /// [`Money::from_decimal`] reads this back to the same value. Fingerprints
    /// and every frontend use this string, so they always agree on the digits.
    pub fn to_decimal_string(&self) -> String {
        let exponent = u32::from(self.currency.minor_exponent());
        let magnitude = self.minor.unsigned_abs();
        let sign = if self.minor < 0 { "-" } else { "" };
        if exponent == 0 {
            return format!("{sign}{magnitude}");
        }
        let scale = 10u64.pow(exponent);
        let width = exponent as usize;
        format!("{sign}{}.{:0width$}", magnitude / scale, magnitude % scale)
    }

    pub fn minor(&self) -> i64 {
        self.minor
    }

    pub fn currency(&self) -> Currency {
        self.currency
    }

    pub fn checked_add(self, other: Money) -> Result<Money, MoneyError> {
        if self.currency != other.currency {
            return Err(MoneyError::CurrencyMismatch {
                left: self.currency,
                right: other.currency,
            });
        }
        let minor = self
            .minor
            .checked_add(other.minor)
            .ok_or(MoneyError::Overflow)?;
        Ok(Money::from_minor(minor, self.currency))
    }
}

/// ISO 4217 codes and their minor-unit exponents, sorted by code for binary search.
///
/// Includes active codes plus a few recently withdrawn ones (ANG, CUC, HRK,
/// SLL, ZWL) because old statements still contain them. Codes whose minor unit
/// ISO lists as "N.A." (XAU, XDR, XTS, …) are left out on purpose.
///
/// Codes are only ever added, never removed, even after ISO withdraws them.
/// The ledger stores each account's currency as its code, and listing
/// accounts fails if a stored code no longer resolves, so removing a code
/// would break every database with an account in that currency. Never change a code's exponent either: stored
/// amounts are minor units of the exponent they were saved with.
const ISO_4217: &[(&[u8; 3], u8)] = &[
    (b"AED", 2),
    (b"AFN", 2),
    (b"ALL", 2),
    (b"AMD", 2),
    (b"ANG", 2),
    (b"AOA", 2),
    (b"ARS", 2),
    (b"AUD", 2),
    (b"AWG", 2),
    (b"AZN", 2),
    (b"BAM", 2),
    (b"BBD", 2),
    (b"BDT", 2),
    (b"BGN", 2),
    (b"BHD", 3),
    (b"BIF", 0),
    (b"BMD", 2),
    (b"BND", 2),
    (b"BOB", 2),
    (b"BOV", 2),
    (b"BRL", 2),
    (b"BSD", 2),
    (b"BTN", 2),
    (b"BWP", 2),
    (b"BYN", 2),
    (b"BZD", 2),
    (b"CAD", 2),
    (b"CDF", 2),
    (b"CHE", 2),
    (b"CHF", 2),
    (b"CHW", 2),
    (b"CLF", 4),
    (b"CLP", 0),
    (b"CNY", 2),
    (b"COP", 2),
    (b"COU", 2),
    (b"CRC", 2),
    (b"CUC", 2),
    (b"CUP", 2),
    (b"CVE", 2),
    (b"CZK", 2),
    (b"DJF", 0),
    (b"DKK", 2),
    (b"DOP", 2),
    (b"DZD", 2),
    (b"EGP", 2),
    (b"ERN", 2),
    (b"ETB", 2),
    (b"EUR", 2),
    (b"FJD", 2),
    (b"FKP", 2),
    (b"GBP", 2),
    (b"GEL", 2),
    (b"GHS", 2),
    (b"GIP", 2),
    (b"GMD", 2),
    (b"GNF", 0),
    (b"GTQ", 2),
    (b"GYD", 2),
    (b"HKD", 2),
    (b"HNL", 2),
    (b"HRK", 2),
    (b"HTG", 2),
    (b"HUF", 2),
    (b"IDR", 2),
    (b"ILS", 2),
    (b"INR", 2),
    (b"IQD", 3),
    (b"IRR", 2),
    (b"ISK", 0),
    (b"JMD", 2),
    (b"JOD", 3),
    (b"JPY", 0),
    (b"KES", 2),
    (b"KGS", 2),
    (b"KHR", 2),
    (b"KMF", 0),
    (b"KPW", 2),
    (b"KRW", 0),
    (b"KWD", 3),
    (b"KYD", 2),
    (b"KZT", 2),
    (b"LAK", 2),
    (b"LBP", 2),
    (b"LKR", 2),
    (b"LRD", 2),
    (b"LSL", 2),
    (b"LYD", 3),
    (b"MAD", 2),
    (b"MDL", 2),
    (b"MGA", 2),
    (b"MKD", 2),
    (b"MMK", 2),
    (b"MNT", 2),
    (b"MOP", 2),
    (b"MRU", 2),
    (b"MUR", 2),
    (b"MVR", 2),
    (b"MWK", 2),
    (b"MXN", 2),
    (b"MXV", 2),
    (b"MYR", 2),
    (b"MZN", 2),
    (b"NAD", 2),
    (b"NGN", 2),
    (b"NIO", 2),
    (b"NOK", 2),
    (b"NPR", 2),
    (b"NZD", 2),
    (b"OMR", 3),
    (b"PAB", 2),
    (b"PEN", 2),
    (b"PGK", 2),
    (b"PHP", 2),
    (b"PKR", 2),
    (b"PLN", 2),
    (b"PYG", 0),
    (b"QAR", 2),
    (b"RON", 2),
    (b"RSD", 2),
    (b"RUB", 2),
    (b"RWF", 0),
    (b"SAR", 2),
    (b"SBD", 2),
    (b"SCR", 2),
    (b"SDG", 2),
    (b"SEK", 2),
    (b"SGD", 2),
    (b"SHP", 2),
    (b"SLE", 2),
    (b"SLL", 2),
    (b"SOS", 2),
    (b"SRD", 2),
    (b"SSP", 2),
    (b"STN", 2),
    (b"SVC", 2),
    (b"SYP", 2),
    (b"SZL", 2),
    (b"THB", 2),
    (b"TJS", 2),
    (b"TMT", 2),
    (b"TND", 3),
    (b"TOP", 2),
    (b"TRY", 2),
    (b"TTD", 2),
    (b"TWD", 2),
    (b"TZS", 2),
    (b"UAH", 2),
    (b"UGX", 0),
    (b"USD", 2),
    (b"USN", 2),
    (b"UYI", 0),
    (b"UYU", 2),
    (b"UYW", 4),
    (b"UZS", 2),
    (b"VED", 2),
    (b"VES", 2),
    (b"VND", 0),
    (b"VUV", 0),
    (b"WST", 2),
    (b"XAF", 0),
    (b"XCD", 2),
    (b"XCG", 2),
    (b"XOF", 0),
    (b"XPF", 0),
    (b"YER", 2),
    (b"ZAR", 2),
    (b"ZMW", 2),
    (b"ZWG", 2),
    (b"ZWL", 2),
];

#[cfg(test)]
mod tests {
    use super::*;

    fn cur(code: &str) -> Currency {
        Currency::new(code).unwrap()
    }

    fn gbp() -> Currency {
        cur("GBP")
    }

    #[test]
    fn currency_is_normalised_to_uppercase() {
        assert_eq!(Currency::new("gbp").unwrap().code(), "GBP");
    }

    #[test]
    fn currency_rejects_bad_codes() {
        for bad in ["", "GB", "GBPX", "G1P", "£££"] {
            assert_eq!(
                Currency::new(bad),
                Err(CurrencyError::Malformed(bad.to_owned())),
                "{bad:?} should be rejected as malformed"
            );
        }
    }

    #[test]
    fn currency_rejects_codes_without_a_known_minor_unit() {
        for unknown in ["ABC", "XAU", "XDR", "XTS"] {
            assert_eq!(
                Currency::new(unknown),
                Err(CurrencyError::Unknown(unknown.to_owned()))
            );
        }
    }

    #[test]
    fn currency_knows_its_minor_exponent() {
        for (code, exponent) in [("GBP", 2), ("EUR", 2), ("JPY", 0), ("KWD", 3), ("CLF", 4)] {
            assert_eq!(cur(code).minor_exponent(), exponent, "{code}");
        }
    }

    #[test]
    fn withdrawn_codes_kept_on_purpose_still_resolve() {
        // Old statements and stored accounts may use these; see `ISO_4217`.
        for (code, exponent) in [("ANG", 2), ("CUC", 2), ("HRK", 2), ("SLL", 2), ("ZWL", 2)] {
            assert_eq!(cur(code).minor_exponent(), exponent, "{code}");
        }
    }

    #[test]
    fn currency_table_is_sorted_without_duplicates() {
        assert!(ISO_4217.windows(2).all(|w| w[0].0 < w[1].0));
    }

    #[test]
    fn parses_decimals_using_the_currency_exponent() {
        let cases = [
            ("10.50", "GBP", 1050),
            ("10.5", "GBP", 1050),
            ("10", "GBP", 1000),
            ("0.01", "GBP", 1),
            ("-10.50", "GBP", -1050),
            ("+10.50", "GBP", 1050),
            ("-0.05", "GBP", -5),
            ("10.500", "GBP", 1050),
            ("007.10", "GBP", 710),
            ("1050", "JPY", 1050),
            ("1050.00", "JPY", 1050),
            ("-1050", "JPY", -1050),
            ("1.234", "KWD", 1234),
            ("1.2", "KWD", 1200),
            ("-0.001", "KWD", -1),
            ("1", "CLF", 10000),
            ("92233720368547758.07", "GBP", i64::MAX),
            ("-92233720368547758.08", "GBP", i64::MIN),
        ];
        for (input, code, minor) in cases {
            assert_eq!(
                Money::from_decimal(input, cur(code)),
                Ok(Money::from_minor(minor, cur(code))),
                "{input} {code}"
            );
        }
    }

    #[test]
    fn refuses_amounts_that_are_not_plain_decimals() {
        for bad in [
            "", "-", "+", ".", "1.", ".5", "-.5", "1,000.00", "10,50", "£10", "10 ", " 10",
            "1.2.3", "--1", "+-1", "(10.00)", "1e3", "١٠",
        ] {
            assert_eq!(
                Money::from_decimal(bad, gbp()),
                Err(ParseAmountError::Malformed(bad.to_owned())),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn refuses_decimal_places_the_currency_cannot_hold() {
        for (input, code) in [("10.505", "GBP"), ("1050.5", "JPY"), ("1.2345", "KWD")] {
            assert!(
                matches!(
                    Money::from_decimal(input, cur(code)),
                    Err(ParseAmountError::TooPrecise { .. })
                ),
                "{input} {code}"
            );
        }
    }

    #[test]
    fn reports_amounts_too_large_to_store() {
        for input in [
            "92233720368547758.08",
            "-92233720368547758.09",
            "99999999999999999999999999999999999999999999",
        ] {
            assert_eq!(
                Money::from_decimal(input, gbp()),
                Err(ParseAmountError::Overflow(input.to_owned()))
            );
        }
    }

    #[test]
    fn renders_canonical_decimals() {
        let cases = [
            (1050, "GBP", "10.50"),
            (-1050, "GBP", "-10.50"),
            (5, "GBP", "0.05"),
            (-5, "GBP", "-0.05"),
            (0, "GBP", "0.00"),
            (100000000, "GBP", "1000000.00"),
            (1050, "JPY", "1050"),
            (-1050, "JPY", "-1050"),
            (0, "JPY", "0"),
            (1234, "KWD", "1.234"),
            (-1, "KWD", "-0.001"),
            (10000, "CLF", "1.0000"),
            (i64::MAX, "GBP", "92233720368547758.07"),
            (i64::MIN, "GBP", "-92233720368547758.08"),
        ];
        for (minor, code, rendered) in cases {
            assert_eq!(
                Money::from_minor(minor, cur(code)).to_decimal_string(),
                rendered,
                "{minor} {code}"
            );
        }
    }

    #[test]
    fn rendering_round_trips_through_parsing() {
        for code in ["GBP", "JPY", "KWD", "CLF"] {
            for minor in [0, 1, -1, 99, -100, 123_456_789, i64::MAX, i64::MIN] {
                let money = Money::from_minor(minor, cur(code));
                assert_eq!(
                    Money::from_decimal(&money.to_decimal_string(), cur(code)),
                    Ok(money)
                );
            }
        }
    }

    #[test]
    fn adds_same_currency() {
        let sum = Money::from_minor(1050, gbp())
            .checked_add(Money::from_minor(-250, gbp()))
            .unwrap();
        assert_eq!(sum, Money::from_minor(800, gbp()));
    }

    #[test]
    fn refuses_to_add_different_currencies() {
        let eur = cur("EUR");
        let err = Money::from_minor(1, gbp())
            .checked_add(Money::from_minor(1, eur))
            .unwrap_err();
        assert_eq!(
            err,
            MoneyError::CurrencyMismatch {
                left: gbp(),
                right: eur
            }
        );
    }

    #[test]
    fn reports_overflow() {
        let err = Money::from_minor(i64::MAX, gbp())
            .checked_add(Money::from_minor(1, gbp()))
            .unwrap_err();
        assert_eq!(err, MoneyError::Overflow);
    }
}
