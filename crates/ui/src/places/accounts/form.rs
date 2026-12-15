//! The rules of the "Add account" form, apart from GPUI so they can be tested
//! without a window: reading what was typed into an [`Account`], and the
//! sentence each field shows when it can't be read.
//!
//! Every message says what to do next, as the Inputs board asks. Saving the
//! account, and the one rule only the ledger can check (that the name is
//! free), belong to the view.

use stacktite_core::{Account, AccountError, AccountKind, Currency, CurrencyError, Date, Money};
use stacktite_ledger::{AccountBalances, Error as LedgerError, StoredAccount};

use crate::money;

/// The currency the form starts with when there are no accounts yet.
pub const FIRST_CURRENCY: &str = "GBP";

/// What the form's fields hold, as typed.
#[derive(Debug, Clone, Copy)]
pub struct Fields<'a> {
    pub name: &'a str,
    pub kind: AccountKind,
    pub currency: &'a str,
    pub amount: &'a str,
    pub date: &'a str,
}

/// The sentence under each field that can't be read, if any.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Errors {
    pub name: Option<String>,
    pub currency: Option<String>,
    pub amount: Option<String>,
    pub date: Option<String>,
}

impl Errors {
    pub fn is_empty(&self) -> bool {
        self == &Errors::default()
    }

    /// The errors to show while the user types after a failed submit: each
    /// field already showing an error shows its `fresh` one, or none once
    /// fixed. A field without an error isn't judged until the next submit,
    /// so half-typed text never turns red.
    pub fn recheck(&self, fresh: Errors) -> Errors {
        let keep = |shown: &Option<String>, fresh: Option<String>| shown.as_ref().and(fresh);
        Errors {
            name: keep(&self.name, fresh.name),
            currency: keep(&self.currency, fresh.currency),
            amount: keep(&self.amount, fresh.amount),
            date: keep(&self.date, fresh.date),
        }
    }
}

/// Reads the form into an account, or says what is wrong with each field.
///
/// The opening balance is optional, but its amount and its day go
/// together: one without the other is an error on the missing one. When the
/// currency can't be read the amount isn't checked, because its decimal
/// places depend on the currency.
pub fn validate(fields: Fields<'_>) -> Result<Account, Errors> {
    let mut errors = Errors::default();

    let currency = match read_currency(fields.currency) {
        Ok(currency) => Some(currency),
        Err(message) => {
            errors.currency = Some(message);
            None
        }
    };

    let amount_text = fields.amount.trim();
    let date_text = fields.date.trim();
    let amount = match (amount_text.is_empty(), currency) {
        (true, _) | (false, None) => None,
        (false, Some(currency)) => match money::parse_amount(amount_text, currency) {
            Ok(amount) => Some(amount),
            Err(error) => {
                errors.amount = Some(error.to_string());
                None
            }
        },
    };
    let date = if date_text.is_empty() {
        None
    } else {
        match parse_date(date_text) {
            Ok(date) => Some(date),
            Err(message) => {
                errors.date = Some(message);
                None
            }
        }
    };
    if !amount_text.is_empty() && date_text.is_empty() {
        errors.date = Some("Give the day of this balance, such as 30/11/2026.".to_owned());
    }
    if amount_text.is_empty() && !date_text.is_empty() {
        errors.amount = Some("Give the balance on that day, or clear the date.".to_owned());
    }

    let opening_balance = match (amount, date) {
        (Some(amount), Some(on)) => Some(stacktite_core::OpeningBalance { amount, on }),
        _ => None,
    };
    // The name is checked with any currency, so its error shows alongside
    // the others rather than only once they are fixed.
    let checked = Account::new(
        fields.name,
        fields.kind,
        currency.unwrap_or_else(first_currency),
        opening_balance,
    );
    match checked {
        Err(error) => {
            errors.name = Some(name_message(&error));
            Err(errors)
        }
        Ok(_) if !errors.is_empty() => Err(errors),
        Ok(account) => Ok(account),
    }
}

/// The currency typed, in any case and with spaces around it.
fn read_currency(text: &str) -> Result<Currency, String> {
    let text = text.trim();
    Currency::new(text).map_err(|error| match error {
        CurrencyError::Malformed(_) => "Use a three-letter currency code, such as GBP.".to_owned(),
        CurrencyError::Unknown(_) => format!(
            "\u{201c}{}\u{201d} isn\u{2019}t a currency Stacktite knows. \
             Use an ISO code, such as GBP or EUR.",
            text.to_uppercase()
        ),
    })
}

/// The sentence for a name the account refuses. A currency mismatch can't
/// happen here, because the form builds the opening balance in the account's
/// own currency.
fn name_message(error: &AccountError) -> String {
    match error {
        AccountError::EmptyName => "Give the account a name, such as Joint saver.".to_owned(),
        AccountError::HiddenCharacter(c) => format!(
            "The name holds a hidden character, U+{:04X}. Type the name again without it.",
            u32::from(*c)
        ),
        AccountError::OpeningBalanceCurrency { .. } => error.to_string(),
    }
}

/// The sentence under the name when the ledger refuses it because another
/// account already has it, or `None` for any other error.
pub fn duplicate_name_message(error: &LedgerError) -> Option<String> {
    match error {
        LedgerError::DuplicateAccountName { existing, .. } => Some(format!(
            "There\u{2019}s already an account called \u{201c}{existing}\u{201d}. \
             Choose another name."
        )),
        _ => None,
    }
}

/// Reads a day typed as `30/11/2026` (day first, as in Britain) or
/// `2026-11-30`. Day and month may have one digit or two.
pub fn parse_date(text: &str) -> Result<Date, String> {
    let malformed = || "Write the date as 30/11/2026 or 2026-11-30.".to_owned();
    let impossible = || format!("{text} isn\u{2019}t a day in the calendar.");
    if text.contains('-') {
        return Date::from_iso(text).map_err(|error| match error {
            stacktite_core::DateError::Malformed(_) => malformed(),
            _ => impossible(),
        });
    }
    let parts: Vec<&str> = text.split('/').collect();
    let [day, month, year] = parts[..] else {
        return Err(malformed());
    };
    let number = |part: &str, max_len: usize| -> Option<u16> {
        (!part.is_empty() && part.len() <= max_len && part.bytes().all(|b| b.is_ascii_digit()))
            .then(|| part.parse().ok())
            .flatten()
    };
    let (Some(day), Some(month), Some(year)) = (number(day, 2), number(month, 2), number(year, 4))
    else {
        return Err(malformed());
    };
    if year < 1000 {
        return Err(malformed());
    }
    let (Ok(day), Ok(month)) = (u8::try_from(day), u8::try_from(month)) else {
        return Err(impossible());
    };
    Date::new(year, month, day).map_err(|_| impossible())
}

/// GBP, the first account's currency.
fn first_currency() -> Currency {
    Currency::new(FIRST_CURRENCY).expect("GBP is an ISO 4217 currency")
}

/// The currency the form starts with: the most recently added account's,
/// or GBP when there are none. Ids are never reused and only grow, so the
/// highest id is the newest account.
pub fn starting_currency(balances: &AccountBalances) -> Currency {
    balances
        .accounts
        .iter()
        .max_by_key(|account| account.id)
        .map_or_else(first_currency, |account| account.account.currency())
}

/// The same choice from a plain list of accounts: the newest account's
/// currency, or GBP when there are none. The import sheet's new account
/// starts with it.
pub fn newest_currency(accounts: &[StoredAccount]) -> Currency {
    accounts
        .iter()
        .max_by_key(|account| account.id)
        .map_or_else(first_currency, |account| account.account.currency())
}

/// The amount field's placeholder in `currency`: zero with the currency's
/// decimal places, such as "0.00", "0" or "0.000".
pub fn amount_placeholder(currency: Option<Currency>) -> String {
    Money::from_minor(0, currency.unwrap_or_else(first_currency)).to_decimal_string()
}

/// The amount field's prefix for what the currency field holds: the symbol,
/// the code for a currency with no clear symbol, or nothing while the code
/// can't be read.
pub fn amount_prefix(currency_text: &str) -> Option<String> {
    let currency = Currency::new(currency_text.trim()).ok()?;
    Some(
        money::symbol(currency)
            .map(str::to_owned)
            .unwrap_or_else(|| currency.code().to_owned()),
    )
}

/// The currency field's text read as a currency, if it is one.
pub fn currency_of(text: &str) -> Option<Currency> {
    Currency::new(text.trim()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fields<'a>(name: &'a str, currency: &'a str, amount: &'a str, date: &'a str) -> Fields<'a> {
        Fields {
            name,
            kind: AccountKind::Current,
            currency,
            amount,
            date,
        }
    }

    #[test]
    fn reads_an_account_without_an_opening_balance() {
        let account = validate(fields("Everyday", "GBP", "", "")).unwrap();
        assert_eq!(account.name(), "Everyday");
        assert_eq!(account.kind(), AccountKind::Current);
        assert_eq!(account.currency().code(), "GBP");
        assert_eq!(account.opening_balance(), None);
    }

    #[test]
    fn reads_an_opening_balance_in_the_accounts_currency() {
        let account = validate(Fields {
            kind: AccountKind::CreditCard,
            ..fields("  Card ", "eur", "\u{2212}1,204.62", "30/11/2026")
        })
        .unwrap();
        assert_eq!(account.name(), "Card");
        assert_eq!(account.kind(), AccountKind::CreditCard);
        let opening = account.opening_balance().unwrap();
        assert_eq!(opening.amount.minor(), -120_462);
        assert_eq!(opening.amount.currency().code(), "EUR");
        assert_eq!(opening.on, Date::new(2026, 11, 30).unwrap());
    }

    #[test]
    fn accepts_a_currency_code_in_any_case() {
        for code in ["gbp", "Gbp", " GBP ", "jPy"] {
            assert!(validate(fields("A", code, "", "")).is_ok(), "{code:?}");
        }
    }

    #[test]
    fn refuses_an_empty_name_with_a_clear_message() {
        let errors = validate(fields("   ", "GBP", "", "")).unwrap_err();
        assert_eq!(
            errors.name.as_deref(),
            Some("Give the account a name, such as Joint saver.")
        );
        assert_eq!(
            Errors {
                name: None,
                ..errors
            },
            Errors::default()
        );
    }

    #[test]
    fn refuses_a_name_with_a_hidden_character_and_names_it() {
        let errors = validate(fields("Every\u{200b}day", "GBP", "", "")).unwrap_err();
        assert_eq!(
            errors.name.as_deref(),
            Some("The name holds a hidden character, U+200B. Type the name again without it.")
        );
    }

    #[test]
    fn refuses_an_unknown_currency_with_a_clear_message() {
        let errors = validate(fields("Everyday", "xyz", "", "")).unwrap_err();
        assert_eq!(
            errors.currency.as_deref(),
            Some(
                "\u{201c}XYZ\u{201d} isn\u{2019}t a currency Stacktite knows. Use an ISO code, such as GBP or EUR."
            )
        );
    }

    #[test]
    fn refuses_a_currency_that_is_not_three_letters() {
        for code in ["", "GB", "GBPX", "£", "G8P"] {
            let errors = validate(fields("Everyday", code, "", "")).unwrap_err();
            assert_eq!(
                errors.currency.as_deref(),
                Some("Use a three-letter currency code, such as GBP."),
                "{code:?}"
            );
        }
    }

    #[test]
    fn reports_every_field_at_once() {
        let errors = validate(fields("", "XYZ", "12", "31/02/2026")).unwrap_err();
        assert!(errors.name.is_some());
        assert!(errors.currency.is_some());
        assert_eq!(
            errors.date.as_deref(),
            Some("31/02/2026 isn\u{2019}t a day in the calendar.")
        );
        // The amount can't be checked without a currency.
        assert_eq!(errors.amount, None);
    }

    #[test]
    fn an_amount_needs_a_day_and_a_day_needs_an_amount() {
        let errors = validate(fields("A", "GBP", "100", "")).unwrap_err();
        assert_eq!(
            errors.date.as_deref(),
            Some("Give the day of this balance, such as 30/11/2026.")
        );
        let errors = validate(fields("A", "GBP", "", "30/11/2026")).unwrap_err();
        assert_eq!(
            errors.amount.as_deref(),
            Some("Give the balance on that day, or clear the date.")
        );
    }

    #[test]
    fn checks_the_amount_against_the_currencys_decimal_places() {
        let errors = validate(fields("A", "JPY", "10.5", "30/11/2026")).unwrap_err();
        assert_eq!(
            errors.amount.as_deref(),
            Some("JPY has no decimal places. Round the amount.")
        );
        let account = validate(fields("A", "KWD", "1.234", "30/11/2026")).unwrap();
        assert_eq!(account.opening_balance().unwrap().amount.minor(), 1_234);
    }

    #[test]
    fn a_zero_opening_balance_is_kept() {
        let account = validate(fields("A", "GBP", "0", "2026-12-01")).unwrap();
        assert_eq!(account.opening_balance().unwrap().amount.minor(), 0);
    }

    #[test]
    fn rechecking_clears_fixed_fields_and_never_adds_new_errors() {
        let shown = validate(fields("", "XYZ", "", "")).unwrap_err();
        // The name is fixed, the currency is not, and a half-typed amount
        // now lacks its date.
        let fresh = validate(fields("Everyday", "XY", "1", "")).unwrap_err();
        let rechecked = shown.recheck(fresh);
        assert_eq!(rechecked.name, None);
        assert_eq!(
            rechecked.currency.as_deref(),
            Some("Use a three-letter currency code, such as GBP.")
        );
        assert_eq!(rechecked.date, None);
        assert_eq!(rechecked.amount, None);
    }

    #[test]
    fn reads_dates_day_first_or_in_iso_form() {
        let day = Date::new(2026, 3, 4).unwrap();
        for text in ["04/03/2026", "4/3/2026", "2026-03-04"] {
            assert_eq!(parse_date(text), Ok(day), "{text:?}");
        }
    }

    #[test]
    fn refuses_dates_it_cannot_read_or_that_do_not_exist() {
        let malformed = "Write the date as 30/11/2026 or 2026-11-30.";
        for text in [
            "30.11.2026",
            "30/11/26",
            "30/11",
            "2026/11/30",
            "1/1/0999",
            "a/b/c",
        ] {
            assert_eq!(parse_date(text).unwrap_err(), malformed, "{text:?}");
        }
        for text in [
            "31/11/2026",
            "29/02/2026",
            "2026-02-30",
            "0/1/2026",
            "1/13/2026",
        ] {
            assert_eq!(
                parse_date(text).unwrap_err(),
                format!("{text} isn\u{2019}t a day in the calendar."),
                "{text:?}"
            );
        }
    }

    #[test]
    fn the_duplicate_name_message_names_the_existing_account() {
        let error = LedgerError::DuplicateAccountName {
            name: "everyday".to_owned(),
            existing: "Everyday".to_owned(),
        };
        assert_eq!(
            duplicate_name_message(&error).as_deref(),
            Some(
                "There\u{2019}s already an account called \u{201c}Everyday\u{201d}. Choose another name."
            )
        );
        assert_eq!(duplicate_name_message(&LedgerError::EmptyFingerprint), None);
    }

    #[test]
    fn starts_with_gbp_and_then_the_newest_accounts_currency() {
        let ledger = stacktite_ledger::Ledger::open_in_memory().unwrap();
        let currency = |ledger: &stacktite_ledger::Ledger| {
            starting_currency(&ledger.list_account_balances().unwrap().1)
                .code()
                .to_owned()
        };
        assert_eq!(currency(&ledger), "GBP");

        for (name, code) in [("Zebra", "EUR"), ("Apple", "JPY")] {
            let account = validate(fields(name, code, "", "")).unwrap();
            ledger.create_account(&account).unwrap();
        }
        // "Apple" lists first but was added last.
        assert_eq!(currency(&ledger), "JPY");
        assert_eq!(
            newest_currency(&ledger.list_accounts().unwrap().1).code(),
            "JPY"
        );
        assert_eq!(newest_currency(&[]).code(), "GBP");
    }

    #[test]
    fn the_amount_field_shows_the_currencys_symbol_and_decimal_places() {
        assert_eq!(amount_prefix("gbp").as_deref(), Some("£"));
        assert_eq!(amount_prefix("CHF").as_deref(), Some("CHF"));
        assert_eq!(amount_prefix("XY"), None);
        assert_eq!(amount_placeholder(currency_of("JPY")), "0");
        assert_eq!(amount_placeholder(currency_of("KWD")), "0.000");
        assert_eq!(amount_placeholder(None), "0.00");
    }
}
