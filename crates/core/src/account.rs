//! Accounts: the places money is held, such as a current account or a credit
//! card. Every transaction will belong to exactly one account.
//!
//! This module only holds and checks an account's details. The ledger stores
//! accounts, gives them ids and enforces that names are unique.

use std::fmt;

use crate::{Currency, Date, Money};

/// What sort of account it is. Only these four exist: the ledger's schema
/// refuses any other value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum AccountKind {
    /// An everyday bank account that payments go in and out of.
    Current,
    /// A savings account.
    Savings,
    /// A credit card. Its balance is usually negative: money owed.
    CreditCard,
    /// Physical cash, such as a wallet.
    Cash,
}

impl AccountKind {
    /// Every kind, in the order the app lists them.
    pub const ALL: [AccountKind; 4] = [
        AccountKind::Current,
        AccountKind::Savings,
        AccountKind::CreditCard,
        AccountKind::Cash,
    ];

    /// The stable code the ledger stores, such as `"credit_card"`. These
    /// codes are part of the schema: never change one.
    pub fn code(self) -> &'static str {
        match self {
            AccountKind::Current => "current",
            AccountKind::Savings => "savings",
            AccountKind::CreditCard => "credit_card",
            AccountKind::Cash => "cash",
        }
    }

    /// The kind with this stored code, or `None` if no kind has it.
    pub fn from_code(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.code() == code)
    }
}

impl fmt::Display for AccountKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
    }
}

/// What an account held at the end of a given day: the account's starting
/// point.
///
/// Because it is the balance at the end of [`on`](Self::on), it already
/// includes every transaction on or before that day. An account's balance is
/// its opening balance plus only the transactions posted after that day.
/// Transactions on or before the opening day can still be stored, but they
/// are left out of the balance.
///
/// An account with no opening balance has no starting point. Its balance is
/// then the sum of all its transactions, and it is reported as having no
/// starting point, so a view can say the figure is only a running total.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct OpeningBalance {
    /// The amount, in the account's own currency. Negative for money owed.
    pub amount: Money,
    /// The day the amount applies on, at the end of that day.
    pub on: Date,
}

/// Why an [`Account`] could not be built.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum AccountError {
    #[error("an account needs a name")]
    EmptyName,
    #[error("the opening balance is in {balance}, but the account is in {account}")]
    OpeningBalanceCurrency {
        account: Currency,
        balance: Currency,
    },
}

/// An account's details: its name, kind, currency and optional opening
/// balance.
///
/// Construction checks them, so every `Account` has a non-blank name with no
/// surrounding whitespace, and an opening balance (if any) in the account's
/// own currency. An account holds one currency; it never mixes amounts in
/// different currencies.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Account {
    name: String,
    kind: AccountKind,
    currency: Currency,
    opening_balance: Option<OpeningBalance>,
}

impl Account {
    /// Builds an account. Whitespace around `name` is trimmed.
    ///
    /// Fails if the name is blank, or if the opening balance is in a
    /// currency other than `currency`.
    pub fn new(
        name: &str,
        kind: AccountKind,
        currency: Currency,
        opening_balance: Option<OpeningBalance>,
    ) -> Result<Self, AccountError> {
        let name = name.trim();
        if name.is_empty() {
            return Err(AccountError::EmptyName);
        }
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

    /// The name, trimmed, as the user typed it otherwise.
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn kind(&self) -> AccountKind {
        self.kind
    }

    pub fn currency(&self) -> Currency {
        self.currency
    }

    /// The opening balance, or `None` if the account has none. `None` is not
    /// the same as a balance of zero: it means no starting point was given.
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
        for name in ["", "   ", "\t\n"] {
            assert_eq!(
                Account::new(name, AccountKind::Cash, gbp(), None),
                Err(AccountError::EmptyName),
                "{name:?}"
            );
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
