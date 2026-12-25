use super::GuessedPart as Part;
use super::*;
use crate::csv::tests::{
    EU_SPLIT_COLUMNS, UK_CURRENT, US_CARD, currency, eu_split_columns_mapping, kestrel,
    kestrel_mapping, simple_mapping, uk_current_mapping, us_card_mapping,
};

fn guess_in(text: &str, code: &str) -> MappingGuess {
    guess(text.as_bytes(), currency(code)).unwrap_or_else(|| panic!("no guess for {text:?}"))
}

fn guess_gbp(text: &str) -> MappingGuess {
    guess_in(text, "GBP")
}

fn sure(mapping: CsvMapping) -> MappingGuess {
    unsure(&[], mapping)
}

fn unsure(parts: &[Part], mapping: CsvMapping) -> MappingGuess {
    MappingGuess {
        mapping,
        unsure: parts.to_vec(),
    }
}

fn split(money_in: usize, money_out: usize) -> AmountColumns {
    AmountColumns::Split {
        money_in,
        money_out,
    }
}

fn pending(column: usize, value: &str) -> Option<PendingMarker> {
    Some(PendingMarker {
        column,
        value: value.to_owned(),
    })
}

#[test]
fn guesses_each_fixture() {
    assert_eq!(
        guess(UK_CURRENT, currency("GBP")),
        Some(unsure(&[Part::DateOrder], uk_current_mapping()))
    );
    assert_eq!(
        guess(EU_SPLIT_COLUMNS, currency("EUR")),
        Some(sure(eu_split_columns_mapping()))
    );
    assert_eq!(
        guess(US_CARD, currency("USD")),
        Some(unsure(
            &[Part::MoneyOut, Part::TransactionIdColumn],
            us_card_mapping()
        ))
    );
}

#[test]
fn guesses_split_columns_whichever_signs_they_are_written_with() {
    for (out_sign, in_sign, money_out) in [
        ("", "", MoneyOut::Positive),
        ("-", "", MoneyOut::Negative),
        ("", "-", MoneyOut::Positive),
        ("-", "-", MoneyOut::Negative),
    ] {
        assert_eq!(
            guess_gbp(&kestrel(out_sign, in_sign)),
            sure(kestrel_mapping(money_out)),
            "out {out_sign:?}, in {in_sign:?}"
        );
    }
}

#[test]
fn guesses_the_other_layouts_the_parser_is_tested_with() {
    let status_file = CsvMapping {
        date_column: 1,
        payee_column: 2,
        amount: AmountColumns::Signed(3),
        ..simple_mapping()
    };
    for (text, expected) in [
        (
            "Date;Payee;Amount\n13/12/2026;\"Costa; Coffee, Ltd\";-4,50\n",
            sure(CsvMapping {
                delimiter: CsvDelimiter::Semicolon,
                decimal_separator: DecimalSeparator::Comma,
                ..simple_mapping()
            }),
        ),
        (
            "Transaction ID\tDate\tName\tAmount\tCurrency\n\
             tx_0001\t2026-12-12T08:15:00Z\tCosta Coffee\t-4.50\tGBP\n\
             tx_0002\t2026-12-12 17:40:00\tPret\t-3.00\tGBP\n",
            sure(CsvMapping {
                delimiter: CsvDelimiter::Tab,
                date_order: DateOrder::YearMonthDay,
                transaction_id_column: Some(0),
                ..status_file.clone()
            }),
        ),
        (
            "Status,Date,Payee,Amount\n\
             pending ,,Corner Deli,\n\
             PENDING,14/12/2026,Corner Deli,-8.75\n\
             Posted,13/12/2026,Costa,-4.50\n\
             ,12/12/2026,Pret,-3.00\n",
            sure(CsvMapping {
                pending: pending(0, "pending"),
                ..status_file.clone()
            }),
        ),
        (
            "Status,Date,Payee,Amount,Id\n\
             Pending,12/12/2026,Deli,-1.00,T1\n\
             Posted,bad date,Deli,-1.00,T1\n\
             Posted,12/12/2026,Costa,-4.50,T1\n\
             Posted,13/12/2026,Costa again,-4.50, T1 \n",
            unsure(
                &[Part::TransactionIdColumn],
                CsvMapping {
                    pending: pending(0, "Pending"),
                    transaction_id_column: Some(4),
                    ..status_file
                },
            ),
        ),
        (
            "Date,Payee,In,Out\n\
             13/12/2026,Costa,,4.50\n\
             12/12/2026,Salary,100.00,\n\
             12/12/2026,Zero in,0.00,3.00\n\
             12/12/2026,Nothing,,\n",
            sure(CsvMapping {
                amount: split(2, 3),
                money_out: MoneyOut::Positive,
                ..simple_mapping()
            }),
        ),
        (
            "Date,Payee,Amount,Memo\n13/12/2026,  Costa Coffee ,-4.50,   \n",
            sure(CsvMapping {
                memo_column: Some(3),
                ..simple_mapping()
            }),
        ),
        (
            "Statement,,\n\nAccount,12345678,\n,,\n \nDate,Payee,Amount\n\n\
             12/12/2026,Costa,-4.50\n13/12/2026,Pret,-3.00\n",
            sure(CsvMapping {
                header_rows: 3,
                ..simple_mapping()
            }),
        ),
        (
            "Date,Payee,Amount\n\
             13/12/2026,Costa,-4.50\n\
             Total,,-4.50\n\
             Closing balance,\"1,234.56\"\n\
             End of statement\n\
             \u{1a}\n",
            sure(simple_mapping()),
        ),
    ] {
        assert_eq!(guess_gbp(text), expected, "{text:?}");
    }
}

#[test]
fn dates_that_read_either_way_round_are_flagged() {
    let text = "Date,Payee,Amount\n03/04/2026,Costa,-4.50\n12/04/2026,Pret,-3.00\n";
    assert_eq!(
        guess_gbp(text),
        unsure(&[Part::DateOrder], simple_mapping())
    );
    assert_eq!(
        guess_in(text, "USD"),
        unsure(
            &[Part::DateOrder],
            CsvMapping {
                date_order: DateOrder::MonthDayYear,
                ..simple_mapping()
            }
        )
    );
    let two_digit_years = "Date,Payee,Amount\n03/04/05,Costa,-4.50\n";
    assert_eq!(guess_gbp(two_digit_years).unsure, [Part::DateOrder]);
}

#[test]
fn one_day_over_twelve_anywhere_in_the_sample_settles_the_date_order() {
    let early = "03/04/2026,Costa,-4.50\n".repeat(GUESS_ROWS - 2);
    for (code, last, date_order) in [
        ("USD", "13/04/2026", DateOrder::DayMonthYear),
        ("GBP", "04/13/2026", DateOrder::MonthDayYear),
        ("GBP", "2026-04-13", DateOrder::DayMonthYear),
    ] {
        let text = format!("Date,Payee,Amount\n{early}{last},Pret,-3.00\n");
        let guess = guess_in(&text, code);
        assert_eq!(guess.mapping.date_order, date_order, "{last}");
        let settled = !last.starts_with("2026");
        assert_eq!(!guess.unsure.contains(&Part::DateOrder), settled, "{last}");
    }
}

#[test]
fn dates_that_contradict_each_other_are_flagged() {
    let text = "Date,Payee,Amount\n\
                13/04/2026,Costa,-4.50\n\
                14/04/2026,Pret,-3.00\n\
                04/15/2026,Greggs,-2.00\n";
    assert_eq!(
        guess_gbp(text),
        unsure(&[Part::DateOrder], simple_mapping())
    );
}

#[test]
fn a_file_with_no_sense_in_it_gives_no_guess() {
    for bytes in [
        &b""[..],
        b"\n\n , ,\n",
        b"Date,Payee,Amount\n",
        b"Dear customer,\nyour statement of 13/12/2026, as asked, is ready.\n",
        b"\xFF\xFED\x00a\x00t\x00e\x00",
        b"PK\x03\x04\x00\x00",
        b"\x89\x01\xFE\x80,\x81;\x82\t\x83\n",
        b"one,two,three\nfour,five,six\n",
        b"Payee,Amount\nCosta,-4.50\n",
        b"Date,Payee\n13/12/2026,Costa\n",
        b"Date,Amount\n13/12/2026,-4.50\n",
        b"Date,Payee,Amount,Fee\n13/12/2026,Costa,four,0.10\n",
        b"Date,Payee,Balance\n13/12/2026,Costa,100.00\n",
        b"13/12/2026,Costa,-4.50\na,b,c\nd,e,f\ng,h,i\n",
    ] {
        assert_eq!(
            guess(bytes, currency("GBP")),
            None,
            "{:?}",
            String::from_utf8_lossy(bytes)
        );
    }
}

#[test]
fn damaged_files_never_panic() {
    const DAMAGE: &[u8] = b"\",;\t\n\r-(.0913/\xE9\xFF\x01";
    let gbp = currency("GBP");
    let split_file = kestrel("-", "");
    for file in [UK_CURRENT, EU_SPLIT_COLUMNS, US_CARD, split_file.as_bytes()] {
        for end in 0..file.len() {
            guess(&file[..end], gbp);
        }
        let mut seed: usize = 7;
        for _ in 0..200 {
            let mut bytes = file.to_vec();
            for _ in 0..4 {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345) % (1 << 31);
                let at = (seed >> 8) % bytes.len();
                bytes[at] = DAMAGE[(seed >> 4) % DAMAGE.len()];
            }
            guess(&bytes, gbp);
        }
    }
}

#[test]
fn columns_far_beyond_any_statement_are_left_out() {
    let mut text = ",".repeat(200_000);
    text.push('\n');
    text.push_str(&"13/12/2026,Costa,-4.50\n".repeat(GUESS_ROWS));
    let guess = guess_gbp(&text);
    assert_eq!(guess.mapping.amount, AmountColumns::Signed(2));
}

#[test]
fn reads_a_file_with_no_titles_by_what_its_columns_hold() {
    let untitled = CsvMapping {
        header_rows: 0,
        ..simple_mapping()
    };
    assert_eq!(
        guess_gbp("13/12/2026,Costa,-4.50\n12/12/2026,Pret,-3.00\n"),
        sure(untitled.clone())
    );
    assert_eq!(
        guess_gbp(
            "13/12/2026,-4.50,CARD,Costa Coffee,95.50\n\
             12/12/2026,-3.00,CARD,Pret A Manger,100.00\n"
        ),
        unsure(
            &[Part::AmountColumns, Part::PayeeColumn],
            CsvMapping {
                amount: AmountColumns::Signed(1),
                payee_column: 3,
                ..untitled
            }
        )
    );
}

#[test]
fn flags_the_rows_to_skip_when_no_title_row_is_recognised() {
    let text = "Quando,Chi,Quanto\n13/12/2026,Costa,-4.50\n12/12/2026,Pret,-3.00\n";
    assert_eq!(
        guess_gbp(text),
        unsure(&[Part::HeaderRows], simple_mapping())
    );
}

#[test]
fn flags_the_rows_to_skip_when_they_would_hide_a_transaction() {
    let text = "14/12/2026,Greggs,-2.00\nDate,Payee,Amount\n13/12/2026,Costa,-4.50\n";
    assert_eq!(
        guess_gbp(text),
        unsure(
            &[Part::HeaderRows],
            CsvMapping {
                header_rows: 2,
                ..simple_mapping()
            }
        )
    );
}

#[test]
fn tells_untitled_money_in_and_money_out_columns_apart_by_how_they_fill() {
    for (text, amount, money_out) in [
        (
            "13/12/2026,Costa,4.50,,95.50\n12/12/2026,Payroll,,100.00,100.00\n",
            split(3, 2),
            MoneyOut::Positive,
        ),
        (
            "13/12/2026,Costa,0.00,-4.50,95.50\n12/12/2026,Payroll,100.00,0.00,100.00\n",
            split(2, 3),
            MoneyOut::Negative,
        ),
    ] {
        assert_eq!(
            guess_gbp(text),
            unsure(
                &[Part::AmountColumns],
                CsvMapping {
                    header_rows: 0,
                    amount,
                    money_out,
                    ..simple_mapping()
                }
            ),
            "{text:?}"
        );
    }
}

#[test]
fn accepts_a_titled_split_column_the_sample_leaves_blank() {
    let text = "Date,Description,Debit,Credit,Balance\n13/12/2026,Costa,4.50,,95.50\n";
    assert_eq!(
        guess_gbp(text),
        sure(CsvMapping {
            amount: split(3, 2),
            money_out: MoneyOut::Positive,
            ..simple_mapping()
        })
    );
}

#[test]
fn takes_the_posted_date_over_the_day_a_card_was_used() {
    let text = "Transaction Date,Post Date,Description,Amount\n\
                12/12/2026,13/12/2026,Costa,-4.50\n";
    let guess = guess_gbp(text);
    assert_eq!(guess.mapping.date_column, 1);
    assert_eq!(guess.unsure, []);
}

#[test]
fn flags_a_choice_between_two_untitled_dates() {
    let text = "13/12/2026,14/12/2026,Costa,-4.50\n";
    let guess = guess_gbp(text);
    assert_eq!(guess.mapping.date_column, 0);
    assert_eq!(guess.unsure, [Part::DateColumn]);
}

#[test]
fn trusts_the_sign_of_money_out_only_when_most_amounts_are_negative() {
    let sign = |amounts: &[&str]| {
        let mut text = "Date,Payee,Amount\n".to_owned();
        for amount in amounts {
            text.push_str(&format!("13/12/2026,Costa,{amount}\n"));
        }
        let guess = guess_gbp(&text);
        (
            guess.mapping.money_out,
            !guess.unsure.contains(&Part::MoneyOut),
        )
    };
    assert_eq!(
        sign(&["-4.50", "(3.00)", "100.00"]),
        (MoneyOut::Negative, true)
    );
    assert_eq!(
        sign(&["4.50", "3.00", "-100.00"]),
        (MoneyOut::Positive, false)
    );
    assert_eq!(sign(&["4.50", "3.00"]), (MoneyOut::Positive, false));
    assert_eq!(
        sign(&["4.50", "-100.00", "0.00"]),
        (MoneyOut::Negative, false)
    );
}

#[test]
fn reads_the_decimal_separator_with_the_accounts_currency() {
    let separator = |amount: &str, code| {
        let text = format!("Date,Payee,Amount\n13/12/2026,Costa,\"{amount}\"\n");
        let guess = guess_in(&text, code);
        (
            guess.mapping.decimal_separator,
            !guess.unsure.contains(&Part::DecimalSeparator),
        )
    };
    use DecimalSeparator::{Comma, Point};
    assert_eq!(separator("-4.50", "GBP"), (Point, true));
    assert_eq!(separator("-4,50", "GBP"), (Comma, true));
    assert_eq!(separator("-1.234,50", "GBP"), (Comma, true));
    assert_eq!(separator("-1,234", "GBP"), (Point, true));
    assert_eq!(separator("-450", "GBP"), (Point, false));
    assert_eq!(separator("-1,050", "JPY"), (Point, true));
    assert_eq!(separator("-1050", "JPY"), (Point, false));
    assert_eq!(separator("-1.234", "KWD"), (Point, false));
    assert_eq!(separator("-1,234", "KWD"), (Point, false));
}

#[test]
fn whole_amounts_take_their_decimal_separator_from_the_balance() {
    let text = "Datum;Name;Betrag;Saldo\n13.12.2026;Costa;-4;95,50\n";
    let guess = guess_in(text, "EUR");
    assert_eq!(guess.mapping.decimal_separator, DecimalSeparator::Comma);
    assert_eq!(guess.unsure, []);
}

#[test]
fn an_amount_too_precise_for_the_currency_still_marks_its_column() {
    let guess = guess(UK_CURRENT, currency("JPY")).unwrap();
    assert_eq!(guess.mapping, uk_current_mapping());
}

#[test]
fn a_reference_that_repeats_is_a_memo_not_a_transaction_id() {
    let text = "Date,Description,Reference,Amount,Status,Balance\n\
                30/11/2026,HILLSIDE PHARMACY,CARD 4821,-14.20,Posted,\"2,148.36\"\n\
                29/11/2026,GREENWAY SUPERMARKET 112,CARD 4821,-61.40,Posted,\"2,162.56\"\n\
                28/11/2026,TOWN HALL CAR PARK,CONTACTLESS,-4.50,Pending,\"2,223.96\"\n";
    assert_eq!(
        guess_gbp(text),
        sure(CsvMapping {
            amount: AmountColumns::Signed(3),
            memo_column: Some(2),
            pending: pending(4, "Pending"),
            ..simple_mapping()
        })
    );
}

#[test]
fn never_takes_an_untitled_column_for_a_transaction_id() {
    let text = "13/12/2026,Costa,-4.50,TX1001\n12/12/2026,Pret,-3.00,TX1002\n";
    assert_eq!(guess_gbp(text).mapping.transaction_id_column, None);
}

#[test]
fn flags_a_status_column_with_no_known_word_for_pending() {
    let text = "Date,Payee,Amount,Status\n13/12/2026,Costa,-4.50,Settled\n";
    assert_eq!(guess_gbp(text), unsure(&[Part::Pending], simple_mapping()));
    let two_words = "Date,Payee,Amount,Status\n\
                     13/12/2026,Costa,-4.50,Pending\n\
                     13/12/2026,Pret,-3.00,Authorised\n";
    let guess = guess_gbp(two_words);
    assert_eq!(guess.mapping.pending, pending(3, "Pending"));
    assert_eq!(guess.unsure, [Part::Pending]);
}

#[test]
fn takes_a_description_over_details_for_the_payee() {
    let text = "Details,Date,Description,Amount\n\
                DEBIT,13/12/2026,Costa,-4.50\n\
                DEBIT,12/12/2026,Pret,-3.00\n";
    assert_eq!(
        guess_gbp(text),
        sure(CsvMapping {
            date_column: 1,
            amount: AmountColumns::Signed(3),
            payee_column: 2,
            memo_column: Some(0),
            ..simple_mapping()
        })
    );
}

#[test]
fn flags_the_payee_when_two_columns_have_equally_good_titles() {
    let text = "Date,Name,Merchant,Amount\n13/12/2026,Costa,COSTA 0121,-4.50\n";
    let guess = guess_gbp(text);
    assert_eq!(guess.mapping.payee_column, 1);
    assert_eq!(guess.unsure, [Part::PayeeColumn]);
}

#[test]
fn passes_over_a_payee_column_that_is_mostly_blank() {
    let text = "Date,Merchant,Description,Amount\n\
                13/12/2026,Costa,COSTA 0121,-4.50\n\
                12/12/2026,,RENT,-450.00\n\
                11/12/2026,,SALARY,1000.00\n";
    assert_eq!(guess_gbp(text).mapping.payee_column, 2);
}
