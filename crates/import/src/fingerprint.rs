//! Dedupe fingerprints for statement lines, as ADR-0003 defines them.
//!
//! A fingerprint is readable canonical text built from what a line says, not
//! from where it came from: `{posted}|{amount}|{payee}|{occurrence}`, such as
//! `2026-12-12|-4.50|costa coffee|0`. The same transaction therefore gets the
//! same fingerprint whether it came from a CSV or an OFX file, and lines that
//! a later, overlapping file repeats match the lines already imported.
//!
//! Fingerprints are stored in users' databases. Changing anything here
//! changes which lines count as already imported, so any change needs a new
//! ADR and a test showing that fingerprints from earlier builds still match
//! (see `produces_the_recorded_fingerprint_text`).

use std::collections::HashMap;

use stacktite_core::{Fingerprint, StatementLine};

/// The fingerprint of each line, in the same order as `lines`, which must be
/// every line of one statement in file order.
///
/// Lines with the same posted date, canonical amount and tidied payee are
/// told apart by an occurrence index: the first is `|0`, the next `|1`, and
/// so on, so two identical coffees on one day are both imported. The index
/// counts only identical lines, so it doesn't depend on the order of other
/// lines. It does depend on the order of the identical lines themselves: a
/// later file that lists them in the same order gives them the same
/// indices, but a newest-first file swaps them. The ledger relies on the
/// bank's transaction id, where the file has one, to keep such lines apart
/// (ADR-0003).
///
/// Neither the memo nor the bank's transaction id is part of the
/// fingerprint; the ledger matches on the id separately. The currency isn't
/// either: fingerprints are compared only within one account, which has one
/// currency.
pub fn fingerprints(lines: &[StatementLine]) -> Vec<Fingerprint> {
    let mut seen: HashMap<String, usize> = HashMap::with_capacity(lines.len());
    lines
        .iter()
        .map(|line| {
            let content = content_key(line);
            let count = seen.entry(content.clone()).or_insert(0);
            let occurrence = *count;
            *count += 1;
            Fingerprint::from_text(format!("{content}|{occurrence}"))
        })
        .collect()
}

/// `{posted}|{amount}|{payee}`: everything in the fingerprint except the
/// occurrence index.
fn content_key(line: &StatementLine) -> String {
    format!(
        "{}|{}|{}",
        line.posted.to_iso_string(),
        line.amount.to_decimal_string(),
        escape(&tidy_payee(&line.payee)),
    )
}

/// Removes invisible characters (see [`is_invisible`]), trims the payee,
/// collapses each run of Unicode whitespace (including tabs, line breaks and
/// no-break spaces) to one space, and lowercases it with Unicode's default
/// lowercase mapping.
///
/// Invisible characters go first, so one between a word and a space
/// doesn't leave a doubled space behind.
fn tidy_payee(payee: &str) -> String {
    payee
        .chars()
        .filter(|&c| !is_invisible(c))
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// Whether `c` is on ADR-0003's fixed list of characters removed from the
/// payee: control characters that are not whitespace, the byte-order mark
/// (U+FEFF), the zero-width space (U+200B) and the soft hyphen (U+00AD).
///
/// The list is fixed, not a Unicode category, so it cannot change between
/// Unicode versions. Whitespace control characters such as tab and line feed
/// are left alone, because they separate words: `Costa\tCoffee` must stay two
/// words.
fn is_invisible(c: char) -> bool {
    (c.is_control() && !c.is_whitespace()) || matches!(c, '\u{feff}' | '\u{200b}' | '\u{ad}')
}

/// Escapes `\` as `\\` and `|` as `\|`, so a `|` in the fingerprint text is
/// always a separator and payee text can never be mistaken for another field.
fn escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for c in text.chars() {
        if matches!(c, '\\' | '|') {
            escaped.push('\\');
        }
        escaped.push(c);
    }
    escaped
}

#[cfg(test)]
mod tests {
    use stacktite_core::{Currency, Date, Money};

    use super::*;

    fn line(date: &str, amount: &str, code: &str, payee: &str) -> StatementLine {
        StatementLine {
            posted: Date::from_iso(date).unwrap(),
            amount: Money::from_decimal(amount, Currency::new(code).unwrap()).unwrap(),
            payee: payee.to_owned(),
            memo: None,
            bank_transaction_id: None,
        }
    }

    fn gbp(date: &str, amount: &str, payee: &str) -> StatementLine {
        line(date, amount, "GBP", payee)
    }

    fn texts(lines: &[StatementLine]) -> Vec<String> {
        fingerprints(lines)
            .iter()
            .map(|f| f.as_str().to_owned())
            .collect()
    }

    fn one(line: StatementLine) -> String {
        texts(&[line]).remove(0)
    }

    /// These strings are stored in users' databases. Never change an
    /// expected value here: a failure means old imports would no longer
    /// match, which ADR-0003 forbids.
    #[test]
    fn produces_the_recorded_fingerprint_text() {
        let cases = [
            (
                gbp("2026-12-12", "-4.50", "Costa Coffee"),
                "2026-12-12|-4.50|costa coffee|0",
            ),
            (
                gbp("2026-01-05", "1250", "  ACME   Payroll\tLTD "),
                "2026-01-05|1250.00|acme payroll ltd|0",
            ),
            (gbp("2026-12-12", "0", ""), "2026-12-12|0.00||0"),
            (
                line("2026-03-09", "-1050", "JPY", "Lawson"),
                "2026-03-09|-1050|lawson|0",
            ),
            (
                line("2026-03-09", "1.2", "KWD", "Al Fardan"),
                "2026-03-09|1.200|al fardan|0",
            ),
            (
                gbp("2026-12-12", "-12.00", r"A|B \ C"),
                r"2026-12-12|-12.00|a\|b \\ c|0",
            ),
            (
                gbp("2026-12-12", "-3.20", "CAFÉ NERO"),
                "2026-12-12|-3.20|café nero|0",
            ),
            (
                gbp("2026-12-12", "-4.50", "\u{feff}Costa Coffee"),
                "2026-12-12|-4.50|costa coffee|0",
            ),
            (
                gbp("2026-12-12", "-4.50", "Costa\u{200b} Coffee"),
                "2026-12-12|-4.50|costa coffee|0",
            ),
            (
                gbp("2026-12-12", "-4.50", "Cos\u{ad}ta Coffee"),
                "2026-12-12|-4.50|costa coffee|0",
            ),
            (
                gbp("2026-12-12", "-4.50", "Costa\0 Coffee"),
                "2026-12-12|-4.50|costa coffee|0",
            ),
            (
                gbp("2026-12-12", "0", "\u{feff}\u{200b}\u{ad}\0\u{7f}\u{9f}"),
                "2026-12-12|0.00||0",
            ),
        ];
        for (line, expected) in cases {
            assert_eq!(one(line), expected);
        }
    }

    #[test]
    fn gives_the_same_line_the_same_fingerprint_every_time() {
        let lines = vec![
            gbp("2026-12-12", "-4.50", "Costa Coffee"),
            gbp("2026-12-12", "-4.50", "Costa Coffee"),
            gbp("2026-12-13", "-20.00", "Tesco"),
        ];
        let first = fingerprints(&lines);
        for _ in 0..10 {
            assert_eq!(fingerprints(&lines), first);
        }
    }

    #[test]
    fn tells_identical_lines_in_one_file_apart() {
        let lines = vec![
            gbp("2026-12-12", "-4.50", "Costa Coffee"),
            gbp("2026-12-12", "-20.00", "Tesco"),
            gbp("2026-12-12", "-4.50", "COSTA COFFEE"),
            gbp("2026-12-12", "-4.50", "Costa Coffee"),
        ];
        assert_eq!(
            texts(&lines),
            [
                "2026-12-12|-4.50|costa coffee|0",
                "2026-12-12|-20.00|tesco|0",
                "2026-12-12|-4.50|costa coffee|1",
                "2026-12-12|-4.50|costa coffee|2",
            ]
        );
    }

    #[test]
    fn an_overlapping_file_repeats_the_fingerprints_of_the_overlap() {
        let earlier = vec![
            gbp("2026-12-01", "-9.99", "Netflix"),
            gbp("2026-12-02", "-4.50", "Costa Coffee"),
            gbp("2026-12-02", "-4.50", "Costa Coffee"),
            gbp("2026-12-03", "-20.00", "Tesco"),
        ];
        let later = vec![
            gbp("2026-12-02", "-4.50", "Costa Coffee"),
            gbp("2026-12-02", "-4.50", "Costa Coffee"),
            gbp("2026-12-03", "-20.00", "Tesco"),
            gbp("2026-12-04", "-4.50", "Costa Coffee"),
            gbp("2026-12-05", "1250.00", "Acme Payroll"),
        ];
        let earlier = texts(&earlier);
        let later = texts(&later);
        assert_eq!(earlier[1..], later[..3]);
        assert!(later[3..].iter().all(|f| !earlier.contains(f)));
    }

    #[test]
    fn does_not_depend_on_the_order_of_the_file() {
        // Many CSV exports list the newest line first; OFX lists the oldest first.
        // This compares sets: identical lines swap indices when the order
        // flips, which only the bank's transaction id can sort out (ADR-0003).
        let oldest_first = vec![
            gbp("2026-12-02", "-4.50", "Costa Coffee"),
            gbp("2026-12-02", "-20.00", "Tesco"),
            gbp("2026-12-02", "-4.50", "Costa Coffee"),
            gbp("2026-12-03", "-9.99", "Netflix"),
        ];
        let newest_first: Vec<_> = oldest_first.iter().rev().cloned().collect();
        let mut a = texts(&oldest_first);
        let mut b = texts(&newest_first);
        a.sort();
        b.sort();
        assert_eq!(a, b);
    }

    #[test]
    fn a_csv_line_and_an_ofx_line_for_one_transaction_match() {
        let from_csv = StatementLine {
            memo: Some("CARD PAYMENT".to_owned()),
            ..gbp("2026-12-12", "-4.5", "COSTA COFFEE  ")
        };
        let from_ofx = StatementLine {
            memo: Some("Contactless 1234".to_owned()),
            bank_transaction_id: Some("202612120001".to_owned()),
            ..gbp("2026-12-12", "-4.50", "Costa Coffee")
        };
        assert_eq!(fingerprints(&[from_csv]), fingerprints(&[from_ofx]));
    }

    #[test]
    fn payees_that_differ_only_in_case_or_spacing_match() {
        let expected = one(gbp("2026-12-12", "-4.50", "costa coffee"));
        for payee in [
            "Costa Coffee",
            "COSTA COFFEE",
            "  Costa Coffee  ",
            "Costa    Coffee",
            "Costa\tCoffee",
            "Costa\nCoffee",
            "Costa\u{a0}Coffee",
            "\u{3000}costa coffee\r\n",
        ] {
            assert_eq!(
                one(gbp("2026-12-12", "-4.50", payee)),
                expected,
                "{payee:?}"
            );
        }
    }

    #[test]
    fn invisible_characters_do_not_change_the_fingerprint() {
        let expected = one(gbp("2026-12-12", "-4.50", "Costa Coffee"));
        for payee in [
            "\u{feff}Costa Coffee",
            "Costa\u{200b} Coffee",
            "Costa \u{200b}Coffee",
            "Cos\u{ad}ta Coffee",
            "Costa\0 Coffee",
            "Costa\u{1b} Coffee\u{7f}",
            "\u{200b}\u{feff} Costa Coffee \u{ad}",
        ] {
            assert_eq!(
                one(gbp("2026-12-12", "-4.50", payee)),
                expected,
                "{payee:?}"
            );
        }
    }

    #[test]
    fn a_payee_of_only_invisible_characters_matches_an_empty_payee() {
        let empty = one(gbp("2026-12-12", "-4.50", ""));
        for payee in ["\u{feff}", "\u{200b}\u{ad}", "\0", " \u{feff} \t"] {
            assert_eq!(one(gbp("2026-12-12", "-4.50", payee)), empty, "{payee:?}");
        }
    }

    #[test]
    fn whitespace_control_characters_still_separate_words() {
        let expected = one(gbp("2026-12-12", "-4.50", "Costa Coffee"));
        for payee in [
            "Costa\tCoffee",
            "Costa\nCoffee",
            "Costa\rCoffee",
            "Costa\u{b}Coffee",
            "Costa\u{c}Coffee",
            "Costa\u{85}Coffee",
        ] {
            assert_eq!(
                one(gbp("2026-12-12", "-4.50", payee)),
                expected,
                "{payee:?}"
            );
        }
    }

    #[test]
    fn lines_that_differ_in_date_amount_or_payee_do_not_match() {
        let base = one(gbp("2026-12-12", "-4.50", "Costa Coffee"));
        for other in [
            gbp("2026-12-13", "-4.50", "Costa Coffee"),
            gbp("2026-12-12", "4.50", "Costa Coffee"),
            gbp("2026-12-12", "-4.51", "Costa Coffee"),
            gbp("2026-12-12", "-4.50", "Costa Coffee Ltd"),
            gbp("2026-12-12", "-4.50", "CostaCoffee"),
        ] {
            assert_ne!(one(other.clone()), base, "{other:?}");
        }
    }

    #[test]
    fn uses_the_canonical_amount_whatever_the_file_wrote() {
        let expected = "2026-12-12|-4.50|costa coffee|0";
        for written in ["-4.50", "-4.5", "-04.50", "-4.500"] {
            assert_eq!(one(gbp("2026-12-12", written, "Costa Coffee")), expected);
        }
        let in_pence = StatementLine {
            amount: Money::from_minor(-450, Currency::new("GBP").unwrap()),
            ..gbp("2026-12-12", "0", "Costa Coffee")
        };
        assert_eq!(one(in_pence), expected);
    }

    #[test]
    fn a_pipe_or_backslash_in_the_payee_cannot_pass_as_a_separator() {
        // Unescaped, both would read "…|a|b|0" and look like two fields.
        let pipe = one(gbp("2026-12-12", "-1.00", "a|b"));
        let escaped_pipe = one(gbp("2026-12-12", "-1.00", r"a\|b"));
        assert_eq!(pipe, r"2026-12-12|-1.00|a\|b|0");
        assert_eq!(escaped_pipe, r"2026-12-12|-1.00|a\\\|b|0");
        assert_ne!(pipe, escaped_pipe);
        // Exactly three separators: the ones not preceded by an escape.
        let separators = |text: &str| {
            let mut count = 0;
            let mut chars = text.chars();
            while let Some(c) = chars.next() {
                match c {
                    '\\' => {
                        chars.next();
                    }
                    '|' => count += 1,
                    _ => {}
                }
            }
            count
        };
        assert_eq!(separators(&pipe), 3);
        assert_eq!(separators(&escaped_pipe), 3);
    }

    #[test]
    fn returns_no_fingerprints_for_no_lines() {
        assert!(fingerprints(&[]).is_empty());
    }
}
