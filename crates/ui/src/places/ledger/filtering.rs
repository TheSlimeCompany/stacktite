use gpui::{Context, Entity, SharedString, Window};
use stacktite_ledger::{
    AccountId, CategoryFilter, CategoryId, Flow, MAX_SEARCH_LENGTH, Search, SearchTooLong,
    TransactionFilter,
};

use super::header::Header;
use super::register::Register;
use super::{LedgerView, Load};
use crate::period::Shown;
use crate::places::Place;
use crate::places::accounts::AccountOpened;
use crate::search_field::{SearchField, SearchFieldEvent};
use crate::select::{Select, SelectEvent};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Drill {
    pub filter: TransactionFilter,
    pub name: SharedString,
    pub from: Place,
}

impl Drill {
    pub fn from_account(opened: &AccountOpened, from: Place) -> Self {
        Drill {
            filter: TransactionFilter::account(opened.account),
            name: opened.name.clone(),
            from,
        }
    }

    pub fn into_category(
        category: CategoryFilter,
        name: impl Into<SharedString>,
        from: Place,
    ) -> Self {
        Drill {
            filter: TransactionFilter {
                category: Some(category),
                ..TransactionFilter::everything()
            },
            name: name.into(),
            from,
        }
    }

    pub fn account(&self) -> Option<AccountId> {
        self.filter.account
    }

    pub(super) fn is_into_a_category(&self) -> bool {
        let Some(category) = self.filter.category else {
            return false;
        };
        let spent_on_nothing_known =
            category == CategoryFilter::Uncategorised && self.filter.flow == Some(Flow::WentOut);
        let only_its_category = TransactionFilter {
            category: None,
            currency: None,
            flow: self.filter.flow.filter(|_| !spent_on_nothing_known),
            ..self.filter.clone()
        };
        only_its_category == TransactionFilter::everything()
    }

    fn is_into_one_thing(&self) -> bool {
        self.is_into_a_category()
            || self
                .account()
                .is_some_and(|account| self.filter == TransactionFilter::account(account))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Gone {
    Account,
    Category,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Part {
    Account,
    Category,
    Currency,
    Flow,
    Words,
}

impl Part {
    pub(super) const ALL: [Part; 5] = [
        Part::Account,
        Part::Category,
        Part::Currency,
        Part::Flow,
        Part::Words,
    ];

    pub(super) fn is_set(self, filter: &TransactionFilter) -> bool {
        match self {
            Part::Account => filter.account.is_some(),
            Part::Category => filter.category.is_some(),
            Part::Currency => filter.currency.is_some(),
            Part::Flow => filter.flow.is_some(),
            Part::Words => !filter.search.is_empty(),
        }
    }

    fn clear(self, filter: &mut TransactionFilter) {
        match self {
            Part::Account => filter.account = None,
            Part::Category => filter.category = None,
            Part::Currency => filter.currency = None,
            Part::Flow => filter.flow = None,
            Part::Words => filter.search = Search::default(),
        }
    }
}

pub(super) fn parts_set(filter: &TransactionFilter) -> usize {
    Part::ALL.iter().filter(|part| part.is_set(filter)).count()
}

pub(super) fn in_any_period(filter: &TransactionFilter) -> TransactionFilter {
    TransactionFilter {
        period: None,
        ..filter.clone()
    }
}

fn joined(words: &Search, typed: &str) -> Result<Search, SearchTooLong> {
    Search::new(&format!("{} {typed}", words.as_str()))
}

fn too_long(problem: SearchTooLong) -> SharedString {
    format!(
        "That search is {} characters long. Shorten it to {MAX_SEARCH_LENGTH} or fewer.",
        problem.length
    )
    .into()
}

impl LedgerView {
    pub(super) fn is_about_its_thing(&self) -> bool {
        let drill = self
            .drill
            .as_ref()
            .filter(|drill| drill.is_into_one_thing());
        drill.is_some_and(|drill| match &self.load {
            Load::Loaded(register) => in_any_period(&register.filter) == drill.filter,
            _ => self.narrowed == drill.filter,
        })
    }

    pub(super) fn has_nothing_to_search(&self) -> bool {
        self.wanted == Some(Shown::NoTransactions)
    }

    pub(crate) fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.has_nothing_to_search() && self.dialog.is_none() {
            let search = self.header.search.clone();
            search.update(cx, |search, cx| search.focus(window, cx));
        }
    }

    fn renarrow(&mut self, cx: &mut Context<Self>) -> bool {
        let typed = self.header.search.read(cx).text(cx).to_owned();
        let search = joined(&self.filter.search, &typed);
        self.search_problem = search.as_ref().err().copied().map(too_long);
        let invalid = self.search_problem.is_some();
        self.header
            .search
            .update(cx, |search, cx| search.set_invalid(invalid, cx));
        cx.notify();
        let narrowed = match search {
            Ok(search) => TransactionFilter {
                search,
                ..self.filter.clone()
            },
            Err(_) => self.filter.clone(),
        };
        let changed = narrowed != self.narrowed;
        self.narrowed = narrowed;
        changed
    }

    fn refilter(&mut self, cx: &mut Context<Self>) {
        if self.renarrow(cx) && self.wanted.is_some() && self.freshness.start() {
            self.load(cx);
        }
    }

    pub(super) fn set_filter(&mut self, filter: TransactionFilter, cx: &mut Context<Self>) {
        self.filter = filter;
        self.header.show_choices(&self.filter, cx);
        self.refilter(cx);
    }

    pub(super) fn search_event(
        &mut self,
        search: &Entity<SearchField>,
        event: &SearchFieldEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            SearchFieldEvent::Changed => self.refilter(cx),
            SearchFieldEvent::Submitted => {
                if let Ok(words) = joined(&self.filter.search, search.read(cx).text(cx)) {
                    self.filter.search = words;
                    search.update(cx, |search, cx| search.empty(window, cx));
                    self.focus_rows(window, cx);
                }
            }
            SearchFieldEvent::Left => self.focus_rows(window, cx),
        }
    }

    pub(super) fn account_event(
        &mut self,
        _: &Entity<Select>,
        event: &SelectEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let SelectEvent::Chosen(index) = *event;
        let account = self.header.account_at(index);
        let filter = TransactionFilter {
            account,
            ..self.filter.clone()
        };
        self.set_filter(filter, cx);
    }

    pub(super) fn category_filter_event(
        &mut self,
        _: &Entity<Select>,
        event: &SelectEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let SelectEvent::Chosen(index) = *event;
        let category = self.header.category_at(index);
        let filter = TransactionFilter {
            category,
            ..self.filter.clone()
        };
        self.set_filter(filter, cx);
    }

    pub(super) fn clear_part(&mut self, part: Part, window: &mut Window, cx: &mut Context<Self>) {
        let mut filter = self.filter.clone();
        part.clear(&mut filter);
        self.set_filter(filter, cx);
        self.focus_rows(window, cx);
    }

    pub(super) fn clear_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.start_again(TransactionFilter::everything(), window, cx);
    }

    pub(super) fn clear_what_was_added(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let opened_with = self
            .drill
            .as_ref()
            .map(|drill| drill.filter.clone())
            .unwrap_or_default();
        self.start_again(opened_with, window, cx);
    }

    fn start_again(
        &mut self,
        filter: TransactionFilter,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.header
            .search
            .update(cx, |search, cx| search.empty(window, cx));
        self.set_filter(filter, cx);
        self.focus_rows(window, cx);
    }

    pub(super) fn forget(&mut self, gone: Gone, cx: &mut Context<Self>) -> bool {
        let part = match gone {
            Gone::Account => Part::Account,
            Gone::Category => Part::Category,
        };
        let opened_on_it = self.drill.as_ref().is_some_and(|drill| match gone {
            Gone::Account => {
                drill.filter.account.is_some() && drill.filter.account == self.filter.account
            }
            Gone::Category => {
                drill.filter.category.is_some() && drill.filter.category == self.filter.category
            }
        });
        if opened_on_it || !part.is_set(&self.filter) {
            return false;
        }
        part.clear(&mut self.filter);
        self.header.show_choices(&self.filter, cx);
        self.renarrow(cx)
    }

    pub(super) fn show_in_header(&mut self, cx: &mut Context<Self>) {
        if let Load::Loaded(register) = &self.load {
            self.header.offer(register, &self.filter, cx);
        }
    }
}

impl Header {
    fn account_at(&self, index: usize) -> Option<AccountId> {
        self.account_ids.get(index.checked_sub(1)?).copied()
    }

    fn category_at(&self, index: usize) -> Option<CategoryFilter> {
        match index {
            0 => None,
            1 => Some(CategoryFilter::Uncategorised),
            index => {
                let id = self.category_ids.get(index - 2).copied()?;
                Some(CategoryFilter::In(id))
            }
        }
    }

    pub(super) fn index_of_account(&self, account: Option<AccountId>) -> usize {
        account
            .and_then(|account| self.account_ids.iter().position(|id| *id == account))
            .map_or(0, |index| index + 1)
    }

    pub(super) fn index_of_category(&self, category: Option<CategoryFilter>) -> usize {
        let place = |id: CategoryId| self.category_ids.iter().position(|stored| *stored == id);
        match category {
            None => 0,
            Some(CategoryFilter::Uncategorised) => 1,
            Some(CategoryFilter::In(id)) => place(id).map_or(0, |index| index + 2),
        }
    }
}

impl Register {
    pub(super) fn is_filtered(&self) -> bool {
        parts_set(&self.filter) > 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_words_are_added_to_the_words_already_chosen() {
        let words = Search::new("greenway").unwrap();
        assert_eq!(joined(&words, "").unwrap(), words);
        assert_eq!(joined(&words, "  ").unwrap(), words);
        assert_eq!(
            joined(&words, " 52.18 ").unwrap().as_str(),
            "greenway 52.18"
        );
        assert_eq!(joined(&Search::default(), "tea").unwrap().as_str(), "tea");
    }

    #[test]
    fn a_search_that_is_too_long_says_by_how_much() {
        let problem = joined(&Search::default(), &"a".repeat(215)).unwrap_err();
        assert_eq!(
            too_long(problem),
            "That search is 215 characters long. Shorten it to 200 or fewer."
        );
    }

    #[test]
    fn every_part_of_a_filter_but_its_period_can_be_counted_and_cleared() {
        use stacktite_core::{Account, AccountKind, Currency, Month, MonthRange};
        use stacktite_ledger::{Flow, Ledger, Period};

        let ledger = Ledger::open_in_memory().unwrap();
        let gbp = Currency::new("GBP").unwrap();
        let account = Account::new("Everyday", AccountKind::Current, gbp, None).unwrap();
        let mut filter = TransactionFilter {
            account: Some(ledger.create_account(&account).unwrap()),
            period: Some(Period::from(MonthRange::one(Month::new(2026, 11).unwrap()))),
            category: Some(CategoryFilter::Uncategorised),
            currency: Some(gbp),
            flow: Some(Flow::WentOut),
            search: Search::new("tea").unwrap(),
        };
        for (cleared, part) in Part::ALL.into_iter().enumerate() {
            assert_eq!(parts_set(&filter), Part::ALL.len() - cleared);
            part.clear(&mut filter);
            assert!(!part.is_set(&filter));
        }
        assert_eq!(in_any_period(&filter), TransactionFilter::everything());
    }
}
