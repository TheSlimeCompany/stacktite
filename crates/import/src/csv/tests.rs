use stacktite_core::{DateOrder, DecimalSeparator, PendingMarker};

use super::*;

pub(super) const UK_CURRENT: &[u8] = include_bytes!("fixtures/uk_current.csv");
pub(super) const EU_SPLIT_COLUMNS: &[u8] = include_bytes!("fixtures/eu_split_columns.csv");
pub(super) const US_CARD: &[u8] = include_bytes!("fixtures/us_card.csv");

pub(super) fn currency(code: &str) -> Currency {
    Currency::new(code).unwrap()
}

pub(super) fn simple_mapping() -> CsvMapping {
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

pub(super) fn uk_current_mapping() -> CsvMapping {
    CsvMapping {
        date_column: 0,
        amount: AmountColumns::Signed(3),
        payee_column: 2,
        memo_column: Some(1),
        ..simple_mapping()
    }
}

pub(super) fn eu_split_columns_mapping() -> CsvMapping {
    CsvMapping {
        delimiter: CsvDelimiter::Semicolon,
        header_rows: 3,
        date_column: 0,
        date_order: DateOrder::DayMonthYear,
        amount: AmountColumns::Split {
            money_in: 4,
            money_out: 3,
        },
        money_out: MoneyOut::Positive,
        decimal_separator: DecimalSeparator::Comma,
        payee_column: 1,
        memo_column: Some(2),
        pending: None,
        transaction_id_column: None,
    }
}

pub(super) fn us_card_mapping() -> CsvMapping {
    CsvMapping {
        delimiter: CsvDelimiter::Comma,
        header_rows: 1,
        date_column: 1,
        date_order: DateOrder::MonthDayYear,
        amount: AmountColumns::Signed(4),
        money_out: MoneyOut::Positive,
        decimal_separator: DecimalSeparator::Point,
        payee_column: 3,
        memo_column: Some(5),
        pending: Some(PendingMarker {
            column: 0,
            value: "Pending".to_owned(),
        }),
        transaction_id_column: Some(2),
    }
}

fn parse_gbp(text: &str, mapping: &CsvMapping) -> ParsedCsv {
    parse(text.as_bytes(), mapping, currency("GBP")).unwrap()
}

type Summary = (String, String, String, Option<String>, Option<String>);

fn summary(parsed: &ParsedCsv) -> Vec<Summary> {
    parsed
        .statement
        .lines()
        .iter()
        .map(|line| {
            (
                line.posted.to_iso_string(),
                line.amount.to_decimal_string(),
                line.payee.clone(),
                line.memo.clone(),
                line.bank_transaction_id.clone(),
            )
        })
        .collect()
}

fn s(posted: &str, amount: &str, payee: &str, memo: Option<&str>, id: Option<&str>) -> Summary {
    (
        posted.to_owned(),
        amount.to_owned(),
        payee.to_owned(),
        memo.map(str::to_owned),
        id.map(str::to_owned),
    )
}

fn problems(parsed: &ParsedCsv) -> Vec<(u64, RowProblem)> {
    parsed
        .unreadable_rows
        .iter()
        .map(|row| (row.line, row.problem.clone()))
        .collect()
}

fn fingerprint_texts(parsed: &ParsedCsv) -> Vec<&str> {
    parsed
        .statement
        .fingerprints()
        .iter()
        .map(|print| print.as_str())
        .collect()
}

#[test]
fn reads_a_uk_style_current_account_file() {
    let parsed = parse(UK_CURRENT, &uk_current_mapping(), currency("GBP")).unwrap();
    assert_eq!(
        summary(&parsed),
        [
            s("2026-12-12", "-4.50", "COSTA COFFEE", Some("DEB"), None),
            s("2026-12-12", "-4.50", "COSTA COFFEE", Some("DEB"), None),
            s(
                "2026-12-11",
                "2500.00",
                "ACME LTD, SALARY",
                Some("BGC"),
                None
            ),
            s(
                "2026-12-10",
                "-85.20",
                "OCTOPUS \"ENERGY\"",
                Some("DD"),
                None
            ),
        ]
    );
    assert_eq!(parsed.unreadable_rows, []);
    assert_eq!(parsed.pending_skipped, 0);
    assert_eq!(parsed.statement.account(), &StatementAccount::default());
}

#[test]
fn reads_a_european_style_file_with_split_columns_in_windows_1252() {
    let parsed = parse(
        EU_SPLIT_COLUMNS,
        &eu_split_columns_mapping(),
        currency("EUR"),
    )
    .unwrap();
    assert_eq!(
        summary(&parsed),
        [
            s(
                "2026-12-03",
                "-3.20",
                "Bäckerei Müller",
                Some("Brötchen"),
                None
            ),
            s(
                "2026-12-02",
                "-12.50",
                "Café Zentral",
                Some("Kaffee; Kuchen"),
                None
            ),
            s(
                "2026-12-01",
                "3150.00",
                "Arbeitgeber GmbH",
                Some("Gehalt Dezember"),
                None
            ),
            s(
                "2026-11-30",
                "-1200.00",
                "Hausverwaltung",
                Some("Miete\r\nDezember"),
                None
            ),
        ]
    );
    assert_eq!(problems(&parsed), [(10, RowProblem::Date(String::new()))]);
    assert_eq!(
        parsed.unreadable_rows[0].fields,
        ["", "", "Summe", "1.215,70", "3.150,00"]
    );
}

#[test]
fn reads_a_us_style_card_file_with_pending_lines_and_transaction_ids() {
    let parsed = parse(US_CARD, &us_card_mapping(), currency("USD")).unwrap();
    assert_eq!(
        summary(&parsed),
        [
            s(
                "2026-12-13",
                "-54.10",
                "GROCER, INC.",
                Some("Weekly shop"),
                Some("REF-1003")
            ),
            s(
                "2026-12-12",
                "500.00",
                "ONLINE PAYMENT THANK YOU",
                None,
                Some("REF-1002")
            ),
            s(
                "2026-12-12",
                "-4.50",
                "CAFÉ NOIR",
                Some("Line one\nline two"),
                Some("REF-1001")
            ),
            s("2026-12-10", "-2.00", "PARKING", None, None),
        ]
    );
    assert_eq!(parsed.pending_skipped, 1);
    assert_eq!(
        problems(&parsed),
        [
            (
                7,
                RowProblem::RepeatedTransactionId {
                    id: "REF-1001".to_owned(),
                    first_line: 5,
                }
            ),
            (9, RowProblem::Date(String::new())),
        ]
    );
}

#[test]
fn produces_the_recorded_fingerprints() {
    let uk = parse(UK_CURRENT, &uk_current_mapping(), currency("GBP")).unwrap();
    assert_eq!(
        fingerprint_texts(&uk),
        [
            "2026-12-12|-4.50|costa coffee|0",
            "2026-12-12|-4.50|costa coffee|1",
            "2026-12-11|2500.00|acme ltd, salary|0",
            "2026-12-10|-85.20|octopus \"energy\"|0",
        ]
    );

    let eu = parse(
        EU_SPLIT_COLUMNS,
        &eu_split_columns_mapping(),
        currency("EUR"),
    )
    .unwrap();
    assert_eq!(
        fingerprint_texts(&eu),
        [
            "2026-12-03|-3.20|bäckerei müller|0",
            "2026-12-02|-12.50|café zentral|0",
            "2026-12-01|3150.00|arbeitgeber gmbh|0",
            "2026-11-30|-1200.00|hausverwaltung|0",
        ]
    );

    let us = parse(US_CARD, &us_card_mapping(), currency("USD")).unwrap();
    assert_eq!(
        fingerprint_texts(&us),
        [
            "2026-12-13|-54.10|grocer, inc.|0",
            "2026-12-12|500.00|online payment thank you|0",
            "2026-12-12|-4.50|café noir|0",
            "2026-12-10|-2.00|parking|0",
        ]
    );
    let ids: Vec<_> = us
        .statement
        .lines()
        .iter()
        .map(|line| line.bank_transaction_id.as_deref())
        .collect();
    assert_eq!(
        ids,
        [Some("REF-1003"), Some("REF-1002"), Some("REF-1001"), None]
    );
}

#[test]
fn reads_comma_semicolon_and_tab_delimited_files_alike() {
    let expected = [s("2026-12-12", "-4.50", "Costa; Coffee, Ltd", None, None)];
    for (delimiter, text) in [
        (
            CsvDelimiter::Comma,
            "Date,Payee,Amount\n12/12/2026,\"Costa; Coffee, Ltd\",-4.50\n",
        ),
        (
            CsvDelimiter::Semicolon,
            "Date;Payee;Amount\n12/12/2026;\"Costa; Coffee, Ltd\";-4.50\n",
        ),
        (
            CsvDelimiter::Tab,
            "Date\tPayee\tAmount\n12/12/2026\tCosta; Coffee, Ltd\t-4.50\n",
        ),
    ] {
        let mapping = CsvMapping {
            delimiter,
            ..simple_mapping()
        };
        let parsed = parse_gbp(text, &mapping);
        assert_eq!(summary(&parsed), expected, "{delimiter:?}");
        assert_eq!(
            preview(text.as_bytes(), None, 10).unwrap().delimiter,
            delimiter
        );
    }
}

#[test]
fn reads_quoted_fields_holding_delimiters_quotes_and_line_breaks() {
    let text = "Date,Payee,Amount\r\n\
                12/12/2026,\"Smith, \"\"J\"\"\r\nand Co\",-4.50\r\n\
                13/12/2026,Next,-1.00\r\n";
    let parsed = parse_gbp(text, &simple_mapping());
    assert_eq!(
        summary(&parsed),
        [
            s("2026-12-12", "-4.50", "Smith, \"J\"\r\nand Co", None, None),
            s("2026-12-13", "-1.00", "Next", None, None),
        ]
    );
}

#[test]
fn reads_utf8_with_or_without_a_byte_order_mark_and_windows_1252_alike() {
    let text = "Date,Payee,Amount\n12/12/2026,Café Crème,-4.50\n";
    let mut with_bom = b"\xEF\xBB\xBF".to_vec();
    with_bom.extend_from_slice(text.as_bytes());
    let windows_1252 = b"Date,Payee,Amount\n12/12/2026,Caf\xE9 Cr\xE8me,-4.50\n";
    let expected = [s("2026-12-12", "-4.50", "Café Crème", None, None)];
    for bytes in [text.as_bytes(), &with_bom, windows_1252] {
        let parsed = parse(bytes, &simple_mapping(), currency("GBP")).unwrap();
        assert_eq!(summary(&parsed), expected);
        assert_eq!(parsed.unreadable_rows, []);
    }
}

#[test]
fn reads_the_first_column_of_a_file_with_a_byte_order_mark() {
    let mut bytes = b"\xEF\xBB\xBF".to_vec();
    bytes.extend_from_slice(b"12/12/2026,Costa,-4.50\n");
    let mapping = CsvMapping {
        header_rows: 0,
        ..simple_mapping()
    };
    let parsed = parse(&bytes, &mapping, currency("GBP")).unwrap();
    assert_eq!(parsed.statement.lines().len(), 1);
    assert_eq!(parsed.unreadable_rows, []);
}

#[test]
fn refuses_a_file_that_is_not_text() {
    assert_eq!(
        parse(b"\xFF\xFED\x00a\x00", &simple_mapping(), currency("GBP")),
        Err(CsvError::Decode(DecodeError::Utf16))
    );
    assert_eq!(
        preview(b"\xFF\xFED\x00a\x00", None, 10),
        Err(CsvError::Decode(DecodeError::Utf16))
    );
}

#[test]
fn skips_blank_rows_without_counting_them_as_header_rows() {
    let text =
        "\n\nDate,Payee,Amount\n\n , ,\n12/12/2026,Costa,-4.50\n,,\n\n13/12/2026,Pret,-3.00\n\n";
    let parsed = parse_gbp(text, &simple_mapping());
    assert_eq!(
        summary(&parsed),
        [
            s("2026-12-12", "-4.50", "Costa", None, None),
            s("2026-12-13", "-3.00", "Pret", None, None),
        ]
    );
    assert_eq!(parsed.unreadable_rows, []);
}

#[test]
fn skips_blank_rows_between_header_rows_without_counting_them() {
    let text = "Statement,,\n\nAccount,12345678,\n,,\n \nDate,Payee,Amount\n\n\
                12/12/2026,Costa,-4.50\n13/12/2026,Pret,-3.00\n";
    let mapping = CsvMapping {
        header_rows: 3,
        ..simple_mapping()
    };
    let parsed = parse_gbp(text, &mapping);
    assert_eq!(
        summary(&parsed),
        [
            s("2026-12-12", "-4.50", "Costa", None, None),
            s("2026-12-13", "-3.00", "Pret", None, None),
        ]
    );
    assert_eq!(parsed.unreadable_rows, []);
}

#[test]
fn counts_the_blank_rows_before_each_row_whatever_the_line_endings() {
    for ending in ["\n", "\r\n", "\r"] {
        let text = [
            "",
            "Statement",
            "",
            " , ",
            "Date,Payee,Amount",
            "12/12/2026,\"Two",
            "",
            "lines\",-1.00",
            "13/12/2026,Pret,-3.00",
            ",,",
            "",
            "14/12/2026,Costa,-4.50",
            "",
        ]
        .join(ending);
        let preview = preview(text.as_bytes(), None, 10).unwrap();
        let rows: Vec<(u64, u64)> = preview
            .rows
            .iter()
            .map(|row| (row.line, row.blank_rows_before))
            .collect();
        assert_eq!(
            rows,
            [(2, 1), (5, 2), (6, 0), (9, 0), (12, 2)],
            "{ending:?}"
        );
    }
}

#[test]
fn counts_the_blank_line_above_the_header_of_a_german_export() {
    let preview = preview(EU_SPLIT_COLUMNS, None, 4).unwrap();
    let blank: Vec<u64> = preview
        .rows
        .iter()
        .map(|row| row.blank_rows_before)
        .collect();
    assert_eq!(blank, [0, 0, 1, 0]);
}

#[test]
fn reports_trailing_junk_and_footer_totals_instead_of_importing_them() {
    let text = "Date,Payee,Amount\n\
                12/12/2026,Costa,-4.50\n\
                Total,,-4.50\n\
                Closing balance,\"1,234.56\"\n\
                End of statement\n\
                \u{1a}\n";
    let parsed = parse_gbp(text, &simple_mapping());
    assert_eq!(
        summary(&parsed),
        [s("2026-12-12", "-4.50", "Costa", None, None)]
    );
    assert_eq!(
        problems(&parsed),
        [
            (3, RowProblem::Date("Total".to_owned())),
            (4, RowProblem::Date("Closing balance".to_owned())),
            (5, RowProblem::Date("End of statement".to_owned())),
            (6, RowProblem::Date("\u{1a}".to_owned())),
        ]
    );
}

#[test]
fn reports_a_row_that_does_not_fit_with_its_line_number_and_reads_on() {
    let text = "Date,Payee,Amount\n\
                12/12/2026,Costa,-4.50\n\
                13/12/2026,Short row\n\
                2026-12-14,Wrong date order,-1.00\n\
                15/12/2026,Bad amount,four\n\
                16/12/2026,Pret,-3.00\n";
    let parsed = parse_gbp(text, &simple_mapping());
    assert_eq!(
        summary(&parsed),
        [
            s("2026-12-12", "-4.50", "Costa", None, None),
            s("2026-12-16", "-3.00", "Pret", None, None),
        ]
    );
    assert_eq!(
        problems(&parsed),
        [
            (
                3,
                RowProblem::MissingColumn {
                    column: 2,
                    columns: 2
                }
            ),
            (4, RowProblem::Date("2026-12-14".to_owned())),
            (
                5,
                RowProblem::Amount(AmountError::Malformed("four".to_owned()))
            ),
        ]
    );
    assert_eq!(
        parsed.unreadable_rows[0].fields,
        ["13/12/2026", "Short row"]
    );
}

#[test]
fn numbers_rows_by_the_line_they_start_on_whatever_the_line_endings() {
    for ending in ["\n", "\r\n", "\r"] {
        let text = [
            "Date,Payee,Amount",
            "",
            "bad,Costa,-4.50",
            "12/12/2026,\"Two",
            "lines\",-1.00",
            "",
            "",
            "bad,Pret,-3.00",
            "bad,Last,-1.00",
        ]
        .join(ending);
        let parsed = parse_gbp(&text, &simple_mapping());
        let lines: Vec<u64> = parsed.unreadable_rows.iter().map(|row| row.line).collect();
        assert_eq!(lines, [3, 8, 9], "{ending:?}");
        let preview = preview(text.as_bytes(), None, 10).unwrap();
        let lines: Vec<u64> = preview.rows.iter().map(|row| row.line).collect();
        assert_eq!(lines, [1, 3, 4, 8, 9], "{ending:?}");
    }
}

#[test]
fn reports_an_amount_written_with_the_wrong_decimal_separator() {
    let text = "Date;Payee;Amount\n12/12/2026;Costa;-4,50\n";
    let mapping = CsvMapping {
        delimiter: CsvDelimiter::Semicolon,
        ..simple_mapping()
    };
    let parsed = parse_gbp(text, &mapping);
    assert_eq!(parsed.statement.lines(), []);
    assert_eq!(
        problems(&parsed),
        [(
            2,
            RowProblem::Amount(AmountError::Malformed("-4,50".to_owned()))
        )]
    );
}

#[test]
fn reports_an_amount_with_more_decimal_places_than_the_currency() {
    let text = "Date,Payee,Amount\n12/12/2026,Costa,-4.505\n12/12/2026,Pret,-450\n";
    let parsed = parse(text.as_bytes(), &simple_mapping(), currency("JPY")).unwrap();
    assert_eq!(
        summary(&parsed),
        [s("2026-12-12", "-450", "Pret", None, None)]
    );
    assert!(matches!(
        problems(&parsed)[..],
        [(
            2,
            RowProblem::Amount(AmountError::Money(ParseAmountError::TooPrecise { .. }))
        )]
    ));
}

#[test]
fn skips_and_counts_pending_lines_whatever_else_they_hold() {
    let text = "Status,Date,Payee,Amount\n\
                pending ,,Corner Deli,\n\
                PENDING,14/12/2026,Corner Deli,-8.75\n\
                Posted,13/12/2026,Costa,-4.50\n\
                ,12/12/2026,Pret,-3.00\n";
    let mapping = CsvMapping {
        date_column: 1,
        payee_column: 2,
        amount: AmountColumns::Signed(3),
        pending: Some(PendingMarker {
            column: 0,
            value: " Pending".to_owned(),
        }),
        ..simple_mapping()
    };
    let parsed = parse_gbp(text, &mapping);
    assert_eq!(parsed.pending_skipped, 2);
    assert_eq!(
        summary(&parsed),
        [
            s("2026-12-13", "-4.50", "Costa", None, None),
            s("2026-12-12", "-3.00", "Pret", None, None),
        ]
    );
    assert_eq!(parsed.unreadable_rows, []);
}

#[test]
fn keeps_transaction_ids_as_exact_text_apart_from_surrounding_whitespace() {
    let text = "Date,Payee,Amount,Id\n\
                12/12/2026,Costa,-4.50,  Ab 01/x  \n\
                12/12/2026,Costa,-4.50,ab 01/x\n\
                12/12/2026,Pret,-3.00,   \n\
                12/12/2026,Pret,-3.00,\n";
    let mapping = CsvMapping {
        transaction_id_column: Some(3),
        ..simple_mapping()
    };
    let parsed = parse_gbp(text, &mapping);
    let ids: Vec<_> = parsed
        .statement
        .lines()
        .iter()
        .map(|line| line.bank_transaction_id.as_deref())
        .collect();
    assert_eq!(ids, [Some("Ab 01/x"), Some("ab 01/x"), None, None]);
    assert_eq!(parsed.unreadable_rows, []);
}

#[test]
fn reports_a_repeated_transaction_id_and_keeps_the_first() {
    let text = "Status,Date,Payee,Amount,Id\n\
                Pending,12/12/2026,Deli,-1.00,T1\n\
                Posted,bad date,Deli,-1.00,T1\n\
                Posted,12/12/2026,Costa,-4.50,T1\n\
                Posted,12/12/2026,Pret,-3.00,T2\n\
                Posted,13/12/2026,Costa again,-4.50, T1 \n";
    let mapping = CsvMapping {
        date_column: 1,
        payee_column: 2,
        amount: AmountColumns::Signed(3),
        pending: Some(PendingMarker {
            column: 0,
            value: "Pending".to_owned(),
        }),
        transaction_id_column: Some(4),
        ..simple_mapping()
    };
    let parsed = parse_gbp(text, &mapping);
    assert_eq!(
        summary(&parsed),
        [
            s("2026-12-12", "-4.50", "Costa", None, Some("T1")),
            s("2026-12-12", "-3.00", "Pret", None, Some("T2")),
        ]
    );
    assert_eq!(
        problems(&parsed),
        [
            (3, RowProblem::Date("bad date".to_owned())),
            (
                6,
                RowProblem::RepeatedTransactionId {
                    id: "T1".to_owned(),
                    first_line: 4
                }
            ),
        ]
    );
}

#[test]
fn reads_split_amount_columns() {
    let text = "Date,Payee,In,Out\n\
                12/12/2026,Costa,,4.50\n\
                12/12/2026,Salary,100.00,\n\
                12/12/2026,Zero out,100.00,0.00\n\
                12/12/2026,Zero in,0.00,3.00\n\
                12/12/2026,Fee waived,0.00,0.00\n\
                12/12/2026,Nothing,,\n\
                12/12/2026,Both,1.00,2.00\n";
    let mapping = CsvMapping {
        amount: AmountColumns::Split {
            money_in: 2,
            money_out: 3,
        },
        money_out: MoneyOut::Positive,
        ..simple_mapping()
    };
    let parsed = parse_gbp(text, &mapping);
    let amounts: Vec<_> = summary(&parsed)
        .into_iter()
        .map(|(_, amount, payee, _, _)| (payee, amount))
        .collect();
    assert_eq!(
        amounts,
        [
            ("Costa".to_owned(), "-4.50".to_owned()),
            ("Salary".to_owned(), "100.00".to_owned()),
            ("Zero out".to_owned(), "100.00".to_owned()),
            ("Zero in".to_owned(), "-3.00".to_owned()),
            ("Fee waived".to_owned(), "0.00".to_owned()),
        ]
    );
    assert_eq!(
        problems(&parsed),
        [(7, RowProblem::NoAmount), (8, RowProblem::BothAmounts)]
    );
}

pub(super) fn kestrel(out_sign: &str, in_sign: &str) -> String {
    format!(
        "Kestrel Bank statement\n\
         Txn ID\tDate\tMerchant\tPaid out\tPaid in\tNotes\n\
         K-104\t2026-12-04\tCorner Cafe\t{out_sign}3.20\t\tFlat white\n\
         K-103\t2026-12-03\tPayroll\t\t{in_sign}1850.00\tDecember\n\
         K-102\t2026-12-02\tBookshop\t{out_sign}29.99\t\t\n\
         K-101\t2026-12-01\tBookshop refund\t\t{in_sign}5.00\t\n"
    )
}

pub(super) fn kestrel_mapping(money_out: MoneyOut) -> CsvMapping {
    CsvMapping {
        delimiter: CsvDelimiter::Tab,
        header_rows: 2,
        date_column: 1,
        date_order: DateOrder::YearMonthDay,
        amount: AmountColumns::Split {
            money_in: 4,
            money_out: 3,
        },
        money_out,
        decimal_separator: DecimalSeparator::Point,
        payee_column: 2,
        memo_column: Some(5),
        pending: None,
        transaction_id_column: Some(0),
    }
}

fn kestrel_amounts(text: &str) -> Vec<(String, String)> {
    let expected = [MoneyOut::Negative, MoneyOut::Positive].map(|money_out| {
        let parsed = parse_gbp(text, &kestrel_mapping(money_out));
        assert_eq!(problems(&parsed), []);
        summary(&parsed)
            .into_iter()
            .map(|(_, amount, payee, _, _)| (payee, amount))
            .collect::<Vec<_>>()
    });
    let [negative, positive] = expected;
    assert_eq!(
        negative, positive,
        "the money out setting changed the amounts"
    );
    negative
}

fn pairs(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs
        .iter()
        .map(|(payee, amount)| ((*payee).to_owned(), (*amount).to_owned()))
        .collect()
}

#[test]
fn reads_a_split_money_out_column_written_as_positive_as_money_out() {
    assert_eq!(
        kestrel_amounts(&kestrel("", "")),
        pairs(&[
            ("Corner Cafe", "-3.20"),
            ("Payroll", "1850.00"),
            ("Bookshop", "-29.99"),
            ("Bookshop refund", "5.00"),
        ])
    );
}

#[test]
fn reads_a_split_money_out_column_written_as_negative_as_money_out() {
    assert_eq!(
        kestrel_amounts(&kestrel("-", "")),
        pairs(&[
            ("Corner Cafe", "-3.20"),
            ("Payroll", "1850.00"),
            ("Bookshop", "-29.99"),
            ("Bookshop refund", "5.00"),
        ])
    );
}

#[test]
fn reads_a_split_money_in_column_as_money_in_whichever_sign_it_is_written_with() {
    let expected = pairs(&[
        ("Corner Cafe", "-3.20"),
        ("Payroll", "1850.00"),
        ("Bookshop", "-29.99"),
        ("Bookshop refund", "5.00"),
    ]);
    assert_eq!(kestrel_amounts(&kestrel("", "-")), expected);
    assert_eq!(kestrel_amounts(&kestrel("-", "-")), expected);
}

#[test]
fn split_columns_read_before_with_the_right_setting_keep_their_fingerprints() {
    let fingerprints = |text: &str, money_out| {
        let parsed = parse_gbp(text, &kestrel_mapping(money_out));
        fingerprint_texts(&parsed)
            .into_iter()
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    let recorded = [
        "2026-12-04|-3.20|corner cafe|0",
        "2026-12-03|1850.00|payroll|0",
        "2026-12-02|-29.99|bookshop|0",
        "2026-12-01|5.00|bookshop refund|0",
    ];
    assert_eq!(fingerprints(&kestrel("", ""), MoneyOut::Positive), recorded);
    assert_eq!(
        fingerprints(&kestrel("-", ""), MoneyOut::Negative),
        recorded
    );

    let eu = parse(
        EU_SPLIT_COLUMNS,
        &CsvMapping {
            money_out: MoneyOut::Negative,
            ..eu_split_columns_mapping()
        },
        currency("EUR"),
    )
    .unwrap();
    assert_eq!(
        fingerprint_texts(&eu),
        [
            "2026-12-03|-3.20|bäckerei müller|0",
            "2026-12-02|-12.50|café zentral|0",
            "2026-12-01|3150.00|arbeitgeber gmbh|0",
            "2026-11-30|-1200.00|hausverwaltung|0",
        ]
    );
}

#[test]
fn reports_split_amounts_whose_sign_differs_from_the_rest_of_their_column() {
    let text = "Date,Payee,In,Out\n\
                12/12/2026,Refund,,-5.00\n\
                12/12/2026,Costa,,4.50\n\
                12/12/2026,Tesco,,30.00\n\
                12/12/2026,Fee waived,,0.00\n\
                12/12/2026,Salary,100.00,\n\
                12/12/2026,Clawback,-20.00,\n";
    let mapping = CsvMapping {
        amount: AmountColumns::Split {
            money_in: 2,
            money_out: 3,
        },
        ..simple_mapping()
    };
    let parsed = parse_gbp(text, &mapping);
    let amounts: Vec<_> = summary(&parsed)
        .into_iter()
        .map(|(_, amount, payee, _, _)| (payee, amount))
        .collect();
    assert_eq!(
        amounts,
        pairs(&[
            ("Costa", "-4.50"),
            ("Tesco", "-30.00"),
            ("Fee waived", "0.00")
        ])
    );
    assert_eq!(
        problems(&parsed),
        [
            (2, RowProblem::BothSigns(SplitColumn::MoneyOut)),
            (6, RowProblem::BothSigns(SplitColumn::MoneyIn)),
            (7, RowProblem::BothSigns(SplitColumn::MoneyIn)),
        ]
    );

    let rows = sample(text.as_bytes(), &mapping, currency("GBP"), 1).unwrap();
    assert_eq!(
        rows[0].reading,
        Reading::Unreadable(RowProblem::BothSigns(SplitColumn::MoneyOut))
    );
}

#[test]
fn a_split_amount_reported_for_its_sign_leaves_its_transaction_id_free() {
    let text = "Id,Date,Payee,In,Out\n\
                T1,12/12/2026,Refund,,-5.00\n\
                T1,12/12/2026,Costa,,4.50\n\
                T2,12/12/2026,Tesco,,30.00\n";
    let mapping = CsvMapping {
        date_column: 1,
        payee_column: 2,
        amount: AmountColumns::Split {
            money_in: 3,
            money_out: 4,
        },
        transaction_id_column: Some(0),
        ..simple_mapping()
    };
    let parsed = parse_gbp(text, &mapping);
    assert_eq!(
        problems(&parsed),
        [(2, RowProblem::BothSigns(SplitColumn::MoneyOut))]
    );
    assert_eq!(parsed.statement.lines().len(), 2);
}

#[test]
fn turns_round_a_file_that_writes_money_out_as_positive() {
    let text = "Date,Payee,Amount\n12/12/2026,Costa,4.50\n12/12/2026,Repayment,-100.00\n12/12/2026,Nil,0.00\n";
    let mapping = CsvMapping {
        money_out: MoneyOut::Positive,
        ..simple_mapping()
    };
    let parsed = parse_gbp(text, &mapping);
    let amounts: Vec<_> = parsed
        .statement
        .lines()
        .iter()
        .map(|line| line.amount.to_decimal_string())
        .collect();
    assert_eq!(amounts, ["-4.50", "100.00", "0.00"]);
}

#[test]
fn reports_an_amount_too_large_to_turn_round() {
    let text = "Date,Payee,Amount\n12/12/2026,Huge,-92233720368547758.08\n";
    let mapping = CsvMapping {
        money_out: MoneyOut::Positive,
        ..simple_mapping()
    };
    let parsed = parse_gbp(text, &mapping);
    assert_eq!(parsed.statement.lines(), []);
    assert_eq!(
        problems(&parsed),
        [(
            2,
            RowProblem::Amount(AmountError::Money(ParseAmountError::Overflow(
                "-92233720368547758.08".to_owned()
            )))
        )]
    );
}

#[test]
fn trims_the_payee_and_drops_a_blank_memo() {
    let text = "Date,Payee,Amount,Memo\n12/12/2026,  Costa Coffee ,-4.50,   \n";
    let mapping = CsvMapping {
        memo_column: Some(3),
        ..simple_mapping()
    };
    let parsed = parse_gbp(text, &mapping);
    assert_eq!(
        summary(&parsed),
        [s("2026-12-12", "-4.50", "Costa Coffee", None, None)]
    );
}

#[test]
fn reads_a_tab_delimited_file_with_iso_dates_and_times() {
    let text = "Transaction ID\tDate\tName\tAmount\tCurrency\n\
                tx_0001\t2026-12-12T08:15:00Z\tCosta Coffee\t-4.50\tGBP\n\
                tx_0002\t2026-12-12 17:40:00\tPret\t-3.00\tGBP\n";
    let mapping = CsvMapping {
        delimiter: CsvDelimiter::Tab,
        date_column: 1,
        date_order: DateOrder::YearMonthDay,
        payee_column: 2,
        amount: AmountColumns::Signed(3),
        transaction_id_column: Some(0),
        ..simple_mapping()
    };
    let parsed = parse_gbp(text, &mapping);
    assert_eq!(
        summary(&parsed),
        [
            s("2026-12-12", "-4.50", "Costa Coffee", None, Some("tx_0001")),
            s("2026-12-12", "-3.00", "Pret", None, Some("tx_0002")),
        ]
    );
}

#[test]
fn refuses_a_mapping_with_one_column_for_money_in_and_out() {
    let mapping = CsvMapping {
        amount: AmountColumns::Split {
            money_in: 2,
            money_out: 2,
        },
        ..simple_mapping()
    };
    assert_eq!(
        parse(b"", &mapping, currency("GBP")),
        Err(CsvError::SameAmountColumns(2))
    );
}

#[test]
fn reads_an_empty_file_or_one_with_only_headers_as_an_empty_statement() {
    for text in ["", "\n\n", "Date,Payee,Amount\n"] {
        let parsed = parse_gbp(text, &simple_mapping());
        assert_eq!(parsed.statement.lines(), [], "{text:?}");
        assert_eq!(parsed.unreadable_rows, []);
        assert_eq!(parsed.pending_skipped, 0);
    }
}

#[test]
fn previews_the_first_rows_with_their_line_numbers() {
    let preview = preview(EU_SPLIT_COLUMNS, None, 4).unwrap();
    assert_eq!(preview.encoding, TextEncoding::Windows1252);
    assert_eq!(preview.delimiter, CsvDelimiter::Semicolon);
    let rows: Vec<_> = preview
        .rows
        .iter()
        .map(|row| (row.line, row.fields.join("|")))
        .collect();
    assert_eq!(
        rows,
        [
            (1, "Kontoauszug|Girokonto".to_owned()),
            (2, "Kontonummer|DE00 0000 0000 0000 0000 00".to_owned()),
            (
                4,
                "Buchungstag|Empfänger|Verwendungszweck|Soll|Haben".to_owned()
            ),
            (5, "03.12.2026|Bäckerei Müller|Brötchen|3,20|".to_owned()),
        ]
    );
}

#[test]
fn previews_with_the_delimiter_asked_for() {
    let preview = preview(UK_CURRENT, Some(CsvDelimiter::Semicolon), 1).unwrap();
    assert_eq!(preview.encoding, TextEncoding::Utf8);
    assert_eq!(preview.delimiter, CsvDelimiter::Semicolon);
    assert_eq!(
        preview.rows[0].fields,
        ["Date,Type,Description,Amount,Balance"]
    );
}

#[test]
fn detects_each_fixture_s_delimiter() {
    assert_eq!(
        preview(UK_CURRENT, None, 0).unwrap().delimiter,
        CsvDelimiter::Comma
    );
    assert_eq!(
        preview(EU_SPLIT_COLUMNS, None, 0).unwrap().delimiter,
        CsvDelimiter::Semicolon
    );
    assert_eq!(
        preview(US_CARD, None, 0).unwrap().delimiter,
        CsvDelimiter::Comma
    );
}

#[test]
fn detects_semicolons_in_a_file_with_decimal_commas() {
    let text = "12.12.2026;Costa;-4,50;1.234,56\n13.12.2026;Pret;-3,00;1.231,56\n";
    assert_eq!(
        preview(text.as_bytes(), None, 10).unwrap().delimiter,
        CsvDelimiter::Semicolon
    );
}

#[test]
fn takes_a_file_no_delimiter_splits_to_be_comma_separated() {
    let preview = preview(b"one\ntwo\n", None, 10).unwrap();
    assert_eq!(preview.delimiter, CsvDelimiter::Comma);
    assert_eq!(preview.rows.len(), 2);
}

#[test]
fn samples_the_first_rows_after_the_headers_as_parse_reads_them() {
    let rows = sample(US_CARD, &us_card_mapping(), currency("USD"), 5).unwrap();
    let read: Vec<_> = rows
        .iter()
        .map(|row| {
            let reading = match &row.reading {
                Reading::Posted(line) => format!(
                    "{} {} {}",
                    line.posted.to_iso_string(),
                    line.amount.to_decimal_string(),
                    line.payee
                ),
                Reading::Pending(posted) => format!(
                    "pending {}",
                    posted.map_or_else(String::new, |date| date.to_iso_string())
                ),
                Reading::Unreadable(problem) => format!("unreadable: {problem}"),
            };
            (row.line, reading)
        })
        .collect();
    assert_eq!(
        read,
        [
            (2, "pending 2026-12-14".to_owned()),
            (3, "2026-12-13 -54.10 GROCER, INC.".to_owned()),
            (4, "2026-12-12 500.00 ONLINE PAYMENT THANK YOU".to_owned()),
            (5, "2026-12-12 -4.50 CAFÉ NOIR".to_owned()),
            (
                7,
                "unreadable: transaction id \"REF-1001\" is also on line 5".to_owned()
            ),
        ]
    );
    assert_eq!(rows[1].fields[3], "GROCER, INC.");
}

#[test]
fn a_sample_of_the_whole_file_reads_every_row_as_parse_does() {
    let mapping = us_card_mapping();
    let rows = sample(US_CARD, &mapping, currency("USD"), usize::MAX).unwrap();
    let parsed = parse(US_CARD, &mapping, currency("USD")).unwrap();
    let posted: Vec<_> = rows
        .iter()
        .filter_map(|row| match &row.reading {
            Reading::Posted(line) => Some(line.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(posted, parsed.statement.lines());
    let unreadable: Vec<_> = rows
        .iter()
        .filter_map(|row| match &row.reading {
            Reading::Unreadable(problem) => Some((row.line, problem.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(unreadable, problems(&parsed));
    let pending = rows
        .iter()
        .filter(|row| matches!(row.reading, Reading::Pending(_)))
        .count();
    assert_eq!(pending, parsed.pending_skipped);
}

#[test]
fn a_sample_refuses_what_parse_refuses() {
    let mapping = CsvMapping {
        amount: AmountColumns::Split {
            money_in: 2,
            money_out: 2,
        },
        ..simple_mapping()
    };
    assert_eq!(
        sample(UK_CURRENT, &mapping, currency("GBP"), 3),
        Err(CsvError::SameAmountColumns(2))
    );
    assert!(matches!(
        sample(b"\xFF\xFED\x00a\x00", &simple_mapping(), currency("GBP"), 3),
        Err(CsvError::Decode(_))
    ));
}

#[test]
fn counts_the_rows_that_are_not_blank_headers_included() {
    assert_eq!(count_rows(US_CARD, CsvDelimiter::Comma).unwrap(), 8);
    assert_eq!(count_rows(b"", CsvDelimiter::Comma).unwrap(), 0);
    assert_eq!(
        count_rows(b"a,b\n\n \nc,d\n", CsvDelimiter::Comma).unwrap(),
        2
    );
}
