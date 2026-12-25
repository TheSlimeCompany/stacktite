mod titles;

use std::collections::HashSet;

use stacktite_core::{
    AmountColumns, CsvDelimiter, CsvMapping, Currency, DateOrder, DecimalSeparator, MoneyOut,
    PendingMarker,
};

use super::amount::{AmountError, parse_amount};
use super::date::parse_date;
use super::{PreviewRow, rows};
use crate::text::decode;
use titles::{Title, means_pending, read_title};

const GUESS_ROWS: usize = 1000;
const MAX_COLUMNS: usize = 100;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MappingGuess {
    pub mapping: CsvMapping,
    pub unsure: Vec<GuessedPart>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GuessedPart {
    HeaderRows,
    DateColumn,
    DateOrder,
    AmountColumns,
    MoneyOut,
    DecimalSeparator,
    PayeeColumn,
    Pending,
    TransactionIdColumn,
}

pub fn guess(bytes: &[u8], currency: Currency) -> Option<MappingGuess> {
    let decoded = decode(bytes).ok()?;
    let mut best: Option<(usize, MappingGuess)> = None;
    for delimiter in CsvDelimiter::ALL {
        let Some((readable, guess)) = guess_delimited(&decoded.text, delimiter, currency) else {
            continue;
        };
        if best.as_ref().is_none_or(|(most, _)| readable > *most) {
            best = Some((readable, guess));
        }
    }
    best.map(|(_, guess)| guess)
}

struct Choice<T> {
    value: T,
    sure: bool,
}

impl<T> Choice<T> {
    fn sure(value: T) -> Self {
        Choice { value, sure: true }
    }

    fn unsure(value: T) -> Self {
        Choice { value, sure: false }
    }

    fn settle(self, part: GuessedPart, unsure: &mut Vec<GuessedPart>) -> T {
        if !self.sure {
            unsure.push(part);
        }
        self.value
    }
}

fn guess_delimited(
    text: &str,
    delimiter: CsvDelimiter,
    currency: Currency,
) -> Option<(usize, MappingGuess)> {
    let rows: Vec<PreviewRow> = rows(text, delimiter)
        .take(GUESS_ROWS)
        .collect::<Result<_, _>>()
        .ok()?;
    let table = Table::new(&rows, currency);
    let mut unsure = Vec::new();

    let date_column = table
        .date_column()?
        .settle(GuessedPart::DateColumn, &mut unsure);
    let date_order = table
        .date_order(date_column)
        .settle(GuessedPart::DateOrder, &mut unsure);
    let dated: Vec<usize> = table
        .body()
        .filter(|&row| parse_date(table.cell(row, date_column), date_order).is_some())
        .collect();

    let amount = table
        .amount_columns(&dated, date_column)?
        .settle(GuessedPart::AmountColumns, &mut unsure);
    let amount_columns = match amount {
        AmountColumns::Signed(column) => vec![column],
        AmountColumns::Split {
            money_in,
            money_out,
        } => vec![money_in, money_out],
    };
    let decimal_separator = table
        .decimal_separator(&dated, &amount_columns)
        .settle(GuessedPart::DecimalSeparator, &mut unsure);
    let money_out = table
        .money_out(&dated, amount)
        .settle(GuessedPart::MoneyOut, &mut unsure);

    let readable: Vec<usize> = dated
        .iter()
        .copied()
        .filter(|&row| {
            amount_columns
                .iter()
                .any(|&column| table.is_amount(table.cell(row, column)))
        })
        .collect();
    let header_rows = table
        .header_rows(&readable, date_column, &amount_columns)?
        .settle(GuessedPart::HeaderRows, &mut unsure);

    let mut used = amount_columns;
    used.push(date_column);
    let pending = table
        .pending(&used)
        .settle(GuessedPart::Pending, &mut unsure);
    used.extend(pending.as_ref().map(|pending| pending.column));
    let transaction_id_column = table
        .transaction_id_column(&dated, &used)
        .settle(GuessedPart::TransactionIdColumn, &mut unsure);
    used.extend(transaction_id_column);
    let payee_column = table
        .payee_column(&dated, &used)?
        .settle(GuessedPart::PayeeColumn, &mut unsure);
    used.push(payee_column);

    let mapping = CsvMapping {
        delimiter,
        header_rows,
        date_column,
        date_order,
        amount,
        money_out,
        decimal_separator,
        payee_column,
        memo_column: table.memo_column(&used),
        pending,
        transaction_id_column,
    };
    Some((readable.len(), MappingGuess { mapping, unsure }))
}

struct Table<'a> {
    rows: Vec<Vec<&'a str>>,
    width: usize,
    title_row: Option<usize>,
    titles: Vec<Option<Title>>,
    currency: Currency,
}

impl<'a> Table<'a> {
    fn new(rows: &'a [PreviewRow], currency: Currency) -> Self {
        let rows: Vec<Vec<&str>> = rows
            .iter()
            .map(|row| {
                row.fields
                    .iter()
                    .take(MAX_COLUMNS)
                    .map(|field| field.trim())
                    .collect()
            })
            .collect();
        let width = rows.iter().map(Vec::len).max().unwrap_or(0);
        let (title_row, mut titles) = match find_titles(&rows, currency) {
            Some((row, titles)) => (Some(row), titles),
            None => (None, Vec::new()),
        };
        titles.resize(width, None);
        Table {
            rows,
            width,
            title_row,
            titles,
            currency,
        }
    }

    fn cell(&self, row: usize, column: usize) -> &'a str {
        self.rows[row].get(column).copied().unwrap_or_default()
    }

    fn body(&self) -> std::ops::Range<usize> {
        self.title_row.map_or(0, |row| row + 1)..self.rows.len()
    }

    fn filled(&self, rows: &[usize], column: usize) -> Vec<&'a str> {
        rows.iter()
            .map(|&row| self.cell(row, column))
            .filter(|cell| !cell.is_empty())
            .collect()
    }

    fn titled(&self, title: Title) -> impl Iterator<Item = usize> + '_ {
        (0..self.width).filter(move |&column| self.titles[column] == Some(title))
    }

    fn date_column(&self) -> Option<Choice<usize>> {
        let dates: Vec<usize> = (0..self.width)
            .map(|column| {
                self.body()
                    .filter(|&row| is_date(self.cell(row, column)))
                    .count()
            })
            .collect();
        let most = dates.iter().copied().max().filter(|&most| most > 0)?;
        let titled = [Title::PostedDate, Title::Date, Title::OtherDate]
            .into_iter()
            .find_map(|title| {
                self.titled(title)
                    .find(|&column| dates[column] > 0 && dates[column] * 2 >= most)
            });
        if let Some(column) = titled {
            return Some(Choice::sure(column));
        }
        let column = dates.iter().position(|&count| count == most)?;
        let rivals = dates.iter().filter(|&&count| count * 2 >= most).count();
        Some(Choice {
            value: column,
            sure: rivals == 1,
        })
    }

    fn date_order(&self, column: usize) -> Choice<DateOrder> {
        let usual = if self.currency.code() == "USD" {
            [DateOrder::MonthDayYear, DateOrder::DayMonthYear]
        } else {
            [DateOrder::DayMonthYear, DateOrder::MonthDayYear]
        };
        let rows_read = |order| -> HashSet<usize> {
            self.body()
                .filter(|&row| parse_date(self.cell(row, column), order).is_some())
                .collect()
        };
        let mut best = (usual[0], rows_read(usual[0]));
        let mut others = Vec::new();
        for order in [usual[1], DateOrder::YearMonthDay] {
            let read = rows_read(order);
            if read.len() > best.1.len() {
                others.push(std::mem::replace(&mut best, (order, read)).1);
            } else {
                others.push(read);
            }
        }
        let (value, read) = best;
        Choice {
            value,
            sure: others
                .iter()
                .all(|other| other.len() < read.len() && other.is_subset(&read)),
        }
    }

    fn amount_columns(&self, dated: &[usize], date_column: usize) -> Option<Choice<AmountColumns>> {
        let money_in = self.titled(Title::MoneyIn).next();
        let money_out = self.titled(Title::MoneyOut).next();
        if let (Some(money_in), Some(money_out)) = (money_in, money_out) {
            let blank = |column| self.filled(dated, column).is_empty();
            let holds = |column| self.holds_amounts(dated, column);
            if (holds(money_in) && (holds(money_out) || blank(money_out)))
                || (blank(money_in) && holds(money_out))
            {
                return Some(Choice::sure(AmountColumns::Split {
                    money_in,
                    money_out,
                }));
            }
        }

        if self.titled(Title::Amount).next().is_some() {
            let columns: Vec<usize> = self
                .titled(Title::Amount)
                .filter(|&column| self.holds_amounts(dated, column))
                .collect();
            return columns.first().map(|&column| Choice {
                value: AmountColumns::Signed(column),
                sure: columns.len() == 1,
            });
        }
        if money_in.is_some() && money_out.is_some() {
            return None;
        }
        self.untitled_amount_columns(dated, date_column)
    }

    fn untitled_amount_columns(
        &self,
        dated: &[usize],
        date_column: usize,
    ) -> Option<Choice<AmountColumns>> {
        let numbers: Vec<usize> = (0..self.width)
            .filter(|&column| {
                column != date_column
                    && matches!(
                        self.titles[column],
                        None | Some(Title::MoneyIn | Title::MoneyOut)
                    )
                    && self.holds_amounts(dated, column)
            })
            .collect();
        let money: Vec<usize> = numbers
            .iter()
            .copied()
            .filter(|&column| {
                self.filled(dated, column)
                    .iter()
                    .any(|cell| self.is_amount(cell) && !cell.bytes().all(|b| b.is_ascii_digit()))
            })
            .collect();
        if let Some(split) = self.alternating_columns(dated, &money) {
            return Some(Choice::unsure(split));
        }
        match (money.first(), numbers.first()) {
            (Some(&column), _) => Some(Choice {
                value: AmountColumns::Signed(column),
                sure: money.len() == 1,
            }),
            (None, Some(&column)) => Some(Choice::unsure(AmountColumns::Signed(column))),
            (None, None) => None,
        }
    }

    fn alternating_columns(&self, dated: &[usize], columns: &[usize]) -> Option<AmountColumns> {
        let holds: Vec<Vec<bool>> = columns
            .iter()
            .map(|&column| {
                dated
                    .iter()
                    .map(|&row| self.cell(row, column).contains(|c| matches!(c, '1'..='9')))
                    .collect()
            })
            .collect();
        for (left, left_holds) in holds.iter().enumerate() {
            for (right, right_holds) in holds.iter().enumerate().skip(left + 1) {
                let one_each = left_holds.iter().zip(right_holds).all(|(a, b)| a != b);
                if !one_each || !left_holds.contains(&true) || !right_holds.contains(&true) {
                    continue;
                }
                let (left, right) = (columns[left], columns[right]);
                let right_is_out = self.mostly_negative(dated, right)
                    && !self.mostly_negative(dated, left)
                    || self.titles[left] == Some(Title::MoneyIn)
                    || self.titles[right] == Some(Title::MoneyOut);
                let (money_in, money_out) = if right_is_out {
                    (left, right)
                } else {
                    (right, left)
                };
                return Some(AmountColumns::Split {
                    money_in,
                    money_out,
                });
            }
        }
        None
    }

    fn decimal_separator(&self, dated: &[usize], amounts: &[usize]) -> Choice<DecimalSeparator> {
        let evidence = |column: usize| {
            let mut point = 0;
            let mut comma = 0;
            for cell in self.filled(dated, column) {
                match self
                    .fit(cell, DecimalSeparator::Point)
                    .cmp(&self.fit(cell, DecimalSeparator::Comma))
                {
                    std::cmp::Ordering::Greater => point += 1,
                    std::cmp::Ordering::Less => comma += 1,
                    std::cmp::Ordering::Equal => {}
                }
            }
            (point, comma)
        };
        let total = |columns: &mut dyn Iterator<Item = usize>| {
            columns
                .map(evidence)
                .fold((0, 0), |sum, each| (sum.0 + each.0, sum.1 + each.1))
        };
        let mut found = total(&mut amounts.iter().copied());
        if found == (0, 0) {
            found = total(&mut self.titled(Title::Balance));
        }
        let (point, comma): (usize, usize) = found;
        Choice {
            value: if comma > point {
                DecimalSeparator::Comma
            } else {
                DecimalSeparator::Point
            },
            sure: (point == 0) != (comma == 0),
        }
    }

    fn money_out(&self, dated: &[usize], amount: AmountColumns) -> Choice<MoneyOut> {
        match amount {
            AmountColumns::Split { money_out, .. } => {
                Choice::sure(if self.mostly_negative(dated, money_out) {
                    MoneyOut::Negative
                } else {
                    MoneyOut::Positive
                })
            }
            AmountColumns::Signed(column) => {
                let (negative, positive) = self.signs(dated, column);
                if positive > negative {
                    Choice::unsure(MoneyOut::Positive)
                } else {
                    Choice {
                        value: MoneyOut::Negative,
                        sure: negative > positive,
                    }
                }
            }
        }
    }

    fn header_rows(
        &self,
        readable: &[usize],
        date_column: usize,
        amounts: &[usize],
    ) -> Option<Choice<usize>> {
        let first = *readable.first()?;
        let holds_a_line = |row| {
            is_date(self.cell(row, date_column))
                && amounts
                    .iter()
                    .any(|&column| self.is_amount(self.cell(row, column)))
        };
        match self.title_row {
            Some(title_row) => Some(Choice {
                value: title_row + 1,
                sure: !(0..title_row).any(holds_a_line),
            }),
            None if readable.len() * 2 < self.rows.len() - first => None,
            None => Some(Choice {
                value: first,
                sure: first == 0,
            }),
        }
    }

    fn pending(&self, used: &[usize]) -> Choice<Option<PendingMarker>> {
        let status = self.titled(Title::Status).next();
        let columns = status
            .into_iter()
            .chain((0..self.width).filter(|&column| self.titles[column].is_none()))
            .filter(|column| !used.contains(column));
        for column in columns {
            let mut values = self
                .body()
                .map(|row| self.cell(row, column))
                .filter(|cell| means_pending(cell));
            if let Some(value) = values.next() {
                let one_value = values.all(|other| other.to_lowercase() == value.to_lowercase());
                return Choice {
                    value: Some(PendingMarker {
                        column,
                        value: value.to_owned(),
                    }),
                    sure: one_value && status == Some(column),
                };
            }
        }
        Choice {
            value: None,
            sure: status.is_none(),
        }
    }

    fn transaction_id_column(&self, dated: &[usize], used: &[usize]) -> Choice<Option<usize>> {
        for title in [Title::TransactionId, Title::Reference] {
            for column in self.titled(title).filter(|column| !used.contains(column)) {
                let ids = self.filled(dated, column);
                let distinct = ids.iter().collect::<HashSet<_>>().len();
                if title == Title::TransactionId && !ids.is_empty() {
                    return Choice {
                        value: Some(column),
                        sure: distinct == ids.len(),
                    };
                }
                let looks_like_an_id = |id: &&str| {
                    id.contains(|c: char| c.is_ascii_digit()) && !id.contains(char::is_whitespace)
                };
                if ids.len() > 1 && distinct * 2 > ids.len() && ids.iter().all(looks_like_an_id) {
                    return Choice::unsure(Some(column));
                }
            }
        }
        Choice::sure(None)
    }

    fn payee_column(&self, dated: &[usize], used: &[usize]) -> Option<Choice<usize>> {
        let free = |column: &usize| !used.contains(column);
        for title in [Title::Payee, Title::Description, Title::Details] {
            let columns: Vec<usize> = self
                .titled(title)
                .filter(free)
                .filter(|&column| self.filled(dated, column).len() * 2 >= dated.len())
                .collect();
            if let Some(&column) = columns.first() {
                return Some(Choice {
                    value: column,
                    sure: columns.len() == 1,
                });
            }
        }

        let mut texts = Vec::new();
        for column in (0..self.width).filter(free) {
            let could_be_payee = matches!(
                self.titles[column],
                None | Some(
                    Title::Payee
                        | Title::Description
                        | Title::Details
                        | Title::Memo
                        | Title::Reference
                )
            );
            let cells = self.filled(dated, column);
            let words = cells
                .iter()
                .filter(|cell| cell.contains(char::is_alphabetic) && !self.is_amount(cell))
                .count();
            if could_be_payee && words > 0 && words * 2 >= cells.len() {
                let distinct = cells.iter().collect::<HashSet<_>>().len();
                let length: usize = cells.iter().map(|cell| cell.len()).sum();
                texts.push((column, (distinct, length)));
            }
        }
        let mut best = *texts.first()?;
        for &text in &texts {
            if text.1 > best.1 {
                best = text;
            }
        }
        Some(Choice {
            value: best.0,
            sure: texts.len() == 1,
        })
    }

    fn memo_column(&self, used: &[usize]) -> Option<usize> {
        [
            Title::Memo,
            Title::Description,
            Title::Details,
            Title::Reference,
            Title::Type,
        ]
        .into_iter()
        .find_map(|title| self.titled(title).find(|column| !used.contains(column)))
    }

    fn holds_amounts(&self, dated: &[usize], column: usize) -> bool {
        let cells = self.filled(dated, column);
        let amounts = cells.iter().filter(|cell| self.is_amount(cell)).count();
        amounts * 2 > cells.len()
    }

    fn is_amount(&self, cell: &str) -> bool {
        self.fit(cell, DecimalSeparator::Point) > Fit::None
            || self.fit(cell, DecimalSeparator::Comma) > Fit::None
    }

    fn fit(&self, cell: &str, separator: DecimalSeparator) -> Fit {
        match parse_amount(cell, separator, self.currency) {
            Ok(_) => Fit::Exact,
            Err(AmountError::Money(_)) => Fit::WrongForCurrency,
            Err(AmountError::Malformed(_)) => Fit::None,
        }
    }

    fn signs(&self, dated: &[usize], column: usize) -> (usize, usize) {
        let mut negative = 0;
        let mut positive = 0;
        for cell in self.filled(dated, column) {
            if !self.is_amount(cell) || !cell.contains(|c| matches!(c, '1'..='9')) {
                continue;
            }
            if cell.contains(['-', '\u{2212}', '(']) {
                negative += 1;
            } else {
                positive += 1;
            }
        }
        (negative, positive)
    }

    fn mostly_negative(&self, dated: &[usize], column: usize) -> bool {
        let (negative, positive) = self.signs(dated, column);
        negative > positive
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Fit {
    None,
    WrongForCurrency,
    Exact,
}

fn find_titles(rows: &[Vec<&str>], currency: Currency) -> Option<(usize, Vec<Option<Title>>)> {
    let mut best = None;
    let mut most = 1;
    for (index, row) in rows.iter().enumerate() {
        if row.iter().any(|cell| is_date(cell)) {
            continue;
        }
        let titles: Vec<Option<Title>> =
            row.iter().map(|cell| read_title(cell, currency)).collect();
        let known = titles.iter().flatten().collect::<HashSet<_>>().len();
        if known > most {
            most = known;
            best = Some((index, titles));
        }
    }
    best
}

fn is_date(cell: &str) -> bool {
    [
        DateOrder::DayMonthYear,
        DateOrder::MonthDayYear,
        DateOrder::YearMonthDay,
    ]
    .into_iter()
    .any(|order| parse_date(cell, order).is_some())
}

#[cfg(test)]
mod tests;
