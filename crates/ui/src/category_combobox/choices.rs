use std::ops::Range;
use std::rc::Rc;

use stacktite_core::{Category, CategoryError, CategoryName};
use stacktite_ledger::{CategoryId, StoredCategory, same_category_name};

use super::matching::{Folded, Found, Place};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice<Id> {
    pub id: Id,
    pub category: Category,
}

impl From<StoredCategory> for Choice<CategoryId> {
    fn from(stored: StoredCategory) -> Self {
        Choice {
            id: stored.id,
            category: stored.category,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Row<Id> {
    Category(Id),
    New,
    Transfer,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Picked<Id> {
    Category(Id),
    New(CategoryName),
    Transfer,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Naming {
    NotOffered,
    Offered(CategoryName),
    Refused(CategoryError),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Match {
    pub(super) index: usize,
    pub(super) picked: Range<usize>,
}

#[derive(Debug, PartialEq, Eq)]
struct Narrowed {
    matches: Vec<Match>,
    naming: Naming,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Choices<Id> {
    choices: Rc<[Choice<Id>]>,
    names: Vec<Folded>,
    current: Option<Id>,
    existing_only: bool,
    text: String,
    marked: Option<Range<usize>>,
    narrowed: Narrowed,
    highlighted: Option<Row<Id>>,
}

impl<Id: Copy + Eq> Choices<Id> {
    pub(super) fn open(
        choices: Rc<[Choice<Id>]>,
        current: Option<Id>,
        existing_only: bool,
    ) -> Self {
        let names = fold_names(&choices);
        let narrowed = narrow(&choices, &names, "", None);
        let mut open = Choices {
            choices,
            names,
            current,
            existing_only,
            text: String::new(),
            marked: None,
            narrowed,
            highlighted: None,
        };
        open.highlighted = open.best();
        open
    }

    pub(super) fn matches(&self) -> &[Match] {
        &self.narrowed.matches
    }

    pub(super) fn category(&self, found: &Match) -> &Choice<Id> {
        &self.choices[found.index]
    }

    pub(super) fn naming(&self) -> &Naming {
        if self.existing_only {
            &Naming::NotOffered
        } else {
            &self.narrowed.naming
        }
    }

    pub(super) fn highlighted(&self) -> Option<Row<Id>> {
        self.highlighted
    }

    pub(super) fn highlighted_match(&self) -> Option<usize> {
        let Some(Row::Category(id)) = self.highlighted else {
            return None;
        };
        self.matches()
            .iter()
            .position(|found| self.category(found).id == id)
    }

    pub(super) fn set_text(&mut self, text: &str, marked: Option<Range<usize>>) -> bool {
        if self.text == text && self.marked == marked {
            return false;
        }
        self.text = text.to_owned();
        self.marked = marked;
        let narrowed = narrow(&self.choices, &self.names, &self.text, self.marked.clone());
        let was = (
            std::mem::replace(&mut self.narrowed, narrowed),
            self.highlighted,
        );
        self.highlighted = self.best();
        was.0 != self.narrowed || was.1 != self.highlighted
    }

    pub(super) fn set_choices(&mut self, choices: Rc<[Choice<Id>]>) -> bool {
        if self.choices == choices {
            return false;
        }
        self.names = fold_names(&choices);
        self.choices = choices;
        let was_naming = std::mem::replace(
            &mut self.narrowed,
            narrow(&self.choices, &self.names, &self.text, self.marked.clone()),
        )
        .naming;
        let kept = self.highlighted.filter(|row| self.rows().contains(row));
        self.highlighted = match (kept, self.highlighted, was_naming) {
            (None, Some(Row::New), Naming::Offered(name)) => self.named(&name),
            _ => kept,
        };
        true
    }

    pub(super) fn set_current(&mut self, current: Option<Id>) {
        self.current = current;
    }

    pub(super) fn step(&mut self, forward: bool) -> bool {
        let rows = self.rows();
        if rows.is_empty() {
            return false;
        }
        let at = self
            .highlighted
            .and_then(|row| rows.iter().position(|other| *other == row));
        let next = rows[crate::focus::cycle(at, rows.len(), forward)];
        self.highlight(next)
    }

    pub(super) fn highlight(&mut self, row: Row<Id>) -> bool {
        self.highlighted.replace(row) != Some(row)
    }

    pub(super) fn picked(&self, row: Row<Id>) -> Option<Picked<Id>> {
        match (row, self.naming()) {
            (Row::Category(id), _) => Some(Picked::Category(id)),
            (Row::New, Naming::Offered(name)) => Some(Picked::New(name.clone())),
            (Row::New, _) => None,
            (Row::Transfer, _) => Some(Picked::Transfer),
        }
    }

    fn rows(&self) -> Vec<Row<Id>> {
        let mut rows: Vec<Row<Id>> = self
            .matches()
            .iter()
            .map(|found| Row::Category(self.category(found).id))
            .collect();
        if matches!(self.naming(), Naming::Offered(_)) {
            rows.push(Row::New);
        }
        if !self.existing_only {
            rows.push(Row::Transfer);
        }
        rows
    }

    fn best(&self) -> Option<Row<Id>> {
        let first = self.matches().first();
        match (first, self.naming()) {
            (Some(first), _) if first.picked.is_empty() => self
                .current
                .filter(|&id| self.choices.iter().any(|choice| choice.id == id))
                .map(Row::Category),
            (Some(first), _) => Some(Row::Category(self.category(first).id)),
            (None, Naming::Offered(_)) => Some(Row::New),
            (None, _) => None,
        }
    }

    fn named(&self, name: &CategoryName) -> Option<Row<Id>> {
        self.choices
            .iter()
            .find(|choice| same_category_name(&choice.category.name, name))
            .map(|choice| Row::Category(choice.id))
    }
}

fn fold_names<Id>(choices: &[Choice<Id>]) -> Vec<Folded> {
    choices
        .iter()
        .map(|choice| Folded::new(choice.category.name.as_str()))
        .collect()
}

fn narrow<Id>(
    choices: &[Choice<Id>],
    names: &[Folded],
    text: &str,
    marked: Option<Range<usize>>,
) -> Narrowed {
    let (matches, naming) = matching(choices, names, text);
    let Some(marked) = marked else {
        return Narrowed { matches, naming };
    };
    let matches = if matches.is_empty() {
        let settled = format!("{}{}", &text[..marked.start], &text[marked.end..]);
        matching(choices, names, &settled).0
    } else {
        matches
    };
    Narrowed {
        matches,
        naming: Naming::NotOffered,
    }
}

fn matching<Id>(choices: &[Choice<Id>], names: &[Folded], text: &str) -> (Vec<Match>, Naming) {
    let name = CategoryName::new(text);
    if name == Err(CategoryError::EmptyName) {
        let every = (0..choices.len()).map(|index| Match {
            index,
            picked: 0..0,
        });
        return (every.collect(), Naming::NotOffered);
    }
    let typed = Folded::new(text);
    let is_same = |index: usize| {
        names[index].reads_as(&typed)
            && name
                .as_ref()
                .is_ok_and(|name| same_category_name(&choices[index].category.name, name))
    };
    let mut found: Vec<(Place, Match)> = names
        .iter()
        .enumerate()
        .filter_map(|(index, folded)| {
            let Found { place, picked } = if is_same(index) {
                Found {
                    place: Place::SameName,
                    picked: 0..choices[index].category.name.as_str().len(),
                }
            } else {
                folded.find(&typed)?
            };
            Some((place, Match { index, picked }))
        })
        .collect();
    found.sort_by_key(|(place, _)| *place);
    let taken = found
        .first()
        .is_some_and(|(place, _)| *place == Place::SameName);
    let naming = match name {
        Err(refused) => Naming::Refused(refused),
        Ok(_) if taken => Naming::NotOffered,
        Ok(name) => Naming::Offered(name),
    };
    (found.into_iter().map(|(_, found)| found).collect(), naming)
}

#[cfg(test)]
mod tests {
    use stacktite_core::Swatch;

    use super::*;

    const NAMES: [&str; 6] = [
        "Bills",
        "Eating out",
        "Greater London travel",
        "Groceries",
        "Repeat orders",
        "Work eats",
    ];

    fn choice(id: u32, name: &str) -> Choice<u32> {
        Choice {
            id,
            category: Category {
                name: CategoryName::new(name).unwrap(),
                swatch: Swatch::new(1).unwrap(),
            },
        }
    }

    fn list(names: &[&str]) -> Rc<[Choice<u32>]> {
        (0..)
            .zip(names)
            .map(|(id, name)| choice(id, name))
            .collect()
    }

    fn open(names: &[&str]) -> Choices<u32> {
        Choices::open(list(names), None, false)
    }

    fn typed(names: &[&str], text: &str) -> Choices<u32> {
        let mut choices = open(names);
        choices.set_text(text, None);
        choices
    }

    fn shown(choices: &Choices<u32>) -> Vec<&str> {
        choices
            .matches()
            .iter()
            .map(|found| choices.category(found).category.name.as_str())
            .collect()
    }

    fn offered(choices: &Choices<u32>) -> Option<&str> {
        match choices.naming() {
            Naming::Offered(name) => Some(name.as_str()),
            _ => None,
        }
    }

    #[test]
    fn opening_shows_every_category_in_the_given_order_with_nothing_picked_out() {
        let choices = open(&NAMES);
        assert_eq!(shown(&choices), NAMES);
        assert!(
            choices
                .matches()
                .iter()
                .all(|found| found.picked.is_empty())
        );
        assert_eq!(choices.naming(), &Naming::NotOffered);
    }

    #[test]
    fn opening_highlights_the_current_category() {
        let choices = Choices::open(list(&NAMES), Some(3), false);
        assert_eq!(choices.highlighted(), Some(Row::Category(3)));
        assert_eq!(choices.highlighted_match(), Some(3));
    }

    #[test]
    fn opening_without_a_current_category_highlights_nothing() {
        assert_eq!(open(&NAMES).highlighted(), None);
        let gone = Choices::open(list(&NAMES), Some(99), false);
        assert_eq!(gone.highlighted(), None);
    }

    #[test]
    fn matches_are_ordered_by_where_they_start_and_then_as_given() {
        let choices = typed(&NAMES, "eat");
        assert_eq!(
            shown(&choices),
            [
                "Eating out",
                "Work eats",
                "Greater London travel",
                "Repeat orders"
            ]
        );
    }

    #[test]
    fn the_category_with_the_typed_name_comes_first() {
        let names = ["Cafe", "Cafes", "Café"];
        assert_eq!(shown(&typed(&names, "café")), ["Café", "Cafe", "Cafes"]);
        assert_eq!(shown(&typed(&names, "cafe")), ["Cafe", "Cafes", "Café"]);
    }

    #[test]
    fn typing_highlights_the_best_match_and_clearing_goes_back_to_the_current_one() {
        let mut choices = Choices::open(list(&NAMES), Some(3), false);
        assert!(choices.set_text("eat", None));
        assert_eq!(choices.highlighted(), Some(Row::Category(1)));
        choices.step(true);
        assert!(choices.set_text("eats", None));
        assert_eq!(choices.highlighted(), Some(Row::Category(5)));
        assert!(choices.set_text("", None));
        assert_eq!(choices.highlighted(), Some(Row::Category(3)));
    }

    #[test]
    fn a_name_nothing_matches_highlights_the_new_category() {
        let choices = typed(&NAMES, "Holidays");
        assert_eq!(shown(&choices), [""; 0]);
        assert_eq!(choices.highlighted(), Some(Row::New));
        assert_eq!(
            choices.picked(Row::New),
            Some(Picked::New(CategoryName::new("Holidays").unwrap()))
        );
    }

    #[test]
    fn a_new_category_is_offered_below_near_matches_with_its_name_trimmed() {
        let choices = typed(&NAMES, "  eat ");
        assert_eq!(offered(&choices), Some("eat"));
        assert_eq!(choices.highlighted(), Some(Row::Category(1)));
    }

    #[test]
    fn a_new_category_is_never_offered_when_the_ledger_would_call_it_a_duplicate() {
        for (name, text) in [
            ("Groceries", "GROCERIES"),
            ("Eating out", " eating   out "),
            ("Café", "cafe\u{301}"),
            ("Straße", "STRASSE"),
        ] {
            let choices = typed(&[name], text);
            assert_eq!(choices.naming(), &Naming::NotOffered, "{text:?}");
            assert_eq!(choices.highlighted(), Some(Row::Category(0)), "{text:?}");
        }
        assert_eq!(offered(&typed(&["Café"], "cafe")), Some("cafe"));
    }

    #[test]
    fn a_name_the_ledger_refuses_is_not_offered_and_says_why() {
        let choices = typed(&NAMES, "Eat\u{200b}ing");
        assert_eq!(
            choices.naming(),
            &Naming::Refused(CategoryError::HiddenCharacter('\u{200b}'))
        );
        assert_eq!(choices.highlighted(), None);
        assert_eq!(choices.picked(Row::New), None);
        assert_eq!(choices.rows(), [Row::Transfer]);
    }

    #[test]
    fn blank_text_counts_as_nothing_typed() {
        for text in ["   ", "\u{a0}", "\u{200b}"] {
            let choices = typed(&NAMES, text);
            assert_eq!(shown(&choices), NAMES, "{text:?}");
            assert_eq!(choices.naming(), &Naming::NotOffered, "{text:?}");
            assert_eq!(choices.highlighted(), None, "{text:?}");
        }
    }

    #[test]
    fn a_name_that_is_only_an_accent_matches_nothing_else() {
        let choices = typed(&NAMES, "\u{b4}");
        assert_eq!(shown(&choices), [""; 0]);
        assert_eq!(choices.highlighted(), Some(Row::New));
    }

    #[test]
    fn with_no_categories_only_a_new_one_and_a_transfer_can_be_picked() {
        let mut choices = open(&[]);
        assert_eq!(choices.rows(), [Row::Transfer]);
        choices.set_text("Rent", None);
        assert_eq!(choices.rows(), [Row::New, Row::Transfer]);
        assert_eq!(choices.highlighted(), Some(Row::New));
    }

    #[test]
    fn a_list_of_existing_categories_offers_no_new_one_and_no_transfer() {
        let mut choices = Choices::open(list(&NAMES[..2]), Some(1), true);
        assert!(choices.step(true));
        assert_eq!(choices.highlighted(), Some(Row::Category(0)));
        choices.set_text("eat", None);
        assert_eq!(shown(&choices), ["Eating out"]);
        assert_eq!(offered(&choices), None);
        choices.set_text("pets", None);
        assert_eq!(choices.highlighted(), None);
        assert!(!choices.step(true));
        choices.set_text("a\u{200b}", None);
        assert_eq!(choices.naming(), &Naming::NotOffered);
    }

    #[test]
    fn the_arrows_reach_every_row_and_go_round() {
        let mut choices = typed(&["Eating out", "Work eats"], "eat");
        let mut seen = vec![choices.highlighted().unwrap()];
        for _ in 0..4 {
            assert!(choices.step(true));
            seen.push(choices.highlighted().unwrap());
        }
        let round = [
            Row::Category(0),
            Row::Category(1),
            Row::New,
            Row::Transfer,
            Row::Category(0),
        ];
        assert_eq!(seen, round);
        choices.step(false);
        assert_eq!(choices.highlighted(), Some(Row::Transfer));
    }

    #[test]
    fn from_nothing_the_arrows_start_at_either_end() {
        let mut down = open(&NAMES);
        down.step(true);
        assert_eq!(down.highlighted(), Some(Row::Category(0)));
        let mut up = open(&NAMES);
        up.step(false);
        assert_eq!(up.highlighted(), Some(Row::Transfer));
    }

    #[test]
    fn nothing_is_reported_as_changed_when_nothing_is() {
        let mut choices = typed(&NAMES, "eat");
        assert!(!choices.set_text("eat", None));
        assert!(!choices.highlight(Row::Category(1)));
        assert!(!choices.set_choices(list(&NAMES)));
        let mut only_transfer = open(&[]);
        assert!(only_transfer.step(true));
        assert!(!only_transfer.step(true));
        assert!(!open(&NAMES).set_text(" ", None));
    }

    #[test]
    fn composing_narrows_by_the_marked_text_without_offering_a_new_name() {
        let mut choices = open(&["한식", "Bills"]);
        choices.set_text("하", Some(0..3));
        assert_eq!(shown(&choices), ["한식"]);
        assert_eq!(choices.naming(), &Naming::NotOffered);
        choices.set_text("하", None);
        assert_eq!(offered(&choices), Some("하"));
    }

    #[test]
    fn marked_text_that_matches_nothing_leaves_the_list_as_the_rest_has_it() {
        let mut choices = open(&["餐饮", "Eating out", "Groceries"]);
        choices.set_text("can yin", Some(0..7));
        assert_eq!(shown(&choices), ["餐饮", "Eating out", "Groceries"]);
        assert_eq!(choices.highlighted(), None);

        choices.set_text("eat\u{b4}zz", Some(3..7));
        assert_eq!(shown(&choices), ["Eating out"]);
        assert_eq!(choices.naming(), &Naming::NotOffered);
    }

    #[test]
    fn a_changed_list_keeps_the_text_and_the_highlight() {
        let mut choices = typed(&NAMES, "eat");
        choices.highlight(Row::Category(5));
        let mut longer = list(&NAMES).to_vec();
        longer.insert(0, choice(90, "Eat"));
        assert!(choices.set_choices(longer.into()));
        assert_eq!(shown(&choices)[0], "Eat");
        assert_eq!(choices.highlighted(), Some(Row::Category(5)));
        assert_eq!(choices.naming(), &Naming::NotOffered);
    }

    #[test]
    fn a_highlighted_category_that_goes_leaves_nothing_highlighted() {
        let mut choices = typed(&NAMES, "eat");
        choices.set_choices(list(&NAMES[2..]));
        choices.highlight(Row::Category(0));
        let without: Vec<_> = list(&NAMES[2..]).iter().skip(1).cloned().collect();
        choices.set_choices(without.into());
        assert_eq!(choices.highlighted(), None);
    }

    #[test]
    fn a_new_name_someone_else_just_created_becomes_that_category() {
        let mut choices = typed(&NAMES, "Holidays");
        let mut longer = list(&NAMES).to_vec();
        longer.push(choice(90, "HOLIDAYS"));
        choices.set_choices(longer.into());
        assert_eq!(choices.highlighted(), Some(Row::Category(90)));
        assert_eq!(choices.naming(), &Naming::NotOffered);
    }
}
