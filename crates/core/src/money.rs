use std::fmt;

/// An ISO 4217 currency code, such as `GBP` or `EUR`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Currency([u8; 3]);

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
#[error("currency code must be three ASCII letters, got {0:?}")]
pub struct CurrencyError(String);

impl Currency {
    /// Parses a three-letter code. Lowercase input is accepted and stored in uppercase.
    pub fn new(code: &str) -> Result<Self, CurrencyError> {
        let bytes = code.as_bytes();
        match bytes {
            [a, b, c] if bytes.iter().all(u8::is_ascii_alphabetic) => Ok(Self([
                a.to_ascii_uppercase(),
                b.to_ascii_uppercase(),
                c.to_ascii_uppercase(),
            ])),
            _ => Err(CurrencyError(code.to_owned())),
        }
    }

    pub fn code(&self) -> &str {
        // Construction guarantees three ASCII letters.
        std::str::from_utf8(&self.0).expect("currency code is ASCII")
    }
}

impl fmt::Display for Currency {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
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

impl Money {
    pub fn from_minor(minor: i64, currency: Currency) -> Self {
        Self { minor, currency }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn gbp() -> Currency {
        Currency::new("GBP").unwrap()
    }

    #[test]
    fn currency_is_normalised_to_uppercase() {
        assert_eq!(Currency::new("gbp").unwrap().code(), "GBP");
    }

    #[test]
    fn currency_rejects_bad_codes() {
        for bad in ["", "GB", "GBPX", "G1P", "£££"] {
            assert!(Currency::new(bad).is_err(), "{bad:?} should be rejected");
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
        let eur = Currency::new("EUR").unwrap();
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
