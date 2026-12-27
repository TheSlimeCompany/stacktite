use std::fmt;
use std::str::FromStr;

use stacktite_core::{Currency, Date};

use crate::{
    AccountId, CategoryFilter, CategoryId, Flow, MAX_SEARCH_LENGTH, Period, Search,
    TransactionCursor, TransactionFilter, TransactionId,
};

const FILTER: &str = "f";
const TRANSACTION: &str = "t";
const POSITION: &str = "p";
const END: &str = "z";

const ACCOUNT: char = 'a';
const PERIOD: char = 'd';
const CATEGORY: char = 'c';
const CURRENCY: char = 'm';
const FLOW: char = 'w';
const SEARCH: char = 'q';

const UNCATEGORISED: &str = "none";

const FLOWS: [(Flow, &str); 3] = [
    (Flow::CameIn, "in"),
    (Flow::WentOut, "out"),
    (Flow::Both, "both"),
];

const LONGEST_CHARACTER: usize = 12;
const MAX_LENGTH: usize = MAX_SEARCH_LENGTH * LONGEST_CHARACTER + 128;

#[derive(Clone, Debug, thiserror::Error, PartialEq, Eq)]
pub enum TextFormError {
    #[error(
        "this text is {length} bytes long, and none can be longer than {}",
        MAX_LENGTH
    )]
    TooLong { length: usize },
    #[error("the text for a {expected} starts with \"{start}.\", and this doesn't")]
    AnotherKind {
        expected: &'static str,
        start: &'static str,
    },
    #[error("this text doesn't end in \".{}\", so some of it is missing", END)]
    CutShort,
    #[error("this text has a part starting {0:?}, which this build of Stacktite doesn't know")]
    UnknownPart(String),
    #[error("this text gives {0} more than once")]
    RepeatedPart(TextPart),
    #[error("{0} in this text can't be read")]
    MalformedPart(TextPart),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextPart {
    Account,
    Period,
    Category,
    Currency,
    Flow,
    Search,
    TransactionId,
    Position,
}

impl fmt::Display for TextPart {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            TextPart::Account => "the account",
            TextPart::Period => "the period",
            TextPart::Category => "the category",
            TextPart::Currency => "the currency",
            TextPart::Flow => "which way the money went",
            TextPart::Search => "the search",
            TextPart::TransactionId => "the transaction id",
            TextPart::Position => "the page position",
        })
    }
}

impl fmt::Display for TransactionFilter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{FILTER}.")?;
        if let Some(account) = self.account {
            write!(f, "{ACCOUNT}{}.", account.0)?;
        }
        if let Some(period) = self.period {
            write!(f, "{PERIOD}{}_{}.", period.first(), period.last())?;
        }
        match self.category {
            Some(CategoryFilter::Uncategorised) => write!(f, "{CATEGORY}{UNCATEGORISED}.")?,
            Some(CategoryFilter::In(category)) => write!(f, "{CATEGORY}{}.", category.0)?,
            None => {}
        }
        if let Some(currency) = self.currency {
            write!(f, "{CURRENCY}{}.", currency.code())?;
        }
        if let Some((_, text)) = FLOWS.iter().find(|(flow, _)| self.flow == Some(*flow)) {
            write!(f, "{FLOW}{text}.")?;
        }
        if !self.search.is_empty() {
            write!(f, "{SEARCH}{}.", escape(self.search.as_str()))?;
        }
        f.write_str(END)
    }
}

impl FromStr for TransactionFilter {
    type Err = TextFormError;

    fn from_str(text: &str) -> Result<Self, TextFormError> {
        let mut account = None;
        let mut period = None;
        let mut category = None;
        let mut currency = None;
        let mut flow = None;
        let mut search = None;
        for part in parts(text, "transaction filter", FILTER)? {
            let mut characters = part.chars();
            let key = characters.next();
            let value = characters.as_str();
            match key {
                Some(ACCOUNT) => fill(
                    &mut account,
                    TextPart::Account,
                    parse_id(value).map(AccountId),
                )?,
                Some(PERIOD) => fill(&mut period, TextPart::Period, parse_period(value))?,
                Some(CATEGORY) => fill(&mut category, TextPart::Category, parse_category(value))?,
                Some(CURRENCY) => fill(&mut currency, TextPart::Currency, parse_currency(value))?,
                Some(FLOW) => fill(&mut flow, TextPart::Flow, parse_flow(value))?,
                Some(SEARCH) => fill(&mut search, TextPart::Search, parse_search(value))?,
                _ => {
                    let start = key.map(String::from).unwrap_or_default();
                    return Err(TextFormError::UnknownPart(start));
                }
            }
        }
        Ok(TransactionFilter {
            account,
            period,
            category,
            currency,
            flow,
            search: search.unwrap_or_default(),
        })
    }
}

impl fmt::Display for TransactionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{TRANSACTION}.{}.{END}", self.0)
    }
}

impl FromStr for TransactionId {
    type Err = TextFormError;

    fn from_str(text: &str) -> Result<Self, TextFormError> {
        match parts(text, "transaction id", TRANSACTION)?.as_slice() {
            [id] => parse_id(id).map(TransactionId),
            _ => None,
        }
        .ok_or(TextFormError::MalformedPart(TextPart::TransactionId))
    }
}

impl fmt::Display for TransactionCursor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{POSITION}.{}.{}.{END}", self.posted, self.id)
    }
}

impl FromStr for TransactionCursor {
    type Err = TextFormError;

    fn from_str(text: &str) -> Result<Self, TextFormError> {
        match parts(text, "page position", POSITION)?.as_slice() {
            [posted, id] => Date::from_iso(posted)
                .ok()
                .zip(parse_id(id))
                .map(|(posted, id)| TransactionCursor { posted, id }),
            _ => None,
        }
        .ok_or(TextFormError::MalformedPart(TextPart::Position))
    }
}

fn parts<'a>(
    text: &'a str,
    expected: &'static str,
    start: &'static str,
) -> Result<Vec<&'a str>, TextFormError> {
    if text.len() > MAX_LENGTH {
        return Err(TextFormError::TooLong { length: text.len() });
    }
    let rest = text
        .strip_prefix(start)
        .and_then(|rest| rest.strip_prefix('.'))
        .ok_or(TextFormError::AnotherKind { expected, start })?;
    let mut parts: Vec<&str> = rest.split('.').collect();
    if parts.pop() != Some(END) {
        return Err(TextFormError::CutShort);
    }
    Ok(parts)
}

fn fill<T>(slot: &mut Option<T>, part: TextPart, value: Option<T>) -> Result<(), TextFormError> {
    if slot.is_some() {
        return Err(TextFormError::RepeatedPart(part));
    }
    *slot = Some(value.ok_or(TextFormError::MalformedPart(part))?);
    Ok(())
}

fn parse_id(text: &str) -> Option<i64> {
    let id: i64 = text.parse().ok()?;
    (id > 0 && id.to_string() == text).then_some(id)
}

fn parse_period(text: &str) -> Option<Period> {
    let (first, last) = text.split_once('_')?;
    Period::new(Date::from_iso(first).ok()?, Date::from_iso(last).ok()?).ok()
}

fn parse_category(text: &str) -> Option<CategoryFilter> {
    if text == UNCATEGORISED {
        return Some(CategoryFilter::Uncategorised);
    }
    parse_id(text).map(|id| CategoryFilter::In(CategoryId(id)))
}

fn parse_currency(text: &str) -> Option<Currency> {
    let currency = Currency::new(text).ok()?;
    (currency.code() == text).then_some(currency)
}

fn parse_flow(text: &str) -> Option<Flow> {
    let (flow, _) = FLOWS.iter().find(|(_, written)| *written == text)?;
    Some(*flow)
}

fn parse_search(text: &str) -> Option<Search> {
    let search = Search::new(&unescape(text)?).ok()?;
    (!search.is_empty() && escape(search.as_str()) == text).then_some(search)
}

fn escape(search: &str) -> String {
    let mut escaped = String::with_capacity(search.len());
    for byte in search.bytes() {
        match byte {
            b' ' => escaped.push('_'),
            b'-' | b'0'..=b'9' | b'A'..=b'Z' | b'a'..=b'z' => escaped.push(char::from(byte)),
            _ => escaped.push_str(&format!("~{byte:02x}")),
        }
    }
    escaped
}

fn unescape(text: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.bytes();
    while let Some(byte) = rest.next() {
        bytes.push(match byte {
            b'_' => b' ',
            b'~' => {
                let high = char::from(rest.next()?).to_digit(16)?;
                let low = char::from(rest.next()?).to_digit(16)?;
                u8::try_from(high * 16 + low).ok()?
            }
            _ => byte,
        });
    }
    String::from_utf8(bytes).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date(iso: &str) -> Date {
        Date::from_iso(iso).unwrap()
    }

    fn filters() -> Vec<TransactionFilter> {
        let accounts = [None, Some(AccountId(1)), Some(AccountId(i64::MAX))];
        let periods = [
            None,
            Some(Period::new(date("2026-11-01"), date("2026-11-30")).unwrap()),
            Some(Period::new(Date::MIN, Date::MAX).unwrap()),
        ];
        let categories = [
            None,
            Some(CategoryFilter::Uncategorised),
            Some(CategoryFilter::In(CategoryId(7))),
        ];
        let longest = "\u{10ffff}".repeat(MAX_SEARCH_LENGTH);
        let searches = [
            "",
            "lantern coffee",
            "Café CAFE\u{301} £3.40",
            "100% _~.-/?#&=+\"' \\ z .z",
            "a\0b",
            &longest,
        ];
        let money = [
            (None, None),
            (Some("GBP"), Some(Flow::CameIn)),
            (None, Some(Flow::WentOut)),
            (Some("JPY"), Some(Flow::Both)),
        ]
        .map(|(code, flow)| (code.map(|code| Currency::new(code).unwrap()), flow));
        let mut filters = Vec::new();
        for account in accounts {
            for period in periods {
                for category in categories {
                    for search in searches {
                        for (currency, flow) in money {
                            filters.push(TransactionFilter {
                                account,
                                period,
                                category,
                                currency,
                                flow,
                                search: Search::new(search).unwrap(),
                            });
                        }
                    }
                }
            }
        }
        filters
    }

    fn assert_url_safe(text: &str) {
        assert!(
            text.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-._~".contains(&b)),
            "{text}"
        );
    }

    fn positions() -> [TransactionCursor; 3] {
        [
            (date("2026-12-12"), 345),
            (Date::MIN, 1),
            (Date::MAX, i64::MAX),
        ]
        .map(|(posted, id)| TransactionCursor { posted, id })
    }

    #[test]
    fn every_filter_id_and_position_survives_being_written_and_read_back() {
        for filter in filters() {
            let text = filter.to_string();
            assert_url_safe(&text);
            assert_eq!(text.parse(), Ok(filter), "{text}");
        }
        for id in [1, 42, i64::MAX].map(TransactionId) {
            let text = id.to_string();
            assert_url_safe(&text);
            assert_eq!(text.parse(), Ok(id), "{text}");
        }
        for position in positions() {
            let text = position.to_string();
            assert_url_safe(&text);
            assert_eq!(text.parse(), Ok(position), "{text}");
        }
    }

    #[test]
    fn two_filters_never_share_a_text() {
        let texts: std::collections::HashSet<_> =
            filters().iter().map(ToString::to_string).collect();
        assert_eq!(texts.len(), filters().len());
    }

    #[test]
    fn the_text_forms_people_may_have_saved_never_change() {
        let filter = TransactionFilter {
            account: Some(AccountId(12)),
            period: Some(Period::new(date("2026-11-01"), date("2026-11-30")).unwrap()),
            category: Some(CategoryFilter::In(CategoryId(7))),
            search: Search::new("Café 3.40").unwrap(),
            ..TransactionFilter::everything()
        };
        assert_eq!(
            filter.to_string(),
            "f.a12.d2026-11-01_2026-11-30.c7.qCaf~c3~a9_3~2e40.z"
        );
        assert_eq!(TransactionFilter::everything().to_string(), "f.z");
        let uncategorised = TransactionFilter {
            category: Some(CategoryFilter::Uncategorised),
            ..TransactionFilter::everything()
        };
        assert_eq!(uncategorised.to_string(), "f.cnone.z");
        for (flow, text) in [
            (Flow::CameIn, "f.mGBP.win.z"),
            (Flow::WentOut, "f.mGBP.wout.z"),
            (Flow::Both, "f.mGBP.wboth.z"),
        ] {
            let filter = TransactionFilter {
                currency: Some(Currency::new("GBP").unwrap()),
                flow: Some(flow),
                ..TransactionFilter::everything()
            };
            assert_eq!(filter.to_string(), text);
        }
        assert_eq!(TransactionId(1234).to_string(), "t.1234.z");
        assert_eq!(positions()[0].to_string(), "p.2026-12-12.345.z");
    }

    #[test]
    fn a_text_that_lost_its_end_is_refused_wherever_it_was_cut() {
        for filter in filters()
            .into_iter()
            .filter(|f| f.search.as_str().len() < 100)
        {
            let text = filter.to_string();
            for end in 0..text.len() {
                let cut = text[..end].parse::<TransactionFilter>();
                assert!(cut.is_err(), "{:?} read as {cut:?}", &text[..end]);
            }
        }
        let id = TransactionId(1234).to_string();
        for end in 0..id.len() {
            assert!(id[..end].parse::<TransactionId>().is_err());
        }
        assert_eq!(
            "t.12".parse::<TransactionId>(),
            Err(TextFormError::CutShort)
        );
        let position = positions()[0].to_string();
        for end in 0..position.len() {
            assert!(position[..end].parse::<TransactionCursor>().is_err());
        }
    }

    #[test]
    fn a_filter_text_that_is_not_valid_says_what_is_wrong() {
        use TextFormError::*;
        let another_kind = || AnotherKind {
            expected: "transaction filter",
            start: "f",
        };
        let too_long = format!("f.q{}.z", "a".repeat(MAX_LENGTH));
        let long_search = format!("f.q{}.z", "a".repeat(MAX_SEARCH_LENGTH + 1));
        let cases = [
            ("", another_kind()),
            ("t.12.z", another_kind()),
            ("é.z", another_kind()),
            ("f.", CutShort),
            ("f.a12.", CutShort),
            ("f.z.a12", CutShort),
            (
                &too_long,
                TooLong {
                    length: too_long.len(),
                },
            ),
            ("f..z", UnknownPart(String::new())),
            ("f.x1.z", UnknownPart("x".to_owned())),
            ("f.é.z", UnknownPart("é".to_owned())),
            ("f.z.z", UnknownPart("z".to_owned())),
            ("f.a1.a1.z", RepeatedPart(TextPart::Account)),
            ("f.c1.cnone.z", RepeatedPart(TextPart::Category)),
            ("f.qa.qb.z", RepeatedPart(TextPart::Search)),
            (
                "f.d2026-11-01_2026-11-30.d2026-11-01_2026-11-30.z",
                RepeatedPart(TextPart::Period),
            ),
            ("f.a.z", MalformedPart(TextPart::Account)),
            ("f.a0.z", MalformedPart(TextPart::Account)),
            ("f.a-1.z", MalformedPart(TextPart::Account)),
            ("f.a+1.z", MalformedPart(TextPart::Account)),
            ("f.a01.z", MalformedPart(TextPart::Account)),
            ("f.a9223372036854775808.z", MalformedPart(TextPart::Account)),
            ("f.cNone.z", MalformedPart(TextPart::Category)),
            ("f.mGBP.mGBP.z", RepeatedPart(TextPart::Currency)),
            ("f.mgbp.z", MalformedPart(TextPart::Currency)),
            ("f.mXYZ.z", MalformedPart(TextPart::Currency)),
            ("f.win.wout.z", RepeatedPart(TextPart::Flow)),
            ("f.wIn.z", MalformedPart(TextPart::Flow)),
            ("f.w.z", MalformedPart(TextPart::Flow)),
            ("f.d2026-11-01.z", MalformedPart(TextPart::Period)),
            (
                "f.d2026-11-31_2026-12-01.z",
                MalformedPart(TextPart::Period),
            ),
            (
                "f.d2026-11-30_2026-11-01.z",
                MalformedPart(TextPart::Period),
            ),
            ("f.q.z", MalformedPart(TextPart::Search)),
            ("f.q_.z", MalformedPart(TextPart::Search)),
            ("f.qa__b.z", MalformedPart(TextPart::Search)),
            ("f.q~e.z", MalformedPart(TextPart::Search)),
            ("f.q~C3~A9.z", MalformedPart(TextPart::Search)),
            ("f.q~61.z", MalformedPart(TextPart::Search)),
            ("f.q~ff.z", MalformedPart(TextPart::Search)),
            ("f.q~é.z", MalformedPart(TextPart::Search)),
            ("f.qa b.z", MalformedPart(TextPart::Search)),
            (&long_search, MalformedPart(TextPart::Search)),
        ];
        for (text, expected) in cases {
            assert_eq!(text.parse::<TransactionFilter>(), Err(expected), "{text}");
        }
    }

    #[test]
    fn the_messages_tell_a_reader_what_to_fix() {
        for (text, message) in [
            (
                "t.12.z",
                "the text for a transaction filter starts with \"f.\", and this doesn't",
            ),
            (
                "f.a12",
                "this text doesn't end in \".z\", so some of it is missing",
            ),
            (
                "f.x1.z",
                "this text has a part starting \"x\", which this build of Stacktite doesn't know",
            ),
            ("f.a1.a2.z", "this text gives the account more than once"),
            ("f.d2026.z", "the period in this text can't be read"),
        ] {
            let error = text.parse::<TransactionFilter>().unwrap_err();
            assert_eq!(error.to_string(), message);
        }
    }

    #[test]
    fn an_id_or_position_text_that_is_not_valid_is_refused() {
        for text in ["", "9", "t.9", "t..z", "t.z", "t.0.z", "t.9.9.z", "t.x.z"] {
            assert!(text.parse::<TransactionId>().is_err(), "{text}");
        }
        for text in [
            "",
            "p.z",
            "p.2026-12-12.z",
            "p.345.2026-12-12.z",
            "p.2026-02-30.1.z",
            "p.2026-12-12.0.z",
            "p.2026-12-12.1.1.z",
        ] {
            assert!(text.parse::<TransactionCursor>().is_err(), "{text}");
        }
        assert_eq!(
            positions()[0].to_string().parse::<TransactionId>(),
            Err(TextFormError::AnotherKind {
                expected: "transaction id",
                start: "t"
            })
        );
    }

    #[test]
    fn a_text_with_any_one_character_changed_never_panics() {
        for filter in filters()
            .into_iter()
            .filter(|f| f.search.as_str().len() < 100)
        {
            let text = filter.to_string();
            for at in 0..text.len() {
                for other in ['.', '~', '_', 'z', '0', 'é', '\0'] {
                    let changed = format!("{}{other}{}", &text[..at], &text[at + 1..]);
                    if let Ok(read) = changed.parse::<TransactionFilter>() {
                        assert_eq!(read.to_string().parse(), Ok(read));
                    }
                }
            }
        }
    }

    #[test]
    fn a_filter_reads_the_same_whatever_order_its_parts_are_in() {
        assert_eq!(
            "f.qrent.c7.a12.z".parse::<TransactionFilter>(),
            "f.a12.c7.qrent.z".parse()
        );
    }
}
