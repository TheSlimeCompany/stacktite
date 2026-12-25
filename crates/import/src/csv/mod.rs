mod amount;
mod date;
mod guess;

use std::collections::HashMap;

use stacktite_core::{
    AmountColumns, CsvDelimiter, CsvMapping, Currency, Date, Money, MoneyOut, ParseAmountError,
    Statement, StatementAccount, StatementError, StatementLine,
};

pub use amount::AmountError;
pub use guess::{GuessedPart, MappingGuess, guess};

use crate::build_statement;
use crate::text::{DecodeError, TextEncoding, decode};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedCsv {
    pub statement: Statement,
    pub unreadable_rows: Vec<UnreadableRow>,
    pub pending_skipped: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnreadableRow {
    pub line: u64,
    pub fields: Vec<String>,
    pub problem: RowProblem,
}

#[derive(Clone, Debug, thiserror::Error, PartialEq, Eq)]
pub enum RowProblem {
    #[error("the row has {columns} columns, but column {} is mapped", .column + 1)]
    MissingColumn { column: usize, columns: usize },
    #[error("{0:?} is not a date in the mapped order")]
    Date(String),
    #[error(transparent)]
    Amount(#[from] AmountError),
    #[error("both the money-in and the money-out columns are blank")]
    NoAmount,
    #[error("both the money-in and the money-out columns hold an amount")]
    BothAmounts,
    #[error("the {0} column holds amounts of both signs")]
    BothSigns(SplitColumn),
    #[error("transaction id {id:?} is also on line {first_line}")]
    RepeatedTransactionId { id: String, first_line: u64 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SplitColumn {
    MoneyIn,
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

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum CsvError {
    #[error(transparent)]
    Decode(#[from] DecodeError),
    #[error("the mapping uses column {} for both money in and money out", .0 + 1)]
    SameAmountColumns(usize),
    #[error("the file couldn't be read as CSV: {0}")]
    Read(String),
    #[error(transparent)]
    Statement(#[from] StatementError),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CsvPreview {
    pub encoding: TextEncoding,
    pub delimiter: CsvDelimiter,
    pub rows: Vec<PreviewRow>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreviewRow {
    pub line: u64,
    pub blank_rows_before: u64,
    pub fields: Vec<String>,
}

const DETECTION_ROWS: usize = 50;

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
        .collect::<Result<_, _>>()?;
    Ok(CsvPreview {
        encoding: decoded.encoding,
        delimiter,
        rows,
    })
}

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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SampleRow {
    pub line: u64,
    pub fields: Vec<String>,
    pub reading: Reading,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reading {
    Posted(StatementLine),
    Pending(Option<Date>),
    Unreadable(RowProblem),
}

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
            let PreviewRow { line, fields, .. } = row?;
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

enum Row {
    Posted(StatementLine, Option<SplitAmount>),
    Pending(Option<Date>),
}

struct SplitAmount {
    column: SplitColumn,
    text: String,
}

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

    fn usual(self, minor: i64) -> bool {
        match minor.signum() {
            1 => self.positive > self.negative,
            -1 => self.negative > self.positive,
            _ => true,
        }
    }
}

impl ColumnSigns {
    fn count(text: &str, mapping: &CsvMapping, currency: Currency) -> Self {
        let mut signs = ColumnSigns::default();
        for row in rows(text, mapping.delimiter).skip(mapping.header_rows) {
            let Ok(row) = row else { continue };
            if let Ok(Row::Posted(line, Some(split))) = read_row(&row.fields, mapping, currency) {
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

fn negate(amount: Money, text: &str) -> Result<Money, RowProblem> {
    let minor = amount.minor().checked_neg().ok_or_else(|| {
        RowProblem::Amount(AmountError::Money(ParseAmountError::Overflow(
            text.to_owned(),
        )))
    })?;
    Ok(Money::from_minor(minor, amount.currency()))
}

fn rows(
    text: &str,
    delimiter: CsvDelimiter,
) -> impl Iterator<Item = Result<PreviewRow, CsvError>> + '_ {
    let mut reader = ::csv::ReaderBuilder::new()
        .has_headers(false)
        .flexible(true)
        .delimiter(delimiter.byte())
        .from_reader(text.as_bytes());
    let mut record = ::csv::ByteRecord::new();
    let mut lines = LineCounter::new(text);
    let mut next_line = 1;
    std::iter::from_fn(move || {
        loop {
            match reader.read_byte_record(&mut record) {
                Ok(false) => return None,
                Err(error) => return Some(Err(CsvError::Read(error.to_string()))),
                Ok(true) => {
                    let fields: Vec<String> = record
                        .iter()
                        .map(|field| String::from_utf8_lossy(field).into_owned())
                        .collect();
                    if fields.iter().all(|field| field.trim().is_empty()) {
                        continue;
                    }
                    let start = record.position().map_or(0, |position| position.byte());
                    let line = lines.line_at(start);
                    let blank_rows_before = line.saturating_sub(next_line);
                    next_line =
                        line + 1 + fields.iter().map(|field| line_breaks(field)).sum::<u64>();
                    return Some(Ok(PreviewRow {
                        line,
                        blank_rows_before,
                        fields,
                    }));
                }
            }
        }
    })
}

fn line_breaks(text: &str) -> u64 {
    let bytes = text.as_bytes();
    let breaks = bytes
        .iter()
        .enumerate()
        .filter(|&(at, &byte)| match byte {
            b'\n' => true,
            b'\r' => bytes.get(at + 1) != Some(&b'\n'),
            _ => false,
        })
        .count();
    u64::try_from(breaks).unwrap_or(u64::MAX)
}

struct LineCounter<'a> {
    text: &'a [u8],
    offset: usize,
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

fn detect_delimiter(text: &str) -> Result<CsvDelimiter, CsvError> {
    let mut best = (CsvDelimiter::Comma, 0, 0);
    for delimiter in CsvDelimiter::ALL {
        let mut rows_with_width: HashMap<usize, usize> = HashMap::new();
        for row in rows(text, delimiter).take(DETECTION_ROWS) {
            *rows_with_width.entry(row?.fields.len()).or_default() += 1;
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
