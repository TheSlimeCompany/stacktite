use std::fmt::Write as _;

use stacktite_core::{CsvDelimiter, CsvMapping, Currency, Date, ParseAmountError, StatementLine};
use stacktite_import::DecodeError;
use stacktite_import::csv::{
    self, AmountError, CsvError, ParsedCsv, RowProblem, SplitColumn, UnreadableRow,
};
use stacktite_ledger::{
    AccountId, Error as LedgerError, ImportPreview, ImportSource, ImportTarget, Ledger, LineMatch,
};

use crate::money;
use crate::places::ledger::{MONTHS, date_label};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Existing { id: AccountId, currency: Currency },
    New { currency: Currency },
}

impl Target {
    pub fn currency(self) -> Currency {
        match self {
            Target::Existing { currency, .. } | Target::New { currency } => currency,
        }
    }

    fn import_target(self) -> ImportTarget {
        match self {
            Target::Existing { id, .. } => ImportTarget::Account(id),
            Target::New { currency } => ImportTarget::NewAccount(currency),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Prepared {
    pub target: Target,
    pub preview: ImportPreview,
    pub unreadable_rows: Vec<UnreadableRow>,
    pub summary: Summary,
}

pub fn detect_delimiter(bytes: &[u8]) -> Result<CsvDelimiter, String> {
    csv::preview(bytes, None, 0)
        .map(|preview| preview.delimiter)
        .map_err(|error| file_message(&error))
}

pub fn prepare(
    ledger: &Ledger,
    bytes: &[u8],
    mapping: &CsvMapping,
    target: Target,
    file_name: &str,
    this_year: u16,
) -> Result<Prepared, String> {
    let ParsedCsv {
        statement,
        unreadable_rows,
        pending_skipped,
    } = csv::parse(bytes, mapping, target.currency()).map_err(|error| file_message(&error))?;
    let source = ImportSource::csv(file_name, mapping.clone());
    let preview = ledger
        .preview_import(target.import_target(), statement, source)
        .map_err(|error| ledger_message(&error))?;
    let summary = Summary::new(
        &preview,
        &unreadable_rows,
        pending_skipped,
        mapping.delimiter,
        this_year,
    );
    Ok(Prepared {
        target,
        preview,
        unreadable_rows,
        summary,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Committed {
    pub account: AccountId,
    pub added: usize,
}

pub fn commit(ledger: &Ledger, prepared: &Prepared) -> Result<Committed, LedgerError> {
    let outcome = ledger.commit_import(&prepared.preview)?;
    Ok(Committed {
        account: outcome.account,
        added: outcome.added(),
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Add,
    Plain,
    Broken,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Count {
    pub figure: String,
    pub label: &'static str,
    pub tone: Tone,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Row {
    ProblemsHead(String),
    Problem {
        line: String,
        text: String,
        reason: String,
    },
    NewHead {
        text: String,
        skipped: usize,
    },
    New {
        date: String,
        payee: String,
        amount: String,
        possible_duplicate: bool,
    },
    SkippedHead(String),
    Skipped {
        date: String,
        payee: String,
        amount: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Summary {
    pub subtitle: String,
    pub counts: Vec<Count>,
    pub rows: Vec<Row>,
    pub skipped_rows: Vec<Row>,
    pub to_add: usize,
}

impl Summary {
    pub fn new(
        preview: &ImportPreview,
        unreadable_rows: &[UnreadableRow],
        pending: usize,
        delimiter: CsvDelimiter,
        this_year: u16,
    ) -> Summary {
        let statement = preview.statement();
        let lines = statement.lines();
        let matches = preview.matches();
        let new = preview.new_count();
        let duplicates = preview.possible_duplicate_count();
        let already = preview.already_imported_count();
        let unreadable = unreadable_rows.len();
        let to_add = new + duplicates;

        let mut counts = vec![
            Count {
                figure: figure(to_add),
                label: plural(to_add, "new row to add", "new rows to add"),
                tone: Tone::Add,
            },
            Count {
                figure: figure(already),
                label: "already here, skipped",
                tone: Tone::Plain,
            },
        ];
        if duplicates > 0 {
            counts.push(Count {
                figure: figure(duplicates),
                label: plural(
                    duplicates,
                    "of them may be a duplicate",
                    "of them may be duplicates",
                ),
                tone: Tone::Plain,
            });
        }
        if pending > 0 {
            counts.push(Count {
                figure: figure(pending),
                label: "pending, skipped",
                tone: Tone::Plain,
            });
        }
        counts.push(Count {
            figure: figure(unreadable),
            label: plural(
                unreadable,
                "line it couldn\u{2019}t read",
                "lines it couldn\u{2019}t read",
            ),
            tone: if unreadable > 0 {
                Tone::Broken
            } else {
                Tone::Plain
            },
        });

        let mut rows = Vec::new();
        if unreadable > 0 {
            rows.push(Row::ProblemsHead(format!(
                "{} couldn\u{2019}t be read and won\u{2019}t be added",
                plural_count(unreadable, "line", "lines")
            )));
            rows.extend(
                unreadable_rows
                    .iter()
                    .map(|row| problem_row(row, delimiter)),
            );
        }
        let head = match (to_add, lines.len()) {
            (0, 0) if unreadable == 0 => "The file holds no transactions".to_owned(),
            (0, 0) => "No other rows".to_owned(),
            (0, _) => "No new rows: everything in the file is already here".to_owned(),
            (n, _) => format!("{}, newest first", plural_count(n, "new row", "new rows")),
        };
        rows.push(Row::NewHead {
            text: head,
            skipped: already,
        });
        let mut newest_first: Vec<usize> = statement.indices_oldest_first().rev().collect();
        newest_first.sort_by_key(|&index| std::cmp::Reverse(lines[index].posted));
        rows.extend(newest_first.iter().filter_map(|&index| {
            let found = matches[index];
            (!matches!(found, LineMatch::AlreadyImported(_))).then(|| {
                let (date, payee, amount) = cells(&lines[index], this_year);
                Row::New {
                    date,
                    payee,
                    amount,
                    possible_duplicate: matches!(found, LineMatch::PossibleDuplicate(_)),
                }
            })
        }));

        let mut skipped_rows = Vec::new();
        if already > 0 {
            skipped_rows.push(Row::SkippedHead(format!(
                "{} already here, newest first",
                plural_count(already, "row", "rows")
            )));
            skipped_rows.extend(
                newest_first
                    .iter()
                    .filter(|&&index| matches!(matches[index], LineMatch::AlreadyImported(_)))
                    .map(|&index| {
                        let (date, payee, amount) = cells(&lines[index], this_year);
                        Row::Skipped {
                            date,
                            payee,
                            amount,
                        }
                    }),
            );
        }

        Summary {
            subtitle: subtitle(lines, unreadable + pending),
            counts,
            rows,
            skipped_rows,
            to_add,
        }
    }

    pub fn nothing_new(&self) -> bool {
        self.to_add == 0
    }

    pub fn add_label(&self) -> String {
        format!("Add {}", plural_count(self.to_add, "row", "rows"))
    }
}

fn cells(line: &StatementLine, this_year: u16) -> (String, String, String) {
    let payee = if line.payee.trim().is_empty() {
        line.memo.clone().unwrap_or_default()
    } else {
        line.payee.clone()
    };
    (
        date_label(line.posted, this_year),
        payee,
        money::format(line.amount),
    )
}

fn problem_row(row: &UnreadableRow, delimiter: CsvDelimiter) -> Row {
    let separator = match delimiter {
        CsvDelimiter::Comma => ",",
        CsvDelimiter::Semicolon => ";",
        CsvDelimiter::Tab => "  ",
    };
    Row::Problem {
        line: format!("Line {}", row.line),
        text: row.fields.join(separator),
        reason: problem_message(&row.problem),
    }
}

fn subtitle(lines: &[StatementLine], unread: usize) -> String {
    let rows = lines.len() + unread;
    let mut text = String::from("CSV");
    let first = lines.iter().map(|line| line.posted).min();
    let last = lines.iter().map(|line| line.posted).max();
    if let (Some(first), Some(last)) = (first, last) {
        let _ = write!(text, " \u{b7} {}", date_range(first, last));
    }
    let _ = write!(
        text,
        " \u{b7} {} in the file",
        plural_count(rows, "row", "rows")
    );
    text
}

pub fn date_range(first: Date, last: Date) -> String {
    let day = |date: Date| format!("{} {}", date.day(), MONTHS[usize::from(date.month() - 1)]);
    if first == last {
        format!("{} {}", day(first), first.year())
    } else if first.year() == last.year() {
        format!("{} \u{2013} {} {}", day(first), day(last), last.year())
    } else {
        format!(
            "{} {} \u{2013} {} {}",
            day(first),
            first.year(),
            day(last),
            last.year()
        )
    }
}

pub fn problem_message(problem: &RowProblem) -> String {
    match problem {
        RowProblem::MissingColumn { column, columns } => format!(
            "Only {}, so no column {}",
            plural_count(*columns, "column", "columns"),
            column + 1
        ),
        RowProblem::Date(text) => format!("{} isn\u{2019}t a date", quoted(text)),
        RowProblem::Amount(AmountError::Malformed(text))
        | RowProblem::Amount(AmountError::Money(ParseAmountError::Malformed(text))) => {
            format!("{} isn\u{2019}t an amount", quoted(text))
        }
        RowProblem::Amount(AmountError::Money(ParseAmountError::TooPrecise {
            input,
            currency,
            exponent,
        })) => match exponent {
            0 => format!("{input} has pence, but {currency} has none"),
            _ => format!("{input} has more decimal places than {currency}\u{2019}s {exponent}"),
        },
        RowProblem::Amount(AmountError::Money(ParseAmountError::Overflow(text))) => {
            format!("{} is too large to be an amount", quoted(text))
        }
        RowProblem::NoAmount => "No amount in either column".to_owned(),
        RowProblem::BothAmounts => "An amount in both money in and money out".to_owned(),
        RowProblem::BothSigns(SplitColumn::MoneyIn) => {
            "Money in holds amounts of both signs".to_owned()
        }
        RowProblem::BothSigns(SplitColumn::MoneyOut) => {
            "Money out holds amounts of both signs".to_owned()
        }
        RowProblem::RepeatedTransactionId { first_line, .. } => {
            format!("Same transaction id as line {first_line}")
        }
    }
}

fn quoted(text: &str) -> String {
    if text.trim().is_empty() {
        "A blank cell".to_owned()
    } else {
        format!("\u{201c}{}\u{201d}", text.trim())
    }
}

pub fn file_message(error: &CsvError) -> String {
    match error {
        CsvError::Decode(DecodeError::Utf16) => "It\u{2019}s saved as UTF-16 text, which \
             Stacktite can\u{2019}t read yet. Save it as UTF-8 and import it again."
            .to_owned(),
        CsvError::Decode(DecodeError::ZeroByte { .. }) => "It isn\u{2019}t a text file, so it \
             can\u{2019}t be a CSV export. Check that you chose the file your bank gave you."
            .to_owned(),
        CsvError::Decode(DecodeError::InvalidUtf8 { .. }) => "It says it\u{2019}s UTF-8 text \
             but holds bytes that aren\u{2019}t. Download it from your bank again."
            .to_owned(),
        CsvError::SameAmountColumns(column) => format!(
            "Money in and money out are both set to column {}. Choose a different column for \
             each.",
            column + 1
        ),
        CsvError::Read(_) | CsvError::Statement(_) => {
            format!("Stacktite couldn\u{2019}t read it as CSV: {error}.")
        }
    }
}

pub fn ledger_message(error: &LedgerError) -> String {
    format!("Stacktite couldn\u{2019}t check the file against the account: {error}.")
}

pub fn read_message(error: &std::io::Error) -> String {
    format!("Stacktite couldn\u{2019}t open the file: {error}.")
}

fn figure(n: usize) -> String {
    money::group(&n.to_string())
}

fn plural(n: usize, one: &'static str, many: &'static str) -> &'static str {
    if n == 1 { one } else { many }
}

fn plural_count(n: usize, one: &str, many: &str) -> String {
    format!("{} {}", figure(n), if n == 1 { one } else { many })
}

#[cfg(test)]
mod tests {
    use stacktite_core::{
        Account, AccountKind, AmountColumns, DateOrder, DecimalSeparator, Money, MoneyOut,
    };

    use super::*;

    const THIS_YEAR: u16 = 2026;

    fn gbp() -> Currency {
        Currency::new("GBP").unwrap()
    }

    fn mapping() -> CsvMapping {
        CsvMapping {
            delimiter: CsvDelimiter::Comma,
            header_rows: 1,
            date_column: 0,
            date_order: DateOrder::DayMonthYear,
            amount: AmountColumns::Signed(2),
            money_out: MoneyOut::Negative,
            decimal_separator: DecimalSeparator::Point,
            payee_column: 1,
            memo_column: None,
            pending: None,
            transaction_id_column: None,
        }
    }

    const NOVEMBER: &[u8] = b"Date,Payee,Amount\n\
        28/11/2026,TOWN HALL CAR PARK,-4.50\n\
        30/11/2026,HILLSIDE PHARMACY,-14.20\n\
        31/11/2026,LANTERN COFFEE,-3.40\n\
        29/11/2026,GREENWAY SUPERMARKET,-61.40\n";

    fn account(ledger: &Ledger, name: &str, code: &str) -> AccountId {
        let account = Account::new(
            name,
            AccountKind::Current,
            Currency::new(code).unwrap(),
            None,
        )
        .unwrap();
        ledger.create_account(&account).unwrap()
    }

    fn existing(id: AccountId) -> Target {
        Target::Existing {
            id,
            currency: gbp(),
        }
    }

    fn figures(summary: &Summary) -> Vec<(String, &'static str)> {
        summary
            .counts
            .iter()
            .map(|count| (count.figure.clone(), count.label))
            .collect()
    }

    fn payees(rows: &[Row]) -> Vec<&str> {
        rows.iter()
            .filter_map(|row| match row {
                Row::New { payee, .. } | Row::Skipped { payee, .. } => Some(payee.as_str()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_first_import_shows_every_readable_line_as_new_newest_first() {
        let ledger = Ledger::open_in_memory().unwrap();
        let id = account(&ledger, "Everyday", "GBP");

        let prepared = prepare(
            &ledger,
            NOVEMBER,
            &mapping(),
            existing(id),
            "nov.csv",
            THIS_YEAR,
        )
        .unwrap();
        let summary = &prepared.summary;

        assert_eq!(
            summary.subtitle,
            "CSV \u{b7} 28 Nov \u{2013} 30 Nov 2026 \u{b7} 4 rows in the file"
        );
        assert_eq!(
            figures(summary),
            [
                ("3".to_owned(), "new rows to add"),
                ("0".to_owned(), "already here, skipped"),
                ("1".to_owned(), "line it couldn\u{2019}t read"),
            ]
        );
        assert_eq!(summary.counts[2].tone, Tone::Broken);
        assert_eq!(
            summary.rows[..3],
            [
                Row::ProblemsHead(
                    "1 line couldn\u{2019}t be read and won\u{2019}t be added".into()
                ),
                Row::Problem {
                    line: "Line 4".into(),
                    text: "31/11/2026,LANTERN COFFEE,-3.40".into(),
                    reason: "\u{201c}31/11/2026\u{201d} isn\u{2019}t a date".into(),
                },
                Row::NewHead {
                    text: "3 new rows, newest first".into(),
                    skipped: 0,
                },
            ]
        );
        assert_eq!(
            payees(&summary.rows),
            [
                "HILLSIDE PHARMACY",
                "GREENWAY SUPERMARKET",
                "TOWN HALL CAR PARK"
            ]
        );
        assert_eq!(
            summary.rows[3],
            Row::New {
                date: "30 Nov".into(),
                payee: "HILLSIDE PHARMACY".into(),
                amount: "\u{2212}\u{a3}14.20".into(),
                possible_duplicate: false,
            }
        );
        assert_eq!(summary.add_label(), "Add 3 rows");
        assert!(summary.skipped_rows.is_empty());
    }

    #[test]
    fn previewing_writes_nothing() {
        let ledger = Ledger::open_in_memory().unwrap();
        let id = account(&ledger, "Everyday", "GBP");
        let before = ledger.revision().unwrap();
        prepare(
            &ledger,
            NOVEMBER,
            &mapping(),
            existing(id),
            "nov.csv",
            THIS_YEAR,
        )
        .unwrap();
        prepare(
            &ledger,
            NOVEMBER,
            &mapping(),
            Target::New { currency: gbp() },
            "nov.csv",
            THIS_YEAR,
        )
        .unwrap();
        assert_eq!(ledger.revision().unwrap(), before);
        assert_eq!(ledger.list_accounts().unwrap().1.len(), 1);
    }

    #[test]
    fn importing_the_same_file_again_shows_nothing_new_and_adds_nothing() {
        let ledger = Ledger::open_in_memory().unwrap();
        let id = account(&ledger, "Everyday", "GBP");
        let first = prepare(
            &ledger,
            NOVEMBER,
            &mapping(),
            existing(id),
            "nov.csv",
            THIS_YEAR,
        )
        .unwrap();
        let committed = commit(&ledger, &first).unwrap();
        assert_eq!(
            committed,
            Committed {
                account: id,
                added: 3
            }
        );

        let again = prepare(
            &ledger,
            NOVEMBER,
            &mapping(),
            existing(id),
            "nov.csv",
            THIS_YEAR,
        )
        .unwrap();
        let summary = &again.summary;
        assert!(summary.nothing_new());
        assert_eq!(
            figures(summary)[..2],
            [
                ("0".to_owned(), "new rows to add"),
                ("3".to_owned(), "already here, skipped"),
            ]
        );
        assert!(summary.rows.contains(&Row::NewHead {
            text: "No new rows: everything in the file is already here".into(),
            skipped: 3,
        }));
        assert_eq!(payees(&summary.rows), Vec::<&str>::new());
        assert_eq!(
            payees(&summary.skipped_rows),
            [
                "HILLSIDE PHARMACY",
                "GREENWAY SUPERMARKET",
                "TOWN HALL CAR PARK"
            ]
        );

        let before = ledger.revision().unwrap();
        let committed = commit(&ledger, &again).unwrap();
        assert_eq!(committed.added, 0);
        let (_, page) = ledger.list_transactions(Some(id), None, 100).unwrap();
        assert_eq!(page.transactions.len(), 3);
        assert_ne!(ledger.revision().unwrap(), before);
    }

    #[test]
    fn a_new_account_is_created_only_when_the_rows_are_added() {
        let ledger = Ledger::open_in_memory().unwrap();
        let target = Target::New { currency: gbp() };
        let mut prepared =
            prepare(&ledger, NOVEMBER, &mapping(), target, "nov.csv", THIS_YEAR).unwrap();
        assert_eq!(prepared.summary.to_add, 3);
        assert!(ledger.list_accounts().unwrap().1.is_empty());

        let new = Account::new("Everyday", AccountKind::Current, gbp(), None).unwrap();
        prepared.preview.set_new_account(new).unwrap();
        assert!(ledger.list_accounts().unwrap().1.is_empty());
        let committed = commit(&ledger, &prepared).unwrap();
        assert_eq!(committed.added, 3);
        let (_, accounts) = ledger.list_accounts().unwrap();
        assert_eq!(accounts.len(), 1);
        assert_eq!(accounts[0].id, committed.account);
        assert_eq!(
            ledger.last_imported_account().unwrap(),
            Some(committed.account)
        );
    }

    #[test]
    fn a_new_account_in_another_currency_than_the_rows_were_read_in_is_refused() {
        let ledger = Ledger::open_in_memory().unwrap();
        let target = Target::New { currency: gbp() };
        let mut prepared =
            prepare(&ledger, NOVEMBER, &mapping(), target, "nov.csv", THIS_YEAR).unwrap();
        let euro = Currency::new("EUR").unwrap();
        let new = Account::new("Euro", AccountKind::Current, euro, None).unwrap();

        let refused = prepared.preview.set_new_account(new);

        assert!(
            matches!(refused, Err(LedgerError::StatementCurrency { .. })),
            "{refused:?}"
        );
        assert!(commit(&ledger, &prepared).is_err());
        assert!(ledger.list_accounts().unwrap().1.is_empty());
    }

    #[test]
    fn adding_the_rows_saves_the_mapping_they_were_read_with() {
        let ledger = Ledger::open_in_memory().unwrap();
        let id = account(&ledger, "Everyday", "GBP");
        let prepared = prepare(
            &ledger,
            NOVEMBER,
            &mapping(),
            existing(id),
            "nov.csv",
            THIS_YEAR,
        )
        .unwrap();
        assert!(
            ledger.csv_mappings().unwrap().is_empty(),
            "previewing saves nothing"
        );
        commit(&ledger, &prepared).unwrap();
        assert_eq!(ledger.csv_mappings().unwrap().get(&id), Some(&mapping()));

        let mut prepared = prepare(
            &ledger,
            NOVEMBER,
            &mapping(),
            Target::New { currency: gbp() },
            "nov.csv",
            THIS_YEAR,
        )
        .unwrap();
        let new = Account::new("Joint", AccountKind::Current, gbp(), None).unwrap();
        prepared.preview.set_new_account(new).unwrap();
        let committed = commit(&ledger, &prepared).unwrap();
        assert_eq!(
            ledger.csv_mappings().unwrap().get(&committed.account),
            Some(&mapping())
        );
    }

    #[test]
    fn lines_are_read_in_the_accounts_currency() {
        let ledger = Ledger::open_in_memory().unwrap();
        let yen = Currency::new("JPY").unwrap();
        let id = account(&ledger, "Tokyo", "JPY");
        let file = b"Date,Payee,Amount\n01/12/2026,KONBINI,-1050\n02/12/2026,CAFE,-4.50\n";

        let prepared = prepare(
            &ledger,
            file,
            &mapping(),
            Target::Existing { id, currency: yen },
            "nov.csv",
            THIS_YEAR,
        )
        .unwrap();

        let lines = prepared.preview.statement().lines();
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].amount, Money::from_minor(-1050, yen));
        assert_eq!(
            prepared.unreadable_rows[0].problem,
            RowProblem::Amount(AmountError::Money(ParseAmountError::TooPrecise {
                input: "-4.50".into(),
                currency: yen,
                exponent: 0,
            }))
        );
        assert_eq!(
            problem_message(&prepared.unreadable_rows[0].problem),
            "-4.50 has pence, but JPY has none"
        );
    }

    #[test]
    fn a_broken_file_is_refused_with_a_plain_sentence() {
        let utf16 = b"\xFF\xFED\x00a\x00t\x00e\x00";
        assert_eq!(
            detect_delimiter(utf16).unwrap_err(),
            "It\u{2019}s saved as UTF-16 text, which Stacktite can\u{2019}t read yet. Save it \
             as UTF-8 and import it again."
        );
        let binary = b"PK\x03\x04\x00\x00";
        assert!(
            detect_delimiter(binary)
                .unwrap_err()
                .contains("isn\u{2019}t a text file")
        );
        assert_eq!(detect_delimiter(NOVEMBER), Ok(CsvDelimiter::Comma));

        let ledger = Ledger::open_in_memory().unwrap();
        let id = account(&ledger, "Everyday", "GBP");
        assert!(
            prepare(
                &ledger,
                binary,
                &mapping(),
                existing(id),
                "nov.csv",
                THIS_YEAR
            )
            .is_err()
        );
    }

    #[test]
    fn a_file_of_junk_is_all_unreadable_rows_not_a_crash() {
        let ledger = Ledger::open_in_memory().unwrap();
        let id = account(&ledger, "Everyday", "GBP");
        let junk = b"Date,Payee,Amount\nhello\n\"unclosed,quote\n,,\n";
        let prepared = prepare(
            &ledger,
            junk,
            &mapping(),
            existing(id),
            "nov.csv",
            THIS_YEAR,
        )
        .unwrap();
        assert!(prepared.summary.nothing_new());
        assert!(!prepared.unreadable_rows.is_empty());
        assert_eq!(prepared.summary.counts.last().unwrap().tone, Tone::Broken);
    }

    #[test]
    fn an_empty_file_says_it_holds_no_transactions() {
        let ledger = Ledger::open_in_memory().unwrap();
        let id = account(&ledger, "Everyday", "GBP");
        let prepared = prepare(
            &ledger,
            b"Date,Payee,Amount\n",
            &mapping(),
            existing(id),
            "nov.csv",
            THIS_YEAR,
        )
        .unwrap();
        assert_eq!(prepared.summary.subtitle, "CSV \u{b7} 0 rows in the file");
        assert_eq!(
            prepared.summary.rows,
            [Row::NewHead {
                text: "The file holds no transactions".into(),
                skipped: 0,
            }]
        );
    }

    #[test]
    fn the_counts_add_up_to_the_rows_in_the_file() {
        let ledger = Ledger::open_in_memory().unwrap();
        let id = account(&ledger, "Everyday", "GBP");
        let first = prepare(
            &ledger,
            NOVEMBER,
            &mapping(),
            existing(id),
            "nov.csv",
            THIS_YEAR,
        )
        .unwrap();
        commit(&ledger, &first).unwrap();
        let more = b"Date,Payee,Amount\n\
            30/11/2026,HILLSIDE PHARMACY,-14.20\n\
            01/12/2026,CORNER SHOP,-2.00\n\
            junk\n";
        let prepared = prepare(
            &ledger,
            more,
            &mapping(),
            existing(id),
            "nov.csv",
            THIS_YEAR,
        )
        .unwrap();
        let total: usize = prepared
            .summary
            .counts
            .iter()
            .map(|count| count.figure.parse::<usize>().unwrap())
            .sum();
        assert_eq!(total, 3);
        assert!(prepared.summary.subtitle.ends_with("3 rows in the file"));
    }

    #[test]
    fn ranges_name_the_year_once_unless_it_changes() {
        let day = |y, m, d| Date::new(y, m, d).unwrap();
        assert_eq!(
            date_range(day(2026, 10, 1), day(2026, 11, 30)),
            "1 Oct \u{2013} 30 Nov 2026"
        );
        assert_eq!(
            date_range(day(2025, 12, 28), day(2026, 1, 3)),
            "28 Dec 2025 \u{2013} 3 Jan 2026"
        );
        assert_eq!(
            date_range(day(2026, 11, 30), day(2026, 11, 30)),
            "30 Nov 2026"
        );
    }

    #[test]
    fn every_row_problem_reads_as_a_plain_reason() {
        let gbp = gbp();
        for (problem, message) in [
            (
                RowProblem::MissingColumn {
                    column: 4,
                    columns: 3,
                },
                "Only 3 columns, so no column 5",
            ),
            (
                RowProblem::Date("31/11/2026".into()),
                "\u{201c}31/11/2026\u{201d} isn\u{2019}t a date",
            ),
            (
                RowProblem::Date(" ".into()),
                "A blank cell isn\u{2019}t a date",
            ),
            (
                RowProblem::Amount(AmountError::Malformed("2,840.00.1".into())),
                "\u{201c}2,840.00.1\u{201d} isn\u{2019}t an amount",
            ),
            (
                RowProblem::Amount(AmountError::Money(ParseAmountError::TooPrecise {
                    input: "4.505".into(),
                    currency: gbp,
                    exponent: 2,
                })),
                "4.505 has more decimal places than GBP\u{2019}s 2",
            ),
            (
                RowProblem::Amount(AmountError::Money(ParseAmountError::Overflow(
                    "99999999999999999999".into(),
                ))),
                "\u{201c}99999999999999999999\u{201d} is too large to be an amount",
            ),
            (RowProblem::NoAmount, "No amount in either column"),
            (
                RowProblem::BothAmounts,
                "An amount in both money in and money out",
            ),
            (
                RowProblem::BothSigns(SplitColumn::MoneyIn),
                "Money in holds amounts of both signs",
            ),
            (
                RowProblem::BothSigns(SplitColumn::MoneyOut),
                "Money out holds amounts of both signs",
            ),
            (
                RowProblem::RepeatedTransactionId {
                    id: "T1".into(),
                    first_line: 7,
                },
                "Same transaction id as line 7",
            ),
        ] {
            assert_eq!(problem_message(&problem), message, "{problem:?}");
        }
    }

    #[test]
    fn counts_group_their_thousands_and_say_one_row() {
        assert_eq!(figure(0), "0");
        assert_eq!(figure(1_204), "1,204");
        assert_eq!(plural_count(1, "row", "rows"), "1 row");
        assert_eq!(plural_count(2_000, "row", "rows"), "2,000 rows");
    }

    #[test]
    fn tabs_show_as_spaces_in_a_problem_line() {
        let row = UnreadableRow {
            line: 3,
            fields: vec!["a".into(), "b".into()],
            problem: RowProblem::NoAmount,
        };
        assert!(matches!(
            problem_row(&row, CsvDelimiter::Tab),
            Row::Problem { text, .. } if text == "a  b"
        ));
    }
}
