use stacktite_core::{
    AmountColumns, CsvDelimiter, CsvMapping, Currency, Date, DateOrder, DecimalSeparator, MoneyOut,
    PendingMarker,
};
use stacktite_import::csv::{self, PreviewRow, Reading, SampleRow};

use super::model::{file_message, problem_message};
use crate::money;
use crate::places::ledger::MONTHS;

const FIRST_VALUES: usize = 3;
const VALUE_ROWS: usize = 12;
pub const SAMPLE_ROWS: usize = 8;
pub const PENDING: &str = "Pending";
pub const BLANK_ROWS_HINT: &str = "Blank rows aren\u{2019}t counted in the rows to skip.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Ignore,
    Date,
    Payee,
    Memo,
    Amount,
    MoneyIn,
    MoneyOut,
    Status,
    TransactionId,
}

impl Role {
    pub const ALL: [Role; 9] = [
        Role::Ignore,
        Role::Date,
        Role::Payee,
        Role::Memo,
        Role::Amount,
        Role::MoneyIn,
        Role::MoneyOut,
        Role::Status,
        Role::TransactionId,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Role::Ignore => "Ignore",
            Role::Date => "Date",
            Role::Payee => "Payee",
            Role::Memo => "Memo",
            Role::Amount => "Amount",
            Role::MoneyIn => "Money in",
            Role::MoneyOut => "Money out",
            Role::Status => "Status",
            Role::TransactionId => "Transaction id",
        }
    }

    pub fn index(self) -> usize {
        Role::ALL.iter().position(|role| *role == self).unwrap_or(0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Missing {
    Columns,
    PendingValue,
}

impl Missing {
    pub fn message(self) -> &'static str {
        match self {
            Missing::Columns => "Choose the date, payee and amount columns to go on.",
            Missing::PendingValue => "Give the status that means pending to go on.",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Draft {
    pub delimiter: CsvDelimiter,
    pub header_rows: usize,
    pub date_order: DateOrder,
    pub decimal_separator: DecimalSeparator,
    pub money_out: MoneyOut,
    pub pending_value: String,
    roles: Vec<Role>,
}

impl Draft {
    pub fn new(delimiter: CsvDelimiter) -> Self {
        Draft {
            delimiter,
            header_rows: 1,
            date_order: DateOrder::DayMonthYear,
            decimal_separator: DecimalSeparator::Point,
            money_out: MoneyOut::Negative,
            pending_value: PENDING.to_owned(),
            roles: Vec::new(),
        }
    }

    pub fn from_mapping(mapping: &CsvMapping) -> Self {
        let mut draft = Draft {
            delimiter: mapping.delimiter,
            header_rows: mapping.header_rows,
            date_order: mapping.date_order,
            decimal_separator: mapping.decimal_separator,
            money_out: mapping.money_out,
            pending_value: mapping
                .pending
                .as_ref()
                .map_or_else(|| PENDING.to_owned(), |pending| pending.value.clone()),
            roles: Vec::new(),
        };
        let mut place = |column: Option<usize>, role| {
            if let Some(column) = column {
                draft.put(column, role);
            }
        };
        place(Some(mapping.date_column), Role::Date);
        place(Some(mapping.payee_column), Role::Payee);
        place(mapping.memo_column, Role::Memo);
        match mapping.amount {
            AmountColumns::Signed(column) => place(Some(column), Role::Amount),
            AmountColumns::Split {
                money_in,
                money_out,
            } => {
                place(Some(money_in), Role::MoneyIn);
                place(Some(money_out), Role::MoneyOut);
            }
        }
        place(
            mapping.pending.as_ref().map(|pending| pending.column),
            Role::Status,
        );
        place(mapping.transaction_id_column, Role::TransactionId);
        draft
    }

    pub fn role(&self, column: usize) -> Role {
        self.roles.get(column).copied().unwrap_or(Role::Ignore)
    }

    pub fn column_of(&self, role: Role) -> Option<usize> {
        self.roles.iter().position(|each| *each == role)
    }

    pub fn asks_how_money_out_is_written(&self) -> bool {
        self.column_of(Role::MoneyIn).is_none() && self.column_of(Role::MoneyOut).is_none()
    }

    pub fn width(&self) -> usize {
        self.roles
            .iter()
            .rposition(|role| *role != Role::Ignore)
            .map_or(0, |last| last + 1)
    }

    pub fn set_role(&mut self, column: usize, role: Role) {
        if role != Role::Ignore {
            let excluded: &[Role] = match role {
                Role::Amount => &[Role::Amount, Role::MoneyIn, Role::MoneyOut],
                Role::MoneyIn | Role::MoneyOut => &[role, Role::Amount],
                _ => &[role],
            };
            for each in &mut self.roles {
                if excluded.contains(each) {
                    *each = Role::Ignore;
                }
            }
        }
        self.put(column, role);
    }

    fn put(&mut self, column: usize, role: Role) {
        if self.roles.len() <= column {
            self.roles.resize(column + 1, Role::Ignore);
        }
        self.roles[column] = role;
    }

    pub fn mapping(&self) -> Result<CsvMapping, Missing> {
        let date_column = self.column_of(Role::Date);
        let payee_column = self.column_of(Role::Payee);
        let amount = match (
            self.column_of(Role::Amount),
            self.column_of(Role::MoneyIn),
            self.column_of(Role::MoneyOut),
        ) {
            (Some(column), _, _) => Some(AmountColumns::Signed(column)),
            (None, Some(money_in), Some(money_out)) => Some(AmountColumns::Split {
                money_in,
                money_out,
            }),
            _ => None,
        };
        let (Some(date_column), Some(payee_column), Some(amount)) =
            (date_column, payee_column, amount)
        else {
            return Err(Missing::Columns);
        };
        let pending = match self.column_of(Role::Status) {
            Some(column) => {
                let value = self.pending_value.trim();
                if value.is_empty() {
                    return Err(Missing::PendingValue);
                }
                Some(PendingMarker {
                    column,
                    value: value.to_owned(),
                })
            }
            None => None,
        };
        Ok(CsvMapping {
            delimiter: self.delimiter,
            header_rows: self.header_rows,
            date_column,
            date_order: self.date_order,
            amount,
            money_out: self.money_out,
            decimal_separator: self.decimal_separator,
            payee_column,
            memo_column: self.column_of(Role::Memo),
            pending,
            transaction_id_column: self.column_of(Role::TransactionId),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    Fresh,
    Saved,
    Edited,
}

pub fn draft_for_account(
    origin: Origin,
    saved: Option<&CsvMapping>,
    detected: CsvDelimiter,
) -> Option<(Draft, Origin)> {
    match (saved, origin) {
        (Some(saved), _) => Some((Draft::from_mapping(saved), Origin::Saved)),
        (None, Origin::Saved) => Some((Draft::new(detected), Origin::Fresh)),
        (None, Origin::Fresh | Origin::Edited) => None,
    }
}

pub fn rows_to_skip(text: &str) -> Option<usize> {
    let text = text.trim();
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

pub fn delimiter_label(delimiter: CsvDelimiter) -> &'static str {
    match delimiter {
        CsvDelimiter::Comma => "Commas",
        CsvDelimiter::Semicolon => "Semicolons",
        CsvDelimiter::Tab => "Tabs",
    }
}

pub const DATE_ORDERS: [DateOrder; 3] = [
    DateOrder::DayMonthYear,
    DateOrder::MonthDayYear,
    DateOrder::YearMonthDay,
];

pub fn date_order_label(order: DateOrder) -> &'static str {
    match order {
        DateOrder::DayMonthYear => "Day, month, year",
        DateOrder::MonthDayYear => "Month, day, year",
        DateOrder::YearMonthDay => "Year, month, day",
    }
}

pub const DECIMALS: [(DecimalSeparator, &str, &str); 2] = [
    (DecimalSeparator::Point, "Point", "1,234.56"),
    (DecimalSeparator::Comma, "Comma", "1.234,56"),
];

pub const MONEY_OUT: [(MoneyOut, &str, &str); 2] = [
    (MoneyOut::Negative, "Negative", "\u{2212}4.50"),
    (MoneyOut::Positive, "Positive", "4.50"),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Column {
    pub title: String,
    pub values: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SampleLine {
    Posted {
        line: String,
        date: String,
        payee: String,
        memo: Option<String>,
        amount: String,
    },
    Pending {
        line: String,
        date: String,
        payee: String,
    },
    Unreadable {
        line: String,
        date: String,
        reason: String,
        amount: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Read {
    pub delimiter: CsvDelimiter,
    pub columns: Vec<Column>,
    pub rows_in_file: usize,
    pub blank_rows_above_first_read: bool,
    pub sample: Option<Vec<SampleLine>>,
    pub unreadable: usize,
}

pub fn read(bytes: &[u8], draft: &Draft, currency: Currency) -> Result<Read, String> {
    let preview = csv::preview(
        bytes,
        Some(draft.delimiter),
        draft.header_rows.saturating_add(VALUE_ROWS),
    )
    .map_err(|error| file_message(&error))?;
    let rows_in_file = csv::count_rows(bytes, draft.delimiter)
        .map_err(|error| file_message(&error))?
        .saturating_sub(draft.header_rows);
    let columns = columns(&preview.rows, draft.header_rows, draft.width());
    let blank_rows_above_first_read = preview
        .rows
        .iter()
        .take(draft.header_rows.saturating_add(1))
        .any(|row| row.blank_rows_before > 0);
    let (sample, unreadable) = match draft.mapping() {
        Ok(mapping) => {
            let rows = csv::sample(bytes, &mapping, currency, SAMPLE_ROWS)
                .map_err(|error| file_message(&error))?;
            let unreadable = rows
                .iter()
                .filter(|row| matches!(row.reading, Reading::Unreadable(_)))
                .count();
            let lines = rows.iter().map(|row| sample_line(row, &mapping)).collect();
            (Some(lines), unreadable)
        }
        Err(_) => (None, 0),
    };
    Ok(Read {
        delimiter: preview.delimiter,
        columns,
        rows_in_file,
        blank_rows_above_first_read,
        sample,
        unreadable,
    })
}

fn columns(rows: &[PreviewRow], header_rows: usize, min_width: usize) -> Vec<Column> {
    let width = rows
        .iter()
        .map(|row| row.fields.len())
        .max()
        .unwrap_or(0)
        .max(min_width);
    let titles = header_rows
        .checked_sub(1)
        .and_then(|last| rows.get(last))
        .map(|row| row.fields.as_slice())
        .unwrap_or_default();
    let data = rows.get(header_rows..).unwrap_or_default();
    (0..width)
        .map(|column| {
            let title = titles
                .get(column)
                .map(|title| title.trim())
                .filter(|title| !title.is_empty())
                .map_or_else(|| format!("Column {}", column + 1), str::to_owned);
            let values = data
                .iter()
                .filter_map(|row| row.fields.get(column))
                .map(|value| value.trim())
                .filter(|value| !value.is_empty())
                .take(FIRST_VALUES)
                .map(str::to_owned)
                .collect();
            Column { title, values }
        })
        .collect()
}

fn sample_line(row: &SampleRow, mapping: &CsvMapping) -> SampleLine {
    let line = format!("Line {}", row.line);
    let cell = |column: Option<usize>| -> String {
        column
            .and_then(|column| row.fields.get(column))
            .map(|text| text.trim().to_owned())
            .unwrap_or_default()
    };
    match &row.reading {
        Reading::Posted(statement_line) => SampleLine::Posted {
            line,
            date: full_date(statement_line.posted),
            payee: statement_line.payee.clone(),
            memo: statement_line.memo.clone(),
            amount: money::format(statement_line.amount),
        },
        Reading::Pending(posted) => SampleLine::Pending {
            line,
            date: posted.map_or_else(|| cell(Some(mapping.date_column)), full_date),
            payee: [cell(Some(mapping.payee_column)), cell(mapping.memo_column)]
                .into_iter()
                .filter(|text| !text.is_empty())
                .collect::<Vec<_>>()
                .join(" "),
        },
        Reading::Unreadable(problem) => {
            let amount = match mapping.amount {
                AmountColumns::Signed(column) => cell(Some(column)),
                AmountColumns::Split {
                    money_in,
                    money_out,
                } => {
                    let money_in = cell(Some(money_in));
                    if money_in.is_empty() {
                        cell(Some(money_out))
                    } else {
                        money_in
                    }
                }
            };
            SampleLine::Unreadable {
                line,
                date: cell(Some(mapping.date_column)),
                reason: problem_message(problem),
                amount,
            }
        }
    }
}

fn full_date(date: Date) -> String {
    format!(
        "{} {} {}",
        date.day(),
        MONTHS[usize::from(date.month() - 1)],
        date.year()
    )
}

pub fn subtitle(read: &Read) -> String {
    let count = |n: usize, one: &str, many: &str| {
        format!(
            "{} {}",
            money::group(&n.to_string()),
            if n == 1 { one } else { many }
        )
    };
    format!(
        "CSV \u{b7} {} \u{b7} {} in the file",
        count(read.columns.len(), "column", "columns"),
        count(read.rows_in_file, "row", "rows")
    )
}

pub fn unreadable_note(unreadable: usize) -> Option<String> {
    match unreadable {
        0 => None,
        n => Some(format!("{n} of these can\u{2019}t be read")),
    }
}

#[cfg(test)]
mod tests {
    use stacktite_core::Money;

    use super::*;

    fn gbp() -> Currency {
        Currency::new("GBP").unwrap()
    }

    const HARBOUR: &[u8] = b"Date,Description,Reference,Amount,Status,Balance\n\
        30/11/2026,HILLSIDE PHARMACY,CARD 4821,-14.20,Posted,\"2,148.36\"\n\
        29/11/2026,GREENWAY SUPERMARKET 112,CARD 4821,-61.40,Posted,\"2,162.56\"\n\
        28/11/2026,TOWN HALL CAR PARK,CONTACTLESS,-4.50,Pending,\"2,223.96\"\n\
        31/11/2026,LANTERN COFFEE,,-3.40,Posted,\"2,228.46\"\n";

    fn harbour_draft() -> Draft {
        let mut draft = Draft::new(CsvDelimiter::Comma);
        draft.set_role(0, Role::Date);
        draft.set_role(1, Role::Payee);
        draft.set_role(2, Role::Memo);
        draft.set_role(3, Role::Amount);
        draft.set_role(4, Role::Status);
        draft
    }

    #[test]
    fn a_new_draft_ignores_every_column_and_cant_go_on() {
        let draft = Draft::new(CsvDelimiter::Semicolon);
        assert_eq!(draft.role(0), Role::Ignore);
        assert_eq!(draft.role(40), Role::Ignore);
        assert_eq!(draft.width(), 0);
        assert_eq!(draft.mapping(), Err(Missing::Columns));
    }

    #[test]
    fn date_payee_and_an_amount_make_a_mapping() {
        let mut draft = Draft::new(CsvDelimiter::Comma);
        draft.set_role(2, Role::Date);
        draft.set_role(0, Role::Payee);
        assert_eq!(draft.mapping(), Err(Missing::Columns));
        draft.set_role(1, Role::MoneyIn);
        assert_eq!(draft.mapping(), Err(Missing::Columns));
        draft.set_role(3, Role::MoneyOut);
        let mapping = draft.mapping().unwrap();
        assert_eq!(mapping.date_column, 2);
        assert_eq!(mapping.payee_column, 0);
        assert_eq!(
            mapping.amount,
            AmountColumns::Split {
                money_in: 1,
                money_out: 3
            }
        );
        assert_eq!(mapping.memo_column, None);
        assert_eq!(mapping.pending, None);
        assert_eq!(mapping.transaction_id_column, None);
    }

    #[test]
    fn a_role_sits_on_one_column() {
        let mut draft = harbour_draft();
        draft.set_role(5, Role::Date);
        assert_eq!(draft.role(0), Role::Ignore);
        assert_eq!(draft.role(5), Role::Date);
        assert_eq!(draft.column_of(Role::Date), Some(5));
    }

    #[test]
    fn amount_and_money_in_or_out_exclude_each_other() {
        let mut draft = harbour_draft();
        draft.set_role(5, Role::MoneyIn);
        assert_eq!(draft.role(3), Role::Ignore, "Money in clears Amount");
        draft.set_role(3, Role::MoneyOut);
        assert_eq!(draft.role(5), Role::MoneyIn, "Money out keeps Money in");
        draft.set_role(2, Role::Amount);
        assert_eq!(draft.role(5), Role::Ignore);
        assert_eq!(draft.role(3), Role::Ignore);
        assert_eq!(draft.mapping().unwrap().amount, AmountColumns::Signed(2));
    }

    #[test]
    fn asks_how_money_out_is_written_only_for_a_single_amount_column() {
        let mut draft = harbour_draft();
        assert!(draft.asks_how_money_out_is_written());
        draft.set_role(5, Role::MoneyOut);
        assert!(!draft.asks_how_money_out_is_written());
        draft.set_role(4, Role::MoneyIn);
        assert!(!draft.asks_how_money_out_is_written());
        draft.set_role(5, Role::Ignore);
        assert!(!draft.asks_how_money_out_is_written(), "Money in alone");
        draft.set_role(3, Role::Amount);
        assert!(draft.asks_how_money_out_is_written());
    }

    #[test]
    fn the_sample_reads_split_columns_by_column_whatever_money_out_is_set_to() {
        let text = b"Date,Payee,Paid out,Paid in\n\
                     30/11/2026,Corner Cafe,3.20,\n\
                     29/11/2026,Payroll,,1850.00\n";
        let mut draft = Draft::new(CsvDelimiter::Comma);
        draft.set_role(0, Role::Date);
        draft.set_role(1, Role::Payee);
        draft.set_role(2, Role::MoneyOut);
        draft.set_role(3, Role::MoneyIn);
        for money_out in [MoneyOut::Negative, MoneyOut::Positive] {
            draft.money_out = money_out;
            let read = read(text, &draft, gbp()).unwrap();
            let amounts: Vec<_> = read
                .sample
                .unwrap()
                .into_iter()
                .map(|line| match line {
                    SampleLine::Posted { amount, .. } => amount,
                    other => panic!("{other:?}"),
                })
                .collect();
            assert_eq!(
                amounts,
                [
                    money::format(Money::from_minor(-320, gbp())),
                    money::format(Money::from_minor(185_000, gbp())),
                ],
                "{money_out:?}"
            );
        }
    }

    #[test]
    fn the_sample_marks_a_split_amount_whose_sign_differs_from_its_column() {
        let text = b"Date,Payee,Paid out,Paid in\n\
                     30/11/2026,Corner Cafe,3.20,\n\
                     29/11/2026,Refund,-5.00,\n\
                     28/11/2026,Bookshop,29.99,\n";
        let mut draft = Draft::new(CsvDelimiter::Comma);
        draft.set_role(0, Role::Date);
        draft.set_role(1, Role::Payee);
        draft.set_role(2, Role::MoneyOut);
        draft.set_role(3, Role::MoneyIn);
        let read = read(text, &draft, gbp()).unwrap();
        assert_eq!(read.unreadable, 1);
        assert_eq!(
            read.sample.unwrap()[1],
            SampleLine::Unreadable {
                line: "Line 3".to_owned(),
                date: "29/11/2026".to_owned(),
                reason: "Money out holds amounts of both signs".to_owned(),
                amount: "-5.00".to_owned(),
            }
        );
    }

    #[test]
    fn ignore_can_sit_on_any_number_of_columns() {
        let mut draft = harbour_draft();
        draft.set_role(0, Role::Ignore);
        draft.set_role(1, Role::Ignore);
        assert_eq!(draft.role(0), Role::Ignore);
        assert_eq!(draft.role(1), Role::Ignore);
        assert_eq!(draft.role(3), Role::Amount);
    }

    #[test]
    fn a_status_column_needs_the_value_that_means_pending() {
        let mut draft = harbour_draft();
        assert_eq!(
            draft.mapping().unwrap().pending,
            Some(PendingMarker {
                column: 4,
                value: "Pending".to_owned()
            })
        );
        draft.pending_value = "  ".to_owned();
        assert_eq!(draft.mapping(), Err(Missing::PendingValue));
        draft.pending_value = " Authorised ".to_owned();
        assert_eq!(
            draft.mapping().unwrap().pending.unwrap().value,
            "Authorised"
        );
    }

    #[test]
    fn every_option_of_a_mapping_survives_a_round_trip_through_a_draft() {
        let mappings = [
            CsvMapping {
                delimiter: CsvDelimiter::Tab,
                header_rows: 3,
                date_column: 4,
                date_order: DateOrder::YearMonthDay,
                amount: AmountColumns::Split {
                    money_in: 0,
                    money_out: 6,
                },
                money_out: MoneyOut::Positive,
                decimal_separator: DecimalSeparator::Comma,
                payee_column: 2,
                memo_column: Some(1),
                pending: Some(PendingMarker {
                    column: 5,
                    value: "Authorised".to_owned(),
                }),
                transaction_id_column: Some(7),
            },
            CsvMapping {
                delimiter: CsvDelimiter::Comma,
                header_rows: 0,
                date_column: 0,
                date_order: DateOrder::MonthDayYear,
                amount: AmountColumns::Signed(1),
                money_out: MoneyOut::Negative,
                decimal_separator: DecimalSeparator::Point,
                payee_column: 2,
                memo_column: None,
                pending: None,
                transaction_id_column: None,
            },
        ];
        for mapping in mappings {
            let draft = Draft::from_mapping(&mapping);
            assert_eq!(draft.mapping().as_ref(), Ok(&mapping));
        }
    }

    #[test]
    fn another_accounts_saved_columns_give_way_to_a_fresh_draft() {
        let saved = harbour_draft().mapping().unwrap();
        let semicolons = CsvDelimiter::Semicolon;

        for origin in [Origin::Fresh, Origin::Saved, Origin::Edited] {
            let (draft, origin) = draft_for_account(origin, Some(&saved), semicolons).unwrap();
            assert_eq!(draft.mapping().as_ref(), Ok(&saved));
            assert_eq!(origin, Origin::Saved);
        }
        let (draft, origin) = draft_for_account(Origin::Saved, None, semicolons).unwrap();
        assert_eq!(draft, Draft::new(semicolons));
        assert_eq!(origin, Origin::Fresh);
        assert_eq!(draft_for_account(Origin::Edited, None, semicolons), None);
        assert_eq!(draft_for_account(Origin::Fresh, None, semicolons), None);
    }

    #[test]
    fn any_number_of_rows_to_skip_reads_without_overflowing() {
        let mut draft = harbour_draft();
        draft.header_rows = usize::MAX;
        let read = read(HARBOUR, &draft, gbp()).unwrap();
        assert_eq!(read.rows_in_file, 0);
        assert_eq!(read.sample, Some(Vec::new()));
    }

    #[test]
    fn rows_to_skip_is_a_whole_number_or_nothing() {
        assert_eq!(rows_to_skip("1"), Some(1));
        assert_eq!(rows_to_skip(" 12 "), Some(12));
        assert_eq!(rows_to_skip("0"), Some(0));
        for text in [
            "",
            " ",
            "-1",
            "+1",
            "1.5",
            "one",
            "1e3",
            "99999999999999999999999",
        ] {
            assert_eq!(rows_to_skip(text), None, "{text:?}");
        }
    }

    #[test]
    fn lists_each_column_with_its_title_and_first_values() {
        let read = read(HARBOUR, &Draft::new(CsvDelimiter::Comma), gbp()).unwrap();
        assert_eq!(read.columns.len(), 6);
        assert_eq!(read.rows_in_file, 4);
        assert_eq!(read.columns[1].title, "Description");
        assert_eq!(
            read.columns[1].values,
            [
                "HILLSIDE PHARMACY",
                "GREENWAY SUPERMARKET 112",
                "TOWN HALL CAR PARK"
            ]
        );
        assert_eq!(read.columns[5].values[0], "2,148.36");
        assert_eq!(
            read.columns[2].values,
            ["CARD 4821", "CARD 4821", "CONTACTLESS"]
        );
        assert_eq!(read.sample, None, "no sample until the draft can be read");
        assert_eq!(
            subtitle(&read),
            "CSV \u{b7} 6 columns \u{b7} 4 rows in the file"
        );
    }

    #[test]
    fn a_file_with_no_titles_numbers_its_columns() {
        let mut draft = Draft::new(CsvDelimiter::Comma);
        draft.header_rows = 0;
        let read = read(b"30/11/2026,,-1.00\n", &draft, gbp()).unwrap();
        let titles: Vec<_> = read.columns.iter().map(|c| c.title.as_str()).collect();
        assert_eq!(titles, ["Column 1", "Column 2", "Column 3"]);
        assert_eq!(read.rows_in_file, 1);
    }

    #[test]
    fn a_saved_mapping_wider_than_the_file_still_lists_its_columns() {
        let mut draft = harbour_draft();
        draft.set_role(8, Role::TransactionId);
        let read = read(HARBOUR, &draft, gbp()).unwrap();
        assert_eq!(read.columns.len(), 9);
        assert_eq!(read.columns[8].title, "Column 9");
        assert!(read.columns[8].values.is_empty());
    }

    #[test]
    fn the_sample_shows_each_row_as_it_will_be_added() {
        let read = read(HARBOUR, &harbour_draft(), gbp()).unwrap();
        assert_eq!(read.unreadable, 1);
        assert_eq!(
            read.sample.unwrap(),
            [
                SampleLine::Posted {
                    line: "Line 2".to_owned(),
                    date: "30 Nov 2026".to_owned(),
                    payee: "HILLSIDE PHARMACY".to_owned(),
                    memo: Some("CARD 4821".to_owned()),
                    amount: "\u{2212}\u{a3}14.20".to_owned(),
                },
                SampleLine::Posted {
                    line: "Line 3".to_owned(),
                    date: "29 Nov 2026".to_owned(),
                    payee: "GREENWAY SUPERMARKET 112".to_owned(),
                    memo: Some("CARD 4821".to_owned()),
                    amount: "\u{2212}\u{a3}61.40".to_owned(),
                },
                SampleLine::Pending {
                    line: "Line 4".to_owned(),
                    date: "28 Nov 2026".to_owned(),
                    payee: "TOWN HALL CAR PARK CONTACTLESS".to_owned(),
                },
                SampleLine::Unreadable {
                    line: "Line 5".to_owned(),
                    date: "31/11/2026".to_owned(),
                    reason: "\u{201c}31/11/2026\u{201d} isn\u{2019}t a date".to_owned(),
                    amount: "-3.40".to_owned(),
                },
            ]
        );
        assert_eq!(
            unreadable_note(read.unreadable).as_deref(),
            Some("1 of these can\u{2019}t be read")
        );
        assert_eq!(unreadable_note(0), None);
    }

    #[test]
    fn the_sample_reads_amounts_in_the_accounts_currency() {
        let read = read(HARBOUR, &harbour_draft(), Currency::new("JPY").unwrap()).unwrap();
        let reasons: Vec<_> = read
            .sample
            .unwrap()
            .into_iter()
            .filter_map(|line| match line {
                SampleLine::Unreadable { reason, .. } => Some(reason),
                _ => None,
            })
            .collect();
        assert_eq!(reasons[0], "-14.20 has pence, but JPY has none");
    }

    #[test]
    fn changing_the_skipped_rows_moves_the_titles_and_the_sample() {
        let mut draft = harbour_draft();
        draft.header_rows = 2;
        let read = read(HARBOUR, &draft, gbp()).unwrap();
        assert_eq!(read.columns[0].title, "30/11/2026");
        assert_eq!(read.rows_in_file, 3);
        let first = read.sample.unwrap().remove(0);
        assert!(matches!(first, SampleLine::Posted { line, .. } if line == "Line 3"));
    }

    const TITLED: &[u8] = b"Harbour Bank statement\n\
        \n\
        Account,12345678\n\
        ,,\n\
        Date,Description,Amount\n\
        30/11/2026,HILLSIDE PHARMACY,-14.20\n\
        \n\
        29/11/2026,GREENWAY SUPERMARKET 112,-61.40\n";

    fn titled_draft(header_rows: usize) -> Draft {
        let mut draft = Draft::new(CsvDelimiter::Comma);
        draft.header_rows = header_rows;
        draft.set_role(0, Role::Date);
        draft.set_role(1, Role::Payee);
        draft.set_role(2, Role::Amount);
        draft
    }

    #[test]
    fn says_blank_rows_arent_counted_when_some_sit_above_the_first_row_read() {
        let hinted = |bytes: &[u8], header_rows| {
            read(bytes, &titled_draft(header_rows), gbp())
                .unwrap()
                .blank_rows_above_first_read
        };
        for header_rows in [0, 1, 2, 3, 4] {
            assert_eq!(
                hinted(TITLED, header_rows),
                header_rows >= 1,
                "{header_rows}"
            );
        }
        assert!(!hinted(HARBOUR, 1));
        assert!(hinted(b"\n\n30/11/2026,Costa,-4.50\n", 0));
    }

    #[test]
    fn counting_by_line_numbers_and_leaving_out_blank_rows_reads_every_data_row() {
        let read = read(TITLED, &titled_draft(3), gbp()).unwrap();
        assert_eq!(read.columns[1].title, "Description");
        assert_eq!(read.rows_in_file, 2);
        let lines: Vec<_> = read
            .sample
            .unwrap()
            .into_iter()
            .map(|line| match line {
                SampleLine::Posted { line, .. } => line,
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(lines, ["Line 6", "Line 8"]);
    }

    #[test]
    fn the_wrong_separator_shows_one_column_not_a_crash() {
        let mut draft = harbour_draft();
        draft.delimiter = CsvDelimiter::Semicolon;
        let read = read(HARBOUR, &draft, gbp()).unwrap();
        assert_eq!(read.columns.len(), 5, "as wide as the draft's columns");
        assert_eq!(read.unreadable, 4);
    }

    #[test]
    fn a_file_that_isnt_text_says_so() {
        let message = read(b"\x00\x01", &harbour_draft(), gbp()).unwrap_err();
        assert!(
            message.starts_with("It isn\u{2019}t a text file"),
            "{message}"
        );
    }

    #[test]
    fn every_role_has_its_own_place_in_the_menu() {
        for (index, role) in Role::ALL.into_iter().enumerate() {
            assert_eq!(role.index(), index);
        }
    }
}
