//! CSV column mappings: which column of a bank's CSV export holds what, and
//! how the bank writes its dates and amounts.
//!
//! Every bank lays out its CSV differently, so a CSV file can't be read
//! without a mapping. The import sheet fills one in, `stacktite-import` reads
//! the file with it, and the ledger remembers each account's mapping for
//! next time. This module only describes a mapping: it reads no files and
//! parses no text.

/// How to read one bank's CSV export.
///
/// Columns are numbered from 0, as the import sheet's preview lists them.
/// Each column a mapping names must exist in a row for that row to be read;
/// a row that is too short is reported, not guessed at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CsvMapping {
    /// The character between fields.
    pub delimiter: CsvDelimiter,
    /// How many rows at the top of the file are not transactions, such as a
    /// row of column titles or a few lines about the account. Blank rows are
    /// not counted, just as the preview does not show them.
    pub header_rows: usize,
    /// The column holding the posted date.
    pub date_column: usize,
    /// The order of the day, month and year in the date column.
    pub date_order: DateOrder,
    /// Which column or columns hold the amount.
    pub amount: AmountColumns,
    /// Whether the file writes money out as a negative or a positive number,
    /// in a single amount column. Split columns don't use it.
    pub money_out: MoneyOut,
    /// The character between the whole and fractional parts of an amount.
    pub decimal_separator: DecimalSeparator,
    /// The column holding who was paid or who paid.
    pub payee_column: usize,
    /// The column holding a further description, if the file has one.
    pub memo_column: Option<usize>,
    /// The column that marks lines as pending, if the file has one. Pending
    /// lines are never imported.
    pub pending: Option<PendingMarker>,
    /// The column holding the bank's own id for each transaction, if the file
    /// has one. Most CSV exports don't.
    pub transaction_id_column: Option<usize>,
}

/// The character between fields of a CSV file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CsvDelimiter {
    /// `,`, the usual choice in the UK and US.
    Comma,
    /// `;`, common where the comma is the decimal separator.
    Semicolon,
    /// A tab character.
    Tab,
}

impl CsvDelimiter {
    /// Every delimiter Stacktite reads, in the order a tie between them is
    /// settled when one is detected.
    pub const ALL: [CsvDelimiter; 3] = [
        CsvDelimiter::Comma,
        CsvDelimiter::Semicolon,
        CsvDelimiter::Tab,
    ];

    /// The delimiter as the single byte a CSV reader splits on.
    pub fn byte(self) -> u8 {
        match self {
            CsvDelimiter::Comma => b',',
            CsvDelimiter::Semicolon => b';',
            CsvDelimiter::Tab => b'\t',
        }
    }
}

/// The order of the day, month and year in a date such as `03/04/2026`.
///
/// The separator between the parts doesn't matter, and the month may be
/// written as a number or an English name (`03 Apr 2026`), so the order is
/// all a mapping needs to say.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DateOrder {
    /// Day, month, year: `03/04/2026` is 3 April 2026.
    DayMonthYear,
    /// Month, day, year: `04/03/2026` is 3 April 2026.
    MonthDayYear,
    /// Year, month, day: `2026-04-03` is 3 April 2026.
    YearMonthDay,
}

/// Where a CSV file puts the amount.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AmountColumns {
    /// One column holds every amount, signed.
    Signed(usize),
    /// Money in and money out have a column each, and a row fills one of
    /// them. They are read by column, not by sign: an amount in the money-out
    /// column is money out whether the bank writes it as `4.50` or `-4.50`.
    Split {
        /// The column holding money into the account.
        money_in: usize,
        /// The column holding money out of the account.
        money_out: usize,
    },
}

/// How a CSV file writes money out of the account.
///
/// Stacktite's own amounts are always negative for money out; this says
/// whether the file's need turning round. Only [`AmountColumns::Signed`]
/// uses it: with split columns, the column says which way the money went.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MoneyOut {
    /// Money out is negative, as Stacktite writes it: a £4.50 coffee is
    /// `-4.50`.
    Negative,
    /// Money out is positive, as many credit card exports write it: a £4.50
    /// coffee is `4.50`, and a repayment is negative.
    Positive,
}

/// The character between the whole and fractional parts of an amount.
///
/// The other of `.` and `,` is then read as a thousands separator, as are
/// spaces and `'`. Thousands separators are only accepted between groups of
/// three digits, so a file read with the wrong decimal separator is
/// reported row by row rather than imported a hundred times too large.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DecimalSeparator {
    /// `1,234.56`.
    Point,
    /// `1.234,56`.
    Comma,
}

/// A column that marks some lines as pending, and the value that does it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingMarker {
    /// The column holding each line's status.
    pub column: usize,
    /// The status that marks a line as pending, such as `Pending`. Compared
    /// after trimming both, ignoring case.
    pub value: String,
}
