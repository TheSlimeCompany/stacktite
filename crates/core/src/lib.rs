//! Stacktite's domain types: money, accounts, transactions, categories and rules.
//!
//! This crate does no I/O. Parsing lives in `stacktite-import` and storage in
//! `stacktite-ledger`.

mod money;

pub use money::{Currency, CurrencyError, Money, MoneyError, ParseAmountError};
