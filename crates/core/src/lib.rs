//! Stacktite's domain types: money, dates, statements, CSV column mappings,
//! accounts, transactions, categories and rules.
//!
//! This crate does no I/O. Parsing lives in `stacktite-import` and storage in
//! `stacktite-ledger`.

mod account;
mod category;
mod csv_mapping;
mod date;
mod money;
mod name;
mod statement;
mod transaction;

pub use account::{Account, AccountError, AccountKind, OpeningBalance};
pub use category::{Category, CategoryError, CategoryName, Swatch};
pub use csv_mapping::{
    AmountColumns, CsvDelimiter, CsvMapping, DateOrder, DecimalSeparator, MoneyOut, PendingMarker,
};
pub use date::{Date, DateError};
pub use money::{Currency, CurrencyError, Money, MoneyError, ParseAmountError};
pub use statement::{Fingerprint, Statement, StatementAccount, StatementError, StatementLine};
pub use transaction::Transaction;
