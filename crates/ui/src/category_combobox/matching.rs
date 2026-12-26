use std::ops::Range;

use unicode_normalization::UnicodeNormalization;
use unicode_segmentation::UnicodeSegmentation;

const ACCENTS: Range<char> = '\u{300}'..'\u{370}';

#[derive(Debug, Clone, PartialEq, Eq)]
struct Letter {
    folded: char,
    source: Range<usize>,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(super) struct Folded(Vec<Letter>);

impl Folded {
    pub(super) fn new(text: &str) -> Self {
        let mut letters: Vec<Letter> = Vec::new();
        for (start, grapheme) in text.grapheme_indices(true) {
            let source = start..start + grapheme.len();
            for folded in fold(grapheme) {
                let space = folded.is_whitespace();
                if space && letters.last().is_none_or(|last| last.folded == ' ') {
                    continue;
                }
                letters.push(Letter {
                    folded: if space { ' ' } else { folded },
                    source: source.clone(),
                });
            }
        }
        letters.pop_if(|last| last.folded == ' ');
        Folded(letters)
    }

    pub(super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(super) fn reads_as(&self, other: &Folded) -> bool {
        self.0.len() == other.0.len() && self.has_at(0, other)
    }

    pub(super) fn find(&self, typed: &Folded) -> Option<Found> {
        if typed.is_empty() {
            return None;
        }
        (0..self.0.len())
            .filter(|&at| self.starts_a_grapheme(at) && self.has_at(at, typed))
            .map(|at| Found {
                place: self.place(at),
                picked: self.0[at].source.start..self.0[at + typed.0.len() - 1].source.end,
            })
            .min_by_key(|found| found.place)
    }

    fn starts_a_grapheme(&self, at: usize) -> bool {
        at == 0 || self.0[at - 1].source != self.0[at].source
    }

    fn has_at(&self, at: usize, typed: &Folded) -> bool {
        let rest = &self.0[at..];
        rest.len() >= typed.0.len()
            && rest
                .iter()
                .zip(&typed.0)
                .all(|(letter, typed)| letter.folded == typed.folded)
    }

    fn place(&self, at: usize) -> Place {
        if at == 0 {
            Place::Start
        } else if self.0[at - 1].folded.is_alphanumeric() {
            Place::Inside
        } else {
            Place::Word
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Place {
    SameName,
    Start,
    Word,
    Inside,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Found {
    pub(super) place: Place,
    pub(super) picked: Range<usize>,
}

fn fold(grapheme: &str) -> Vec<char> {
    grapheme
        .nfkd()
        .collect::<String>()
        .to_lowercase()
        .to_uppercase()
        .to_lowercase()
        .nfkd()
        .filter(|letter| !ACCENTS.contains(letter))
        .collect()
}

#[cfg(test)]
mod tests {
    use stacktite_core::CategoryName;
    use stacktite_ledger::same_category_name;

    use super::*;

    fn picked<'a>(name: &'a str, typed: &str) -> Option<&'a str> {
        Folded::new(name)
            .find(&Folded::new(typed))
            .map(|found| &name[found.picked])
    }

    fn place(name: &str, typed: &str) -> Option<Place> {
        Folded::new(name)
            .find(&Folded::new(typed))
            .map(|found| found.place)
    }

    #[test]
    fn case_is_ignored_and_the_name_keeps_its_own() {
        assert_eq!(picked("Eating out", "EAT"), Some("Eat"));
        assert_eq!(picked("DIY", "diy"), Some("DIY"));
    }

    #[test]
    fn accents_are_ignored_on_either_side() {
        assert_eq!(picked("Café", "cafe"), Some("Café"));
        assert_eq!(picked("Cafe\u{301} bar", "cafe"), Some("Cafe\u{301}"));
        assert_eq!(picked("Cafe", "café"), Some("Cafe"));
        assert_eq!(picked("Ångström", "angstrom"), Some("Ångström"));
    }

    #[test]
    fn a_match_may_start_anywhere_in_a_name() {
        assert_eq!(picked("Greater London travel", "eat"), Some("eat"));
        assert_eq!(picked("Greater London travel", "lon"), Some("Lon"));
        assert_eq!(picked("Greater London travel", "gtl"), None);
    }

    #[test]
    fn the_best_place_in_a_name_is_picked_out_and_the_first_of_equals() {
        assert_eq!(place("Eating out", "eat"), Some(Place::Start));
        assert_eq!(place("Eating out", "out"), Some(Place::Word));
        assert_eq!(place("Food (eating out)", "eat"), Some(Place::Word));
        assert_eq!(place("Greater London", "eat"), Some(Place::Inside));

        let name = "Great treats";
        let found = Folded::new(name).find(&Folded::new("treat")).unwrap();
        assert_eq!((found.place, found.picked), (Place::Word, 6..11));
        let found = Folded::new("Theatre, eats, eating")
            .find(&Folded::new("eat"))
            .unwrap();
        assert_eq!((found.place, found.picked), (Place::Word, 9..12));
    }

    #[test]
    fn the_picked_letters_are_right_when_folding_changes_the_length() {
        assert_eq!(picked("İstanbul trips", "ist"), Some("İst"));
        assert_eq!(picked("Straße tolls", "strasse"), Some("Straße"));
        assert_eq!(picked("STRASSE", "straße"), Some("STRASSE"));
        assert_eq!(picked("ﬁnes and fees", "fines"), Some("ﬁnes"));
        assert_eq!(picked("ﬁnes and fees", "and"), Some("and"));
    }

    #[test]
    fn a_letter_matched_in_part_is_picked_out_whole() {
        assert_eq!(picked("Straße tolls", "stras"), Some("Straß"));
        assert_eq!(picked("ﬁnes", "f"), Some("ﬁ"));
        assert_eq!(picked("한식", "하"), Some("한"));
        assert_eq!(picked("👩‍👧 Family", "👩"), Some("👩‍👧"));
    }

    #[test]
    fn a_match_never_starts_part_way_through_a_letter() {
        assert_eq!(picked("Straße", "se"), None);
        assert_eq!(picked("ﬁnes", "ines"), None);
    }

    #[test]
    fn spaces_round_the_typed_text_and_runs_of_them_do_not_matter() {
        assert_eq!(picked("Eating out", "  eating "), Some("Eating"));
        assert_eq!(picked("Eating out", "eating   o"), Some("Eating o"));
        assert_eq!(
            picked("Pet \u{a0} care", "pet care"),
            Some("Pet \u{a0} care")
        );
    }

    #[test]
    fn names_the_ledger_calls_the_same_read_the_same() {
        let name = |text: &str| CategoryName::new(text).ok();
        let mut compared = 0;
        for letter in ('\u{20}'..'\u{2500}').chain('\u{fb00}'..'\u{ffff}') {
            let written = format!("{letter}a\u{3a3} {letter}");
            let Some(first) = name(&written) else {
                continue;
            };
            let others = [
                written.to_lowercase(),
                written.to_uppercase(),
                written.nfkc().collect(),
                written.nfkd().collect(),
            ];
            for other in others.iter().filter(|other| **other != written) {
                let Some(second) = name(other) else {
                    continue;
                };
                if same_category_name(&first, &second) {
                    compared += 1;
                    assert!(
                        Folded::new(first.as_str()).reads_as(&Folded::new(second.as_str())),
                        "{written:?} and {other:?}"
                    );
                }
            }
        }
        assert!(compared > 2_000, "{compared}");
    }

    #[test]
    fn nothing_typed_finds_nothing() {
        assert_eq!(picked("Eating out", ""), None);
        assert_eq!(picked("Eating out", " \u{a0} "), None);
    }
}
