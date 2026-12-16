//! Categories: what a transaction was for, such as Groceries or Rent.
//!
//! This module only holds and checks a category's details. The ledger stores
//! categories, gives them ids and swatches, and enforces that names are
//! unique. Categories are flat: none sits inside another.

use std::fmt;

use crate::name::{NameProblem, check_name};

/// Which of the eight category colours a category is drawn in: `cat-1` to
/// `cat-8` in the design. Only 1 to 8 exist, and the ledger's schema refuses
/// any other number.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Swatch(u8);

impl Swatch {
    /// How many swatches there are.
    pub const COUNT: u8 = 8;

    /// The swatch with this number, or `None` unless it is 1 to 8.
    pub fn new(number: u8) -> Option<Self> {
        (1..=Self::COUNT).contains(&number).then_some(Self(number))
    }

    /// The swatch's number, 1 to 8. The ledger stores this number, and it
    /// names the design token (`cat-1` to `cat-8`).
    pub fn number(self) -> u8 {
        self.0
    }

    /// The swatch after this one, going back to 1 after 8. New categories
    /// take swatches in this order, so categories made one after another
    /// look different.
    pub fn next(self) -> Self {
        Self(self.0 % Self::COUNT + 1)
    }
}

impl fmt::Display for Swatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// Why a [`CategoryName`] could not be built.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum CategoryError {
    /// The name is empty or holds only whitespace, control characters and
    /// invisible characters, so there is nothing to see.
    #[error("a category needs a name")]
    EmptyName,
    /// The name holds a control character, a line break or an invisible
    /// character (see [`CategoryName::new`]). The character is given so the
    /// message can say which one, since an invisible one can't be seen.
    #[error(
        "a category name can't contain U+{:04X}, a control, line break or invisible character",
        u32::from(*.0)
    )]
    HiddenCharacter(char),
}

/// A category's name: non-blank, trimmed, and free of hidden characters.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct CategoryName(String);

impl CategoryName {
    /// Builds a name. Whitespace around `name` is trimmed; nothing else about
    /// it is changed.
    ///
    /// The rules are an account name's (see [`Account::new`](crate::Account::new)):
    /// fails with [`CategoryError::EmptyName`] if the name holds nothing but
    /// whitespace and hidden characters, and with
    /// [`CategoryError::HiddenCharacter`] if it holds a control character, a
    /// line break or one of the invisible characters U+00AD, U+200B, U+2060
    /// and U+FEFF anywhere else.
    pub fn new(name: &str) -> Result<Self, CategoryError> {
        let name = check_name(name).map_err(|problem| match problem {
            NameProblem::Empty => CategoryError::EmptyName,
            NameProblem::Hidden(c) => CategoryError::HiddenCharacter(c),
        })?;
        Ok(Self(name.to_owned()))
    }

    /// The name, trimmed, as the user typed it otherwise.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for CategoryName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A category's details: its name and its swatch.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Category {
    pub name: CategoryName,
    pub swatch: Swatch,
}

#[cfg(test)]
mod tests {
    use super::*;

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
