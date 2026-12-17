#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CsvMapping {
    pub delimiter: CsvDelimiter,
    pub header_rows: usize,
    pub date_column: usize,
    pub date_order: DateOrder,
    pub amount: AmountColumns,
    pub money_out: MoneyOut,
    pub decimal_separator: DecimalSeparator,
    pub payee_column: usize,
    pub memo_column: Option<usize>,
    pub pending: Option<PendingMarker>,
    pub transaction_id_column: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CsvDelimiter {
    Comma,
    Semicolon,
    Tab,
}

impl CsvDelimiter {
    pub const ALL: [CsvDelimiter; 3] = [
        CsvDelimiter::Comma,
        CsvDelimiter::Semicolon,
        CsvDelimiter::Tab,
    ];

    pub fn byte(self) -> u8 {
        match self {
            CsvDelimiter::Comma => b',',
            CsvDelimiter::Semicolon => b';',
            CsvDelimiter::Tab => b'\t',
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DateOrder {
    DayMonthYear,
    MonthDayYear,
    YearMonthDay,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AmountColumns {
    Signed(usize),
    Split { money_in: usize, money_out: usize },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MoneyOut {
    Negative,
    Positive,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DecimalSeparator {
    Point,
    Comma,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingMarker {
    pub column: usize,
    pub value: String,
}
