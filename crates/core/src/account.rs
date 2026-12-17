use std::fmt;

use crate::name::{NameProblem, check_name};
use crate::{Currency, Date, Money};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum AccountKind {
    Current,
    Savings,
    CreditCard,
    Cash,
}

impl AccountKind {
    pub const ALL: [AccountKind; 4] = [
        AccountKind::Current,
        AccountKind::Savings,
        AccountKind::CreditCard,
        AccountKind::Cash,
    ];

    pub fn code(self) -> &'static str {
        match self {
            AccountKind::Current => "current",
            AccountKind::Savings => "savings",
            AccountKind::CreditCard => "credit_card",
            AccountKind::Cash => "cash",
        }
    }

    pub fn from_code(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.code() == code)
    }
}

impl fmt::Display for AccountKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct OpeningBalance {
    pub amount: Money,
    pub on: Date,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum AccountError {
    #[error("an account needs a name")]
    EmptyName,
    #[error(
        "an account name can't contain U+{:04X}, a control, line break or invisible character",
        u32::from(*.0)
    )]
    HiddenCharacter(char),
    #[error("the opening balance is in {balance}, but the account is in {account}")]
    OpeningBalanceCurrency {
        account: Currency,
        balance: Currency,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Account {
    name: String,
    kind: AccountKind,
    currency: Currency,
    opening_balance: Option<OpeningBalance>,
}

impl Account {
    pub fn new(
        name: &str,
        kind: AccountKind,
        currency: Currency,
        opening_balance: Option<OpeningBalance>,
    ) -> Result<Self, AccountError> {
        let name = check_name(name).map_err(|problem| match problem {
            NameProblem::Empty => AccountError::EmptyName,
            NameProblem::Hidden(c) => AccountError::HiddenCharacter(c),
        })?;
        if let Some(balance) = opening_balance
            && balance.amount.currency() != currency
        {
            return Err(AccountError::OpeningBalanceCurrency {
                account: currency,
                balance: balance.amount.currency(),
            });
        }
        Ok(Self {
            name: name.to_owned(),
            kind,
            currency,
            opening_balance,
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn kind(&self) -> AccountKind {
        self.kind
    }

    pub fn currency(&self) -> Currency {
        self.currency
    }

    pub fn opening_balance(&self) -> Option<OpeningBalance> {
        self.opening_balance
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gbp() -> Currency {
        Currency::new("GBP").unwrap()
    }

    fn opening(minor: i64, currency: Currency) -> OpeningBalance {
        OpeningBalance {
            amount: Money::from_minor(minor, currency),
            on: Date::new(2026, 12, 1).unwrap(),
        }
    }

    #[test]
    fn builds_an_account_with_its_details() {
        let balance = opening(-12_345, gbp());
        let account = Account::new("Everyday", AccountKind::Current, gbp(), Some(balance)).unwrap();

        assert_eq!(account.name(), "Everyday");
        assert_eq!(account.kind(), AccountKind::Current);
        assert_eq!(account.currency(), gbp());
        assert_eq!(account.opening_balance(), Some(balance));
    }

    #[test]
    fn trims_the_name() {
        let account = Account::new("  Wallet \n", AccountKind::Cash, gbp(), None).unwrap();
        assert_eq!(account.name(), "Wallet");
    }

    #[test]
    fn refuses_a_blank_name() {
        for name in [
            "",
            "   ",
            "\t\n",
            "\u{200b}",
            "\u{feff}",
            "\u{2060}",
            " \u{200b}\u{feff}\u{2060}\u{ad} ",
            "\0",
            "\u{a0}\u{3000}\u{2028}",
        ] {
            assert_eq!(
                Account::new(name, AccountKind::Cash, gbp(), None),
                Err(AccountError::EmptyName),
                "{name:?}"
            );
        }
    }

    #[test]
    fn refuses_a_name_holding_a_control_character() {
        for (name, hidden) in [
            ("Every\nday", '\n'),
            ("Every\0day", '\0'),
            ("Every\tday", '\t'),
            ("Every\rday", '\r'),
            ("Wallet\0", '\0'),
            ("\u{7f}Wallet", '\u{7f}'),
            ("Every\u{85}day", '\u{85}'),
            ("Every\u{2028}day", '\u{2028}'),
            ("Every\u{2029}day", '\u{2029}'),
        ] {
            assert_eq!(
                Account::new(name, AccountKind::Cash, gbp(), None),
                Err(AccountError::HiddenCharacter(hidden)),
                "{name:?}"
            );
        }
    }

    #[test]
    fn refuses_a_name_holding_an_invisible_character() {
        for (name, hidden) in [
            ("Every\u{200b}day", '\u{200b}'),
            ("\u{feff}Everyday", '\u{feff}'),
            ("Everyday\u{2060}", '\u{2060}'),
            ("Every\u{ad}day", '\u{ad}'),
        ] {
            assert_eq!(
                Account::new(name, AccountKind::Cash, gbp(), None),
                Err(AccountError::HiddenCharacter(hidden)),
                "{name:?}"
            );
        }
    }

    #[test]
    fn the_hidden_character_error_names_the_character() {
        assert_eq!(
            AccountError::HiddenCharacter('\u{200b}').to_string(),
            "an account name can't contain U+200B, a control, line break or invisible character"
        );
        assert_eq!(
            AccountError::HiddenCharacter('\0').to_string(),
            "an account name can't contain U+0000, a control, line break or invisible character"
        );
    }

    #[test]
    fn keeps_joiners_and_spaces_inside_a_name() {
        for name in [
            "Family \u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}",
            "\u{645}\u{6cc}\u{200c}\u{62e}\u{648}\u{627}\u{647}\u{645}",
            "My\u{a0}Account",
            "Two  spaces",
            "Caf\u{65}\u{301}",
        ] {
            let account = Account::new(name, AccountKind::Cash, gbp(), None).unwrap();
            assert_eq!(account.name(), name);
        }
    }

    #[test]
    fn refuses_an_opening_balance_in_another_currency() {
        let eur = Currency::new("EUR").unwrap();
        assert_eq!(
            Account::new(
                "Everyday",
                AccountKind::Current,
                gbp(),
                Some(opening(100, eur))
            ),
            Err(AccountError::OpeningBalanceCurrency {
                account: gbp(),
                balance: eur,
            })
        );
    }

    #[test]
    fn kind_codes_round_trip_and_are_distinct() {
        for kind in AccountKind::ALL {
            assert_eq!(AccountKind::from_code(kind.code()), Some(kind));
        }
        let mut codes: Vec<_> = AccountKind::ALL.iter().map(|k| k.code()).collect();
        codes.sort_unstable();
        codes.dedup();
        assert_eq!(codes.len(), AccountKind::ALL.len());
    }

    #[test]
    fn unknown_kind_codes_are_refused() {
        for code in ["", "Current", "credit card", "loan"] {
            assert_eq!(AccountKind::from_code(code), None, "{code:?}");
        }
    }
}
