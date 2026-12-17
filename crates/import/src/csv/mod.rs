//! Reads bank CSV exports with a [`CsvMapping`] that says which column is
//! which.
//!
//! [`preview`] shows a file's first rows before there is a mapping, so the
//! import sheet can ask the user which column holds what, and [`sample`]
//! shows how a mapping reads them while the user builds it. [`parse`] then
//! reads the whole file with that mapping into a [`Statement`]. All three
//! split rows the same way, and [`sample`] and [`parse`] read them the same
//! way, so what the sheet shows is what is imported.
//!
//! Bank files are untrusted, so nothing here panics on bad input. A row that
//! doesn't fit the mapping, such as a footer total or a line of junk, is
//! returned as an [`UnreadableRow`] beside the good lines, with its line
//! number, and the rest of the file is still read. Nothing is dropped
//! without a word except blank rows and the header rows the mapping skips.
//!
//! What this hands to the statement is part of the fingerprint format
//! (ADR-0003): which column is the payee and how it is decoded decides the
//! fingerprint. `produces_the_recorded_fingerprints` in the tests holds the
//! recorded output; never change its expected values.

mod amount;
mod date;

use std::collections::HashMap;

use stacktite_core::{
    AmountColumns, CsvDelimiter, CsvMapping, Currency, Date, Money, MoneyOut, ParseAmountError,
    Statement, StatementAccount, StatementError, StatementLine,
};

pub use amount::AmountError;

use crate::build_statement;
use crate::text::{DecodeError, TextEncoding, decode};

/// What [`parse`] read from a CSV file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedCsv {
    /// The posted lines that fit the mapping, in file order. CSV files don't
    /// state the account's details, so its account is empty.
    pub statement: Statement,
    /// The rows that didn't fit the mapping, in file order. None of them is
    /// in the statement.
    pub unreadable_rows: Vec<UnreadableRow>,
    /// How many lines the file marked as pending. They are not in the
    /// statement: Stacktite imports posted lines only.
    pub pending_skipped: usize,
}

/// A row of a CSV file that couldn't be read as a transaction.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnreadableRow {
    /// The line of the file the row starts on, counting from 1. A row with a
    /// line break inside a quoted field spans more than one line.
    pub line: u64,
    /// The row's fields as the file holds them, for the preview to show.
    pub fields: Vec<String>,
    /// Why the row couldn't be read.
    pub problem: RowProblem,
}

/// Why a row of a CSV file couldn't be read as a transaction.
#[derive(Clone, Debug, thiserror::Error, PartialEq, Eq)]
pub enum RowProblem {
    /// The row is too short for a column the mapping reads.
    #[error("the row has {columns} columns, but column {} is mapped", .column + 1)]
    MissingColumn {
        /// The mapped column, counted from 0.
        column: usize,
        /// How many columns the row has.
        columns: usize,
    },
    /// The date column doesn't hold a date in the mapped order.
    #[error("{0:?} is not a date in the mapped order")]
    Date(String),
    /// An amount column doesn't hold an amount the mapping can read.
    #[error(transparent)]
    Amount(#[from] AmountError),
    /// With money in and money out in separate columns, both are blank.
    #[error("both the money-in and the money-out columns are blank")]
    NoAmount,
    /// With money in and money out in separate columns, both hold an amount
    /// other than zero, so the row's amount is ambiguous.
    #[error("both the money-in and the money-out columns hold an amount")]
    BothAmounts,
    /// With money in and money out in separate columns, the row's amount
    /// has a different sign from most of the others in its column, or the
    /// column has as many of each sign. The file then doesn't say which way
    /// this amount went: it may be a refund written as a negative money-out
    /// amount, or the usual money out.
    #[error("the {0} column holds amounts of both signs")]
    BothSigns(SplitColumn),
    /// An earlier row of the file has the same transaction id. Only the
    /// first is kept: the ledger would otherwise take this one as already
    /// imported (ADR-0003, rule 1) without a word.
    #[error("transaction id {id:?} is also on line {first_line}")]
    RepeatedTransactionId {
        /// The repeated id.
        id: String,
        /// The line of the row that was kept.
        first_line: u64,
    },
}

/// One of the two amount columns of [`AmountColumns::Split`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SplitColumn {
    /// The column holding money into the account.
    MoneyIn,
    /// The column holding money out of the account.
    MoneyOut,
}

impl std::fmt::Display for SplitColumn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            SplitColumn::MoneyIn => "money-in",
            SplitColumn::MoneyOut => "money-out",
        })
    }
}

/// Why a CSV file couldn't be read at all.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum CsvError {
    /// The file's bytes aren't text in a supported encoding.
    #[error(transparent)]
    Decode(#[from] DecodeError),
    /// The mapping contradicts itself.
    #[error("the mapping uses column {} for both money in and money out", .0 + 1)]
    SameAmountColumns(usize),
    /// The CSV reader failed. It reads from memory, so this is not expected.
    #[error("the file couldn't be read as CSV: {0}")]
    Read(String),
    /// The lines couldn't form a statement. Lines read with one currency
    /// always can, so this is not expected.
    #[error(transparent)]
    Statement(#[from] StatementError),
}

/// The first rows of a CSV file, read without a mapping.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CsvPreview {
    /// The encoding the file was read in.
    pub encoding: TextEncoding,
    /// The delimiter the rows were split on: the one asked for, or the one
    /// detected.
    pub delimiter: CsvDelimiter,
    /// The rows, blank rows left out, as [`CsvMapping::header_rows`] counts
    /// them.
    pub rows: Vec<PreviewRow>,
}

/// One row of a [`CsvPreview`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreviewRow {
    /// The line of the file the row starts on, counting from 1.
    pub line: u64,
    /// The row's fields, unquoted, as the file holds them.
    pub fields: Vec<String>,
}

/// How many rows [`detect_delimiter`] reads to choose a delimiter.
const DETECTION_ROWS: usize = 50;

/// Reads up to `max_rows` rows from the start of a CSV file, so the import
/// sheet can show them while the user builds a mapping.
///
/// With no `delimiter`, the delimiter is detected: the one that splits the
/// most of the first rows into the same number of fields, more than one,
/// with ties going to the one that gives more fields, then to comma,
/// semicolon and tab in that order. Fails only if the file isn't text.
pub fn preview(
    bytes: &[u8],
    delimiter: Option<CsvDelimiter>,
    max_rows: usize,
) -> Result<CsvPreview, CsvError> {
    let decoded = decode(bytes)?;
    let delimiter = match delimiter {
        Some(delimiter) => delimiter,
        None => detect_delimiter(&decoded.text)?,
    };
    let rows = rows(&decoded.text, delimiter)
        .take(max_rows)
        .map(|row| row.map(|(line, fields)| PreviewRow { line, fields }))
        .collect::<Result<_, _>>()?;
    Ok(CsvPreview {
        encoding: decoded.encoding,
        delimiter,
        rows,
    })
}

/// Reads a whole CSV file with `mapping`, giving every amount in `currency`,
/// the currency of the account it is imported into.
///
/// Blank rows and the mapping's header rows are skipped. Rows the file marks
/// as pending are skipped and counted. Every other row becomes a statement
/// line or an [`UnreadableRow`]; one bad row never stops the rest of the
/// file from being read.
///
/// Each line's payee, memo and transaction id are trimmed of surrounding
/// whitespace and otherwise kept as the file wrote them. A blank memo or
/// transaction id gives `None`. When two rows have the same transaction id,
/// the first is kept and the later one is reported.
///
/// Fails only if the file isn't text or the mapping contradicts itself.
pub fn parse(
    bytes: &[u8],
    mapping: &CsvMapping,
    currency: Currency,
) -> Result<ParsedCsv, CsvError> {
    check_mapping(mapping)?;
    let decoded = decode(bytes)?;

    let mut lines = Vec::new();
    let mut unreadable_rows = Vec::new();
    let mut pending_skipped = 0;
    for row in readings(&decoded.text, mapping, currency) {
        let SampleRow {
            line,
            fields,
            reading,
        } = row?;
        match reading {
            Reading::Posted(statement_line) => lines.push(statement_line),
            Reading::Pending(_) => pending_skipped += 1,
            Reading::Unreadable(problem) => unreadable_rows.push(UnreadableRow {
                line,
                fields,
                problem,
            }),
        }
    }

    Ok(ParsedCsv {
        statement: build_statement(StatementAccount::default(), lines)?,
        unreadable_rows,
        pending_skipped,
    })
}

/// One row of a CSV file as [`parse`] reads it, with where it is in the
/// file. [`sample`] returns these.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SampleRow {
    /// The line of the file the row starts on, counting from 1.
    pub line: u64,
    /// The row's fields as the file holds them.
    pub fields: Vec<String>,
    /// What the row turned out to be.
    pub reading: Reading,
}

/// What one row of a CSV file turned out to be when read with a mapping.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reading {
    /// A posted line, as the statement would hold it.
    Posted(StatementLine),
    /// A line the file marks as pending, which is never imported, with its
    /// date if the date column holds one in the mapped order. Banks often
    /// leave it blank.
    Pending(Option<Date>),
    /// A row that doesn't fit the mapping, and why.
    Unreadable(RowProblem),
}

/// Reads up to `max_rows` rows after the mapping's header rows, exactly as
/// [`parse`] would read them, so the import sheet can show how a mapping
/// reads the file while the user builds it.
///
/// Blank rows are skipped and not counted. A transaction id repeated within
/// the rows read is reported as [`parse`] reports it. Fails only if the
/// file isn't text or the mapping contradicts itself.
pub fn sample(
    bytes: &[u8],
    mapping: &CsvMapping,
    currency: Currency,
    max_rows: usize,
) -> Result<Vec<SampleRow>, CsvError> {
    check_mapping(mapping)?;
    let decoded = decode(bytes)?;
    readings(&decoded.text, mapping, currency)
        .take(max_rows)
        .collect()
}

/// How many rows a CSV file holds when split on `delimiter`, blank rows
/// left out, header rows included: the number [`CsvMapping::header_rows`]
/// and the rows to import come out of. Fails only if the file isn't text.
pub fn count_rows(bytes: &[u8], delimiter: CsvDelimiter) -> Result<usize, CsvError> {
    let decoded = decode(bytes)?;
    rows(&decoded.text, delimiter).try_fold(0, |count, row| row.map(|_| count + 1))
}

fn check_mapping(mapping: &CsvMapping) -> Result<(), CsvError> {
    match mapping.amount {
        AmountColumns::Split {
            money_in,
            money_out,
        } if money_in == money_out => Err(CsvError::SameAmountColumns(money_in)),
        _ => Ok(()),
    }
}

/// Every row of `text` after the mapping's header rows, read with the
/// mapping. A transaction id already seen on an earlier row makes the row
/// unreadable, so only the first is kept.
///
/// Split amount columns are read by column, not by sign: whichever way the
/// file writes them, money in becomes positive and money out negative. The
/// sign a column usually has is counted over the whole file first, so a
/// sample of the first rows marks the same rows as [`parse`] does.
fn readings<'a>(
    text: &'a str,
    mapping: &'a CsvMapping,
    currency: Currency,
) -> impl Iterator<Item = Result<SampleRow, CsvError>> + 'a {
    let signs = match mapping.amount {
        AmountColumns::Signed(_) => ColumnSigns::default(),
        AmountColumns::Split { .. } => ColumnSigns::count(text, mapping, currency),
    };
    let mut first_line_of_id: HashMap<String, u64> = HashMap::new();
    rows(text, mapping.delimiter)
        .skip(mapping.header_rows)
        .map(move |row| {
            let (line, fields) = row?;
            let read = read_row(&fields, mapping, currency).and_then(|row| match row {
                Row::Posted(statement_line, split) => signs
                    .settle(statement_line, split)
                    .map(|statement_line| Row::Posted(statement_line, None)),
                pending => Ok(pending),
            });
            let reading = match read {
                Ok(Row::Pending(posted)) => Reading::Pending(posted),
                Ok(Row::Posted(statement_line, _)) => match &statement_line.bank_transaction_id {
                    Some(id) => match first_line_of_id.get(id) {
                        Some(&first_line) => {
                            Reading::Unreadable(RowProblem::RepeatedTransactionId {
                                id: id.clone(),
                                first_line,
                            })
                        }
                        None => {
                            first_line_of_id.insert(id.clone(), line);
                            Reading::Posted(statement_line)
                        }
                    },
                    None => Reading::Posted(statement_line),
                },
                Err(problem) => Reading::Unreadable(problem),
            };
            Ok(SampleRow {
                line,
                fields,
                reading,
            })
        })
}

/// What one row of a file turned out to be.
enum Row {
    /// A posted line. With split amount columns, its amount is as the file
    /// writes it until [`ColumnSigns::settle`] turns it the right way round.
    Posted(StatementLine, Option<SplitAmount>),
    Pending(Option<Date>),
}

/// Which split amount column a line's amount came from, and its text there.
struct SplitAmount {
    column: SplitColumn,
    text: String,
}

/// How many amounts of each sign each split amount column holds.
#[derive(Clone, Copy, Debug, Default)]
struct ColumnSigns {
    money_in: SignCount,
    money_out: SignCount,
}

#[derive(Clone, Copy, Debug, Default)]
struct SignCount {
    positive: usize,
    negative: usize,
}

impl SignCount {
    fn add(&mut self, minor: i64) {
        match minor.signum() {
            1 => self.positive += 1,
            -1 => self.negative += 1,
            _ => {}
        }
    }

    /// Whether an amount of this sign is what the column usually holds.
    fn usual(self, minor: i64) -> bool {
        match minor.signum() {
            1 => self.positive > self.negative,
            -1 => self.negative > self.positive,
            _ => true,
        }
    }
}

impl ColumnSigns {
    /// Counts the signs of the amounts in every row of `text` that reads as
    /// a posted line. Rows that can't be read don't count.
    fn count(text: &str, mapping: &CsvMapping, currency: Currency) -> Self {
        let mut signs = ColumnSigns::default();
        for row in rows(text, mapping.delimiter).skip(mapping.header_rows) {
            let Ok((_, fields)) = row else { continue };
            if let Ok(Row::Posted(line, Some(split))) = read_row(&fields, mapping, currency) {
                let count = match split.column {
                    SplitColumn::MoneyIn => &mut signs.money_in,
                    SplitColumn::MoneyOut => &mut signs.money_out,
                };
                count.add(line.amount.minor());
            }
        }
        signs
    }

    fn of(&self, column: SplitColumn) -> SignCount {
        match column {
            SplitColumn::MoneyIn => self.money_in,
            SplitColumn::MoneyOut => self.money_out,
        }
    }

    /// `line` with its amount made positive if it came from the money-in
    /// column and negative if from money out, or why it can't be.
    fn settle(
        &self,
        mut line: StatementLine,
        split: Option<SplitAmount>,
    ) -> Result<StatementLine, RowProblem> {
        let Some(SplitAmount { column, text }) = split else {
            return Ok(line);
        };
        let minor = line.amount.minor();
        if !self.of(column).usual(minor) {
            return Err(RowProblem::BothSigns(column));
        }
        let money_out = column == SplitColumn::MoneyOut;
        if minor != 0 && (minor > 0) == money_out {
            line.amount = negate(line.amount, &text)?;
        }
        Ok(line)
    }
}

fn read_row(
    fields: &[String],
    mapping: &CsvMapping,
    currency: Currency,
) -> Result<Row, RowProblem> {
    let cell = |column: usize| {
        fields
            .get(column)
            .map(|field| field.trim())
            .ok_or(RowProblem::MissingColumn {
                column,
                columns: fields.len(),
            })
    };
    let optional_cell = |column: Option<usize>| -> Result<Option<String>, RowProblem> {
        match column {
            Some(column) => Ok(Some(cell(column)?)
                .filter(|text| !text.is_empty())
                .map(str::to_owned)),
            None => Ok(None),
        }
    };

    // Pending lines are checked first: banks often leave their date or
    // amount blank, and they are skipped whatever else they hold.
    if let Some(pending) = &mapping.pending
        && cell(pending.column)?.to_lowercase() == pending.value.trim().to_lowercase()
    {
        let posted = fields
            .get(mapping.date_column)
            .and_then(|text| date::parse_date(text.trim(), mapping.date_order));
        return Ok(Row::Pending(posted));
    }

    let date_text = cell(mapping.date_column)?;
    let posted = date::parse_date(date_text, mapping.date_order)
        .ok_or_else(|| RowProblem::Date(date_text.to_owned()))?;
    let (amount, split) = match mapping.amount {
        AmountColumns::Signed(column) => {
            let text = cell(column)?;
            let amount = read_amount(text, mapping, currency)?;
            let amount = match mapping.money_out {
                MoneyOut::Negative => amount,
                MoneyOut::Positive => negate(amount, text)?,
            };
            (amount, None)
        }
        AmountColumns::Split {
            money_in,
            money_out,
        } => {
            let in_text = cell(money_in)?;
            let out_text = cell(money_out)?;
            let money_in = optional_amount(in_text, mapping, currency)?;
            let money_out = optional_amount(out_text, mapping, currency)?;
            let (amount, column, text) = match (money_in, money_out) {
                (None, None) => return Err(RowProblem::NoAmount),
                (Some(only), None) => (only, SplitColumn::MoneyIn, in_text),
                (None, Some(only)) => (only, SplitColumn::MoneyOut, out_text),
                (Some(money_in), Some(money_out)) => match (money_in.minor(), money_out.minor()) {
                    (_, 0) => (money_in, SplitColumn::MoneyIn, in_text),
                    (0, _) => (money_out, SplitColumn::MoneyOut, out_text),
                    _ => return Err(RowProblem::BothAmounts),
                },
            };
            let split = SplitAmount {
                column,
                text: text.to_owned(),
            };
            (amount, Some(split))
        }
    };

    Ok(Row::Posted(
        StatementLine {
            posted,
            amount,
            payee: cell(mapping.payee_column)?.to_owned(),
            memo: optional_cell(mapping.memo_column)?,
            bank_transaction_id: optional_cell(mapping.transaction_id_column)?,
        },
        split,
    ))
}

fn read_amount(text: &str, mapping: &CsvMapping, currency: Currency) -> Result<Money, RowProblem> {
    Ok(amount::parse_amount(
        text,
        mapping.decimal_separator,
        currency,
    )?)
}

/// The amount in a cell of a split amount column, or `None` if it is blank.
fn optional_amount(
    text: &str,
    mapping: &CsvMapping,
    currency: Currency,
) -> Result<Option<Money>, RowProblem> {
    if text.is_empty() {
        return Ok(None);
    }
    read_amount(text, mapping, currency).map(Some)
}

/// `amount` with its sign turned round, for a file that writes money out as
/// positive. Fails only for the one amount whose negation doesn't fit.
fn negate(amount: Money, text: &str) -> Result<Money, RowProblem> {
    let minor = amount.minor().checked_neg().ok_or_else(|| {
        RowProblem::Amount(AmountError::Money(ParseAmountError::Overflow(
            text.to_owned(),
        )))
    })?;
    Ok(Money::from_minor(minor, amount.currency()))
}

/// Every row of `text` that holds anything but whitespace, with the line it
/// starts on and its fields unquoted but not trimmed.
fn rows(
    text: &str,
    delimiter: CsvDelimiter,
) -> impl Iterator<Item = Result<(u64, Vec<String>), CsvError>> + '_ {
    let mut reader = ::csv::ReaderBuilder::new()
        .has_headers(false)
        .flexible(true)
        .delimiter(delimiter.byte())
        .from_reader(text.as_bytes());
    let mut record = ::csv::ByteRecord::new();
    let mut lines = LineCounter::new(text);
    std::iter::from_fn(move || {
        loop {
            match reader.read_byte_record(&mut record) {
                Ok(false) => return None,
                Err(error) => return Some(Err(CsvError::Read(error.to_string()))),
                Ok(true) => {
                    // The text was valid UTF-8 and every delimiter and quote
                    // is ASCII, so each field is too; lossy conversion only
                    // keeps that from ever being a panic.
                    let fields: Vec<String> = record
                        .iter()
                        .map(|field| String::from_utf8_lossy(field).into_owned())
                        .collect();
                    if fields.iter().all(|field| field.trim().is_empty()) {
                        continue;
                    }
                    let start = record.position().map_or(0, |position| position.byte());
                    return Some(Ok((lines.line_at(start), fields)));
                }
            }
        }
    })
}

/// Finds the line a row starts on from the byte offset the CSV reader gives
/// for it.
///
/// The reader's own line numbers lag behind on files with CRLF line
/// endings, so they aren't used. Its byte offset may point at the end of
/// the line before, or at blank lines the reader skipped; line endings at
/// the offset are stepped over first, so the row's own first line is
/// counted. A line ends at LF, CRLF or a lone CR, as the reader takes them.
struct LineCounter<'a> {
    text: &'a [u8],
    /// How far the text has been counted.
    offset: usize,
    /// The line `offset` is on, counting from 1.
    line: u64,
}

impl<'a> LineCounter<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            text: text.as_bytes(),
            offset: 0,
            line: 1,
        }
    }

    /// The line of the first byte at or after `offset` that isn't a line
    /// ending. Offsets must not go backwards between calls.
    fn line_at(&mut self, offset: u64) -> u64 {
        let mut target = usize::try_from(offset)
            .unwrap_or(usize::MAX)
            .min(self.text.len());
        while self
            .text
            .get(target)
            .is_some_and(|b| matches!(b, b'\r' | b'\n'))
        {
            target += 1;
        }
        while self.offset < target {
            let ends_line = match self.text[self.offset] {
                b'\n' => true,
                b'\r' => self.text.get(self.offset + 1) != Some(&b'\n'),
                _ => false,
            };
            if ends_line {
                self.line += 1;
            }
            self.offset += 1;
        }
        self.line
    }
}

/// The delimiter that splits the most of the file's first rows into the
/// same number of fields, more than one. See [`preview`] for the ties. A
/// file no delimiter splits is taken to be comma separated.
fn detect_delimiter(text: &str) -> Result<CsvDelimiter, CsvError> {
    let mut best = (CsvDelimiter::Comma, 0, 0);
    for delimiter in CsvDelimiter::ALL {
        let mut rows_with_width: HashMap<usize, usize> = HashMap::new();
        for row in rows(text, delimiter).take(DETECTION_ROWS) {
            *rows_with_width.entry(row?.1.len()).or_default() += 1;
        }
        let (width, rows) = rows_with_width
            .into_iter()
            .filter(|&(width, _)| width > 1)
            .max_by_key(|&(width, rows)| (rows, width))
            .unwrap_or((0, 0));
        if (rows, width) > (best.1, best.2) {
            best = (delimiter, rows, width);
        }
    }
    Ok(best.0)
}

#[cfg(test)]
mod tests;
