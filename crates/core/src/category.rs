use std::fmt;

use crate::Money;
use crate::name::{NameProblem, check_name};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Swatch(u8);

impl Swatch {
    pub const COUNT: u8 = 8;

    pub fn new(number: u8) -> Option<Self> {
        (1..=Self::COUNT).contains(&number).then_some(Self(number))
    }

    pub fn number(self) -> u8 {
        self.0
    }

    pub fn next(self) -> Self {
        Self(self.0 % Self::COUNT + 1)
    }
}

impl fmt::Display for Swatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum CategoryError {
    #[error("a category needs a name")]
    EmptyName,
    #[error(
        "a category name can't contain U+{:04X}, a control, line break or invisible character",
        u32::from(*.0)
    )]
    HiddenCharacter(char),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct CategoryName(String);

impl CategoryName {
    pub fn new(name: &str) -> Result<Self, CategoryError> {
        let name = check_name(name).map_err(|problem| match problem {
            NameProblem::Empty => CategoryError::EmptyName,
            NameProblem::Hidden(c) => CategoryError::HiddenCharacter(c),
        })?;
        Ok(Self(name.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for CategoryName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Category {
    pub name: CategoryName,
    pub swatch: Swatch,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CategoryKind {
    #[default]
    Spending,
    Income,
}

#[derive(Clone, Copy, Debug, thiserror::Error, PartialEq, Eq)]
#[error("a monthly target must be more than zero")]
pub struct TargetNotPositive;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct MonthlyTarget(Money);

impl MonthlyTarget {
    pub fn new(amount: Money) -> Result<Self, TargetNotPositive> {
        if amount.minor() <= 0 {
            return Err(TargetNotPositive);
        }
        Ok(Self(amount))
    }

    pub fn amount(self) -> Money {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Currency;

    #[test]
    fn a_target_is_more_than_zero_in_any_currency() {
        for code in ["GBP", "JPY", "KWD"] {
            let currency = Currency::new(code).unwrap();
            for minor in [1, 45_000, i64::MAX] {
                let amount = Money::from_minor(minor, currency);
                assert_eq!(MonthlyTarget::new(amount).unwrap().amount(), amount);
            }
            for minor in [0, -1, i64::MIN] {
                let amount = Money::from_minor(minor, currency);
                assert_eq!(MonthlyTarget::new(amount), Err(TargetNotPositive));
            }
        }
    }

    #[test]
    fn only_swatches_one_to_eight_exist() {
        for number in 1..=8 {
            assert_eq!(Swatch::new(number).unwrap().number(), number);
        }
        for number in [0, 9, 255] {
            assert_eq!(Swatch::new(number), None, "{number}");
        }
    }

    #[test]
    fn the_next_swatch_goes_round_from_eight_to_one() {
        let order: Vec<u8> = std::iter::successors(Swatch::new(1), |s| Some(s.next()))
            .take(10)
            .map(Swatch::number)
            .collect();
        assert_eq!(order, [1, 2, 3, 4, 5, 6, 7, 8, 1, 2]);
    }

    #[test]
    fn trims_a_name_and_keeps_the_rest() {
        assert_eq!(
            CategoryName::new("  Eating out \n").unwrap().as_str(),
            "Eating out"
        );
        assert_eq!(
            CategoryName::new("Caf\u{e9}").unwrap().as_str(),
            "Caf\u{e9}"
        );
    }

    #[test]
    fn refuses_a_blank_name() {
        for name in ["", "  ", "\t\n", "\u{200b}", " \u{feff}\u{ad} "] {
            assert_eq!(
                CategoryName::new(name),
                Err(CategoryError::EmptyName),
                "{name:?}"
            );
        }
    }

    #[test]
    fn refuses_a_name_holding_a_hidden_character() {
        for (name, hidden) in [
            ("Eating\nout", '\n'),
            ("Eating\0out", '\0'),
            ("Eating\u{200b}out", '\u{200b}'),
            ("Eating\u{2028}out", '\u{2028}'),
        ] {
            assert_eq!(
                CategoryName::new(name),
                Err(CategoryError::HiddenCharacter(hidden)),
                "{name:?}"
            );
        }
    }

    #[test]
    fn the_hidden_character_error_names_the_character() {
        assert_eq!(
            CategoryError::HiddenCharacter('\u{200b}').to_string(),
            "a category name can't contain U+200B, a control, line break or invisible character"
        );
    }
}
