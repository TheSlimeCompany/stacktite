use rusqlite::Connection;
use rusqlite::functions::{Context, FunctionFlags};
use stacktite_core::{Currency, Money};
use unicode_normalization::UnicodeNormalization;

pub const MAX_SEARCH_LENGTH: usize = 200;

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Search(String);

#[derive(Clone, Copy, Debug, thiserror::Error, PartialEq, Eq)]
#[error(
    "the search is {length} characters long, and it can be at most {}",
    MAX_SEARCH_LENGTH
)]
pub struct SearchTooLong {
    pub length: usize,
}

impl Search {
    pub fn new(text: &str) -> Result<Self, SearchTooLong> {
        let words = text.split_whitespace().collect::<Vec<_>>().join(" ");
        let length = words.chars().count();
        if length > MAX_SEARCH_LENGTH {
            return Err(SearchTooLong { length });
        }
        Ok(Search(words))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

const FUNCTION: &str = "stacktite_search_matches";

pub(super) fn condition(search: &str) -> String {
    format!("{FUNCTION}({search}, t.payee, t.memo, t.amount_minor, a.currency)")
}

pub(crate) fn register(conn: &Connection) -> rusqlite::Result<()> {
    conn.create_scalar_function(
        FUNCTION,
        5,
        FunctionFlags::SQLITE_UTF8
            | FunctionFlags::SQLITE_DETERMINISTIC
            | FunctionFlags::SQLITE_DIRECTONLY,
        |context| {
            let terms = context.get_or_create_aux(0, |search| search.as_str().map(parse_terms))?;
            let row = Row {
                payee: fold(text(context, 1)?.unwrap_or_default()),
                memo: text(context, 2)?.map(fold),
                minor: context.get(3)?,
                currency: Currency::new(text(context, 4)?.unwrap_or_default())
                    .map_err(|e| rusqlite::Error::UserFunctionError(e.into()))?,
            };
            Ok(terms.iter().all(|term| term.matches(&row)))
        },
    )
}

fn text<'a>(context: &'a Context<'_>, index: usize) -> rusqlite::Result<Option<&'a str>> {
    context
        .get_raw(index)
        .as_str_or_null()
        .map_err(|e| rusqlite::Error::UserFunctionError(e.into()))
}

pub(crate) fn fold(text: &str) -> String {
    if text.is_ascii() {
        return text.to_ascii_lowercase();
    }
    text.nfkc()
        .flat_map(char::to_lowercase)
        .flat_map(char::to_uppercase)
        .flat_map(char::to_lowercase)
        .nfkc()
        .collect()
}

struct Row {
    payee: String,
    memo: Option<String>,
    minor: i64,
    currency: Currency,
}

struct Term {
    amount_in_currency: Option<Amount>,
    words: Vec<Word>,
}

struct Word {
    text: String,
    amount: Option<Amount>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Amount {
    currency: Option<Currency>,
    negative_decimal: String,
}

fn parse_terms(search: &str) -> Vec<Term> {
    let mut words = search.split_whitespace().map(Word::new).peekable();
    let mut terms = Vec::new();
    while let Some(word) = words.next() {
        let amount = words.peek().and_then(|next| word.amount_beside(next));
        let mut together = vec![word];
        if amount.is_some() {
            together.extend(words.next());
        }
        terms.push(Term {
            amount_in_currency: amount,
            words: together,
        });
    }
    terms
}

impl Term {
    fn matches(&self, row: &Row) -> bool {
        self.words.iter().all(|word| word.matches(row))
            || self
                .amount_in_currency
                .as_ref()
                .is_some_and(|amount| amount.matches(row))
    }
}

impl Word {
    fn new(word: &str) -> Self {
        let text = fold(word);
        Word {
            amount: Amount::parse(&text),
            text,
        }
    }

    fn matches(&self, row: &Row) -> bool {
        row.payee.contains(&self.text)
            || row
                .memo
                .as_ref()
                .is_some_and(|memo| memo.contains(&self.text))
            || self
                .amount
                .as_ref()
                .is_some_and(|amount| amount.matches(row))
    }

    fn amount_beside(&self, next: &Word) -> Option<Amount> {
        let (currency, amount) = match (self.currency(), next.currency()) {
            (Some(currency), None) => (currency, next.amount.as_ref()?),
            (None, Some(currency)) => (currency, self.amount.as_ref()?),
            _ => return None,
        };
        match amount.currency {
            Some(_) => None,
            None => Some(Amount {
                currency: Some(currency),
                ..amount.clone()
            }),
        }
    }

    fn currency(&self) -> Option<Currency> {
        match leading_currency(without_sign(&self.text)) {
            Some((currency, "")) => Some(currency),
            _ => None,
        }
    }
}

impl Amount {
    fn parse(word: &str) -> Option<Self> {
        let unsigned = without_sign(word);
        let (currency, number) = match leading_currency(unsigned) {
            Some((currency, rest)) if unsigned.len() == word.len() => {
                (Some(currency), without_sign(rest))
            }
            Some((currency, rest)) => (Some(currency), rest),
            None => match trailing_currency(unsigned) {
                Some((rest, currency)) => (Some(currency), rest),
                None => (None, unsigned),
            },
        };
        Some(Amount {
            currency,
            negative_decimal: format!("-{}", ungrouped(number)?),
        })
    }

    fn matches(&self, row: &Row) -> bool {
        if self
            .currency
            .is_some_and(|currency| currency != row.currency)
        {
            return false;
        }
        Money::from_decimal(&self.negative_decimal, row.currency).is_ok_and(|money| {
            money
                .minor()
                .unsigned_abs()
                .abs_diff(row.minor.unsigned_abs())
                <= 1
        })
    }
}

fn without_sign(text: &str) -> &str {
    text.strip_prefix(['-', '\u{2212}', '+']).unwrap_or(text)
}

fn leading_currency(text: &str) -> Option<(Currency, &str)> {
    let mut chars = text.chars();
    if let Some(currency) = chars.next().and_then(currency_with_symbol) {
        return Some((currency, chars.as_str()));
    }
    let (code, rest) = text.split_at_checked(3)?;
    Some((Currency::new(code).ok()?, rest))
}

fn trailing_currency(text: &str) -> Option<(&str, Currency)> {
    let mut chars = text.chars();
    if let Some(currency) = chars.next_back().and_then(currency_with_symbol) {
        return Some((chars.as_str(), currency));
    }
    let (rest, code) = text.split_at_checked(text.len().checked_sub(3)?)?;
    Some((rest, Currency::new(code).ok()?))
}

fn currency_with_symbol(symbol: char) -> Option<Currency> {
    let code = match symbol {
        '£' => "GBP",
        '€' => "EUR",
        '$' => "USD",
        '¥' => "JPY",
        _ => return None,
    };
    Currency::new(code).ok()
}

fn ungrouped(number: &str) -> Option<String> {
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    let (whole, fraction) = match number.split_once('.') {
        Some((whole, fraction)) => (whole, Some(fraction)),
        None => (number, None),
    };
    if fraction.is_some_and(|fraction| !digits(fraction)) {
        return None;
    }
    let mut groups = whole.split(',');
    let first = groups.next()?;
    let grouped = whole.len() > first.len();
    if !digits(first) || (grouped && first.len() > 3) {
        return None;
    }
    let mut decimal = first.to_owned();
    for group in groups {
        if group.len() != 3 || !digits(group) {
            return None;
        }
        decimal.push_str(group);
    }
    if let Some(fraction) = fraction {
        decimal.push('.');
        decimal.push_str(fraction);
    }
    Some(decimal)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn currency(code: &str) -> Currency {
        Currency::new(code).unwrap()
    }

    fn found(search: &str, payee: &str, memo: Option<&str>, minor: i64, code: &str) -> bool {
        let row = Row {
            payee: fold(payee),
            memo: memo.map(fold),
            minor,
            currency: currency(code),
        };
        parse_terms(search).iter().all(|term| term.matches(&row))
    }

    fn in_text(search: &str, payee: &str) -> bool {
        found(search, payee, None, -999_999_999, "GBP")
    }

    fn by_amount(search: &str, minor: i64, code: &str) -> bool {
        found(search, "", None, minor, code)
    }

    #[test]
    fn every_word_must_appear_in_the_payee_or_the_memo_in_any_order() {
        let memo = Some("Card 1234 at Quayside");
        for search in ["lantern", "coffee lantern", "quay LANT", "1234 coffee"] {
            assert!(found(search, "LANTERN COFFEE", memo, 1, "GBP"), "{search}");
        }
        for search in ["lantern tea", "lanterncoffee", "4321"] {
            assert!(!found(search, "LANTERN COFFEE", memo, 1, "GBP"), "{search}");
        }
    }

    #[test]
    fn case_is_ignored_beyond_ascii() {
        for (search, payee) in [
            ("école", "ÉCOLE DE MUSIQUE"),
            ("ÉCOLE", "école de musique"),
            ("strasse", "Hauptstraße 5"),
            ("STRAẞE", "Hauptstrasse 5"),
            ("οδοσ", "ΟΔΟΣ"),
            ("ΟΔΟΣ", "οδος ερμου"),
            ("ΟΔΟΣ", "οδοστρωμα"),
            ("москва", "МОСКВА МЕТРО"),
        ] {
            assert!(in_text(search, payee), "{search} in {payee}");
        }
    }

    #[test]
    fn an_accent_matches_composed_or_decomposed_but_not_left_out() {
        assert!(in_text("cafe\u{301}", "Caf\u{e9} Lumi\u{e8}re"));
        assert!(in_text("caf\u{e9}", "CAFE\u{301} LUMIE\u{300}RE"));
        assert!(!in_text("cafe", "Caf\u{e9}"));
    }

    #[test]
    fn wildcards_and_quotes_stand_for_themselves() {
        for search in ["%", "_", "l_ntern", "'", "\"", "*", "\\", "[a-z]", "?1"] {
            assert!(!in_text(search, "LANTERN COFFEE"), "{search}");
        }
        assert!(in_text("100%", "100% WOOL"));
        assert!(!in_text("100%", "100 WOOL"));
        assert!(in_text("a_b", "A_B LTD"));
        assert!(in_text("sam's \"best\"", "SAM'S \"BEST\" PIES"));
    }

    #[test]
    fn a_search_keeps_its_words_and_drops_the_spaces_around_them() {
        let search = Search::new("\u{a0} lantern\t\n\u{3000}Coffee ").unwrap();
        assert_eq!(search.as_str(), "lantern Coffee");
        for blank in ["", " ", "\t\u{a0}\u{2003}\n"] {
            assert_eq!(Search::new(blank), Ok(Search::default()));
            assert!(Search::new(blank).unwrap().is_empty());
        }
    }

    #[test]
    fn a_search_is_at_most_two_hundred_characters() {
        let longest = "é".repeat(MAX_SEARCH_LENGTH);
        assert_eq!(Search::new(&longest).unwrap().as_str(), longest);
        assert_eq!(
            Search::new(&format!("{longest}é")),
            Err(SearchTooLong { length: 201 })
        );
    }

    #[test]
    fn an_amount_matches_money_in_and_money_out_within_one_minor_unit() {
        for search in ["3.40", "-3.40", "\u{2212}3.40", "+3.40", "3.4", "3.400"] {
            for minor in [339, 340, 341, -339, -340, -341] {
                assert!(by_amount(search, minor, "GBP"), "{search} {minor}");
            }
            for minor in [338, 342, -338, -342, 34, 3_400] {
                assert!(!by_amount(search, minor, "GBP"), "{search} {minor}");
            }
        }
        assert!(by_amount("61", -6_100, "GBP"));
        assert!(by_amount("0", 0, "GBP"));
        assert!(!by_amount("0", -2, "GBP"));
    }

    #[test]
    fn an_amount_follows_the_decimal_places_of_each_currency() {
        assert!(by_amount("1500", -1_500, "JPY"));
        assert!(by_amount("1,500.00", -1_500, "JPY"));
        assert!(!by_amount("1500", -150_000, "JPY"));
        assert!(by_amount("1500", -150_000, "GBP"));
        assert!(by_amount("1.234", -1_234, "KWD"));
        assert!(by_amount("1.23", -1_231, "KWD"));
        assert!(!by_amount("1.23", -1_234, "KWD"));
    }

    #[test]
    fn an_amount_finer_than_a_currency_can_hold_matches_nothing_in_it() {
        assert!(!by_amount("3.40", -3, "JPY"));
        assert!(!by_amount("1.234", -123, "GBP"));
    }

    #[test]
    fn a_currency_sign_or_code_keeps_an_amount_to_that_currency() {
        for search in [
            "£61",
            "61£",
            "-£61",
            "£-61",
            "GBP61",
            "61gbp",
            "￡61",
            "GBP 61",
            "61 GBP",
            "£ 61",
            "\u{2212}GBP 61.00",
        ] {
            assert!(by_amount(search, -6_100, "GBP"), "{search}");
            assert!(!by_amount(search, -6_100, "EUR"), "{search}");
        }
        assert!(by_amount("€61", 6_100, "EUR"));
        assert!(by_amount("$61", 6_100, "USD"));
        assert!(by_amount("¥1,200", -1_200, "JPY"));
        assert!(by_amount("KWD 1.234", 1_234, "KWD"));
        assert!(!by_amount("GBP EUR61", 6_100, "EUR"));
        assert!(!by_amount("GBP", 6_100, "GBP"));
    }

    #[test]
    fn a_currency_code_that_is_also_a_word_still_finds_the_word() {
        assert!(found("top 5", "TOP 40 RECORDS", None, -500, "GBP"));
        assert!(found("5 all", "ALL SAINTS", Some("table 5"), -1, "GBP"));
        assert!(!found("top 5", "TOP RECORDS", None, -900, "GBP"));
    }

    #[test]
    fn thousands_separators_count_only_where_they_belong() {
        for search in ["1234.56", "1,234.56", "£1,234.56"] {
            assert!(by_amount(search, 123_456, "GBP"), "{search}");
        }
        for search in ["12,34.56", "1,2345", ",234", "1234,567", "1,23", "1.234.56"] {
            assert_eq!(Amount::parse(search), None, "{search}");
        }
    }

    #[test]
    fn a_number_matches_as_a_word_or_as_an_amount() {
        assert!(found("7", "7 ELEVEN 2231", None, -450, "GBP"));
        assert!(found("7", "LANTERN COFFEE", None, -700, "GBP"));
        assert!(found("7 eleven", "7 ELEVEN 2231", None, -450, "GBP"));
        assert!(found("eleven 4.50", "7 ELEVEN 2231", None, -450, "GBP"));
        assert!(!found("7", "LANTERN COFFEE", None, -450, "GBP"));
    }

    #[test]
    fn the_largest_and_too_large_amounts_never_panic() {
        assert!(by_amount("92233720368547758.08", i64::MIN, "GBP"));
        assert!(by_amount("92233720368547758.07", i64::MAX, "GBP"));
        assert!(by_amount("92233720368547758.07", i64::MIN, "GBP"));
        assert!(!by_amount("0", i64::MIN, "GBP"));
        for search in ["92233720368547758.09", &"9".repeat(MAX_SEARCH_LENGTH)] {
            assert!(!by_amount(search, i64::MAX, "GBP"), "{search}");
            assert!(!by_amount(search, i64::MIN, "GBP"), "{search}");
        }
    }

    #[test]
    fn a_word_that_is_not_an_amount_is_read_without_panicking() {
        for search in [
            "-", "£", "€-", "--5", "£-", "5.", ".5", ".", ",", "é1", "ab", "€€5", "1e5",
        ] {
            assert_eq!(Amount::parse(search), None, "{search}");
            assert!(
                in_text(search, &format!("before {search} after")),
                "{search}"
            );
        }
    }
}
