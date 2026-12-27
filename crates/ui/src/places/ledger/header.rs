use gpui::{
    AnyElement, Context, Div, ElementId, Entity, FocusHandle, Pixels, SharedString, Subscription,
    Window, div, prelude::*, px,
};
use stacktite_ledger::{AccountId, CategoryFilter, CategoryId, Flow, TransactionFilter};

use super::figures::{Shown, Tone};
use super::filtering::{Part, parts_set};
use super::register::{Figures, Register};
use super::{LedgerView, Load};
use crate::button::{self, Button};
use crate::places::accounts::error_line;
use crate::places::{GoBack, Place, title_area};
use crate::search_field::SearchField;
use crate::select::{Mark, Select, SelectOption, filter_value, resting_shadow};
use crate::swatch;
use crate::theme;

const TITLE_AT_LEAST: Pixels = px(96.);
const TITLE_SWATCH: Pixels = theme::SPACING_2_5;

pub(super) struct Header {
    pub(super) search: Entity<SearchField>,
    accounts: Entity<Select>,
    pub(super) account_ids: Vec<AccountId>,
    categories: Entity<Select>,
    pub(super) category_ids: Vec<CategoryId>,
    pub(super) clear_words: FocusHandle,
    clear_currency: FocusHandle,
    clear_flow: FocusHandle,
    pub(super) clear_all: FocusHandle,
    _events: [Subscription; 3],
}

impl Header {
    pub(super) fn new(window: &mut Window, cx: &mut Context<LedgerView>) -> Self {
        let search = cx.new(|cx| SearchField::new("Search words or amounts", window, cx));
        let accounts = cx.new(|cx| Select::filter("Account", "All", window, cx));
        let categories = cx.new(|cx| Select::filter("Category", "All", window, cx));
        let events = [
            cx.subscribe_in(&search, window, LedgerView::search_event),
            cx.subscribe_in(&accounts, window, LedgerView::account_event),
            cx.subscribe_in(&categories, window, LedgerView::category_filter_event),
        ];
        Header {
            search,
            accounts,
            account_ids: Vec::new(),
            categories,
            category_ids: Vec::new(),
            clear_words: cx.focus_handle(),
            clear_currency: cx.focus_handle(),
            clear_flow: cx.focus_handle(),
            clear_all: cx.focus_handle(),
            _events: events,
        }
    }

    #[cfg(all(test, target_os = "linux"))]
    pub(super) fn accounts(&self) -> &Entity<Select> {
        &self.accounts
    }

    #[cfg(all(test, target_os = "linux"))]
    pub(super) fn categories(&self) -> &Entity<Select> {
        &self.categories
    }

    pub(super) fn offer(
        &mut self,
        register: &Register,
        filter: &TransactionFilter,
        cx: &mut Context<LedgerView>,
    ) {
        self.account_ids = register.accounts.iter().map(|(id, _)| *id).collect();
        self.category_ids = register.categories.iter().map(|stored| stored.id).collect();
        let accounts = std::iter::once(SelectOption::new("All"))
            .chain(
                register
                    .accounts
                    .iter()
                    .map(|(_, name)| SelectOption::new(name.clone())),
            )
            .collect();
        let uncategorised = SelectOption::new("Uncategorised").mark(Mark::Uncategorised);
        let categories = [SelectOption::new("All"), uncategorised]
            .into_iter()
            .chain(register.categories.iter().map(|stored| {
                SelectOption::new(stored.category.name.as_str().to_owned())
                    .mark(Mark::Category(stored.category.swatch))
            }))
            .collect();
        offer(&self.accounts, accounts, cx);
        offer(&self.categories, categories, cx);
        self.show_choices(filter, cx);
        let matches = register.matched.count();
        self.search.update(cx, |search, cx| {
            search.set_matches(Some(matches.into()), cx)
        });
    }

    pub(super) fn show_choices(&self, filter: &TransactionFilter, cx: &mut Context<LedgerView>) {
        let account = self.index_of_account(filter.account);
        self.accounts
            .update(cx, |select, cx| select.set_chosen(Some(account), cx));
        let category = self.index_of_category(filter.category);
        self.categories
            .update(cx, |select, cx| select.set_chosen(Some(category), cx));
    }
}

fn offer(select: &Entity<Select>, options: Vec<SelectOption>, cx: &mut Context<LedgerView>) {
    if select.read(cx).options() != options {
        select.update(cx, |select, cx| {
            let chosen = select.chosen();
            select.set_options(options, chosen, cx);
        });
    }
}

impl LedgerView {
    pub(super) fn render_title(&self) -> impl IntoElement {
        title_area()
            .children(self.drill.as_ref().map(|drill| {
                div()
                    .font_weight(theme::FONT_WEIGHT_REGULAR)
                    .flex_none()
                    .child(button::back(
                        "ledger-back",
                        drill.from.title(),
                        &self.back_focus,
                        |window, cx| window.dispatch_action(Box::new(GoBack), cx),
                    ))
            }))
            .child(
                div()
                    .flex_auto()
                    .min_w(TITLE_AT_LEAST)
                    .flex()
                    .items_center()
                    .gap(theme::SPACING_2_5)
                    .overflow_hidden()
                    .children(self.render_subject()),
            )
            .children(self.render_selected())
            .children((!self.has_nothing_to_search()).then(|| self.header.search.clone()))
            .child(self.period_picker.clone())
    }

    fn render_subject(&self) -> Vec<AnyElement> {
        let name = |name: SharedString| {
            div()
                .flex_none()
                .max_w_full()
                .truncate()
                .child(name)
                .into_any_element()
        };
        let Some(drill) = self.drill.as_ref().filter(|_| self.is_about_its_thing()) else {
            return vec![name(Place::Ledger.title().into())];
        };
        let Load::Loaded(register) = &self.load else {
            return vec![name(drill.name.clone())];
        };
        if let Some(figures) = &register.figures {
            return vec![
                name(figures.name.clone()),
                detail(figures.detail.clone()).into_any_element(),
            ];
        }
        let marked = |mark: Div| mark.size(TITLE_SWATCH).into_any_element();
        let stored = match drill.filter.category {
            Some(CategoryFilter::In(id)) => {
                register.categories.iter().find(|stored| stored.id == id)
            }
            Some(CategoryFilter::Uncategorised) | None => None,
        };
        match stored {
            Some(stored) => vec![
                marked(swatch::filled(theme::swatch(stored.category.swatch))),
                name(stored.category.name.as_str().to_owned().into()),
                detail(match drill.filter.currency {
                    Some(currency) => format!("Category \u{b7} {currency}").into(),
                    None => "Category".into(),
                })
                .into_any_element(),
            ],
            None => vec![marked(swatch::hollow()), name("Uncategorised".into())],
        }
    }

    fn render_selected(&self) -> Option<impl IntoElement + use<>> {
        let count = self.selection.len();
        (count > 0).then(|| {
            div()
                .flex_none()
                .text_size(theme::TEXT_LABEL)
                .line_height(theme::LEADING_LABEL)
                .font_weight(theme::FONT_WEIGHT_REGULAR)
                .text_color(theme::COLOR_MUTED)
                .child(format!("{count} selected"))
        })
    }

    pub(super) fn render_below_title(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.is_about_its_thing() {
            let Load::Loaded(register) = &self.load else {
                return None;
            };
            return Some(match &register.figures {
                Some(figures) => figure_row(&figures.shown())
                    .child(self.render_actions(cx))
                    .into_any_element(),
                None => figure_row(&register.category_figures).into_any_element(),
            });
        }
        if self.has_nothing_to_search() {
            return None;
        }
        Some(self.render_filter_row(cx).into_any_element())
    }

    pub(super) fn render_problems(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        self.search_problem
            .iter()
            .chain(self.changes.read(cx).problem())
            .map(|problem| {
                div()
                    .flex_none()
                    .pb(theme::SPACING_3)
                    .child(error_line(problem.clone()))
                    .into_any_element()
            })
            .collect()
    }

    fn render_filter_row(&self, cx: &mut Context<Self>) -> Div {
        let category_first = self
            .drill
            .as_ref()
            .is_some_and(|drill| drill.filter.category.is_some());
        let (account, category) = (&self.header.accounts, &self.header.categories);
        let menus = if category_first {
            [category, account]
        } else {
            [account, category]
        };
        let count = match &self.load {
            Load::Loaded(register) if register.is_filtered() => {
                Some(register.matched.count_and_totals())
            }
            Load::Loaded(register) => Some(register.matched.count()),
            _ => None,
        };
        div()
            .flex_none()
            .flex()
            .items_start()
            .gap(theme::SPACING_4)
            .pb(theme::SPACING_4)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(theme::SPACING_2)
                    .children(menus.map(Clone::clone))
                    .children(self.render_chips(cx))
                    .when(parts_set(&self.filter) > 1, |row| {
                        row.child(self.render_clear_all(cx))
                    }),
            )
            .child(
                div()
                    .h(theme::SPACING_CONTROL)
                    .flex()
                    .items_center()
                    .text_right()
                    .text_size(theme::TEXT_META)
                    .line_height(theme::LEADING_LABEL)
                    .text_color(theme::COLOR_FAINT)
                    .children(count),
            )
    }

    fn render_chips(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let filter = &self.filter;
        let header = &self.header;
        let currency = filter.currency.map(|currency| currency.code().to_owned());
        let flow = filter.flow.map(|flow| flow_name(flow).to_owned());
        let words = (!filter.search.is_empty())
            .then(|| format!("\u{201c}{}\u{201d}", filter.search.as_str()));
        [
            (Part::Currency, "Currency", currency, &header.clear_currency),
            (Part::Flow, "Money", flow, &header.clear_flow),
            (Part::Words, "Words", words, &header.clear_words),
        ]
        .into_iter()
        .filter_map(|(part, label, value, focus)| {
            let clear = cx.listener(move |view, _: &(), window, cx| {
                view.clear_part(part, window, cx);
            });
            let clear = button::clear(ElementId::from(label), focus, move |window, cx| {
                clear(&(), window, cx)
            });
            Some(chip(label, value?.into()).child(clear).into_any_element())
        })
        .collect()
    }

    fn render_clear_all(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let clear = cx.listener(|view, _: &(), window, cx| view.clear_all(window, cx));
        button::text(
            "clear-all",
            "Clear all",
            &self.header.clear_all,
            move |window, cx| clear(&(), window, cx),
        )
    }

    fn render_actions(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let edit = cx.listener(|view, _: &(), window, cx| view.edit_account(window, cx));
        let imports = cx.listener(|view, _: &(), window, cx| view.show_imports(window, cx));
        div()
            .flex_none()
            .flex()
            .gap(theme::SPACING_2)
            .child(
                Button::quiet("account-imports", "Imports", &self.imports_focus)
                    .on_press(move |window, cx| imports(&(), window, cx)),
            )
            .child(
                Button::quiet("edit-account", "Edit account", &self.edit_focus)
                    .on_press(move |window, cx| edit(&(), window, cx)),
            )
    }
}

impl Figures {
    fn shown(&self) -> [Shown; 4] {
        [
            Shown::new("Balance", self.balance.clone(), Tone::Key),
            Shown::new("Money in", self.money_in.clone(), Tone::Key),
            Shown::new("Money out", self.money_out.clone(), Tone::Plain),
            Shown::new("Last import", self.last_import.clone(), Tone::Quiet),
        ]
    }
}

fn flow_name(flow: Flow) -> &'static str {
    match flow {
        Flow::CameIn => "In",
        Flow::WentOut => "Out",
        Flow::Both => "In and out",
    }
}

fn detail(text: SharedString) -> Div {
    div()
        .min_w_0()
        .truncate()
        .text_size(theme::TEXT_LABEL)
        .line_height(theme::LEADING_LABEL)
        .font_weight(theme::FONT_WEIGHT_REGULAR)
        .text_color(theme::COLOR_FAINT)
        .child(text)
}

fn chip(label: &'static str, value: SharedString) -> Div {
    div()
        .h(theme::SPACING_CONTROL)
        .flex_none()
        .flex()
        .items_center()
        .gap(theme::SPACING_1_5)
        .pl(theme::SPACING_2_5)
        .pr(theme::SPACING_1_5)
        .rounded(theme::RADIUS_MD)
        .bg(theme::COLOR_SURFACE)
        .shadow(resting_shadow(true))
        .text_size(theme::TEXT_LABEL)
        .line_height(theme::LEADING_LABEL)
        .child(
            div()
                .flex_none()
                .text_color(theme::COLOR_FAINT)
                .child(label),
        )
        .child(filter_value(value))
}

fn figure_row(figures: &[Shown]) -> Div {
    div()
        .flex_none()
        .flex()
        .items_end()
        .gap(theme::SPACING_8)
        .pt(theme::SPACING_1)
        .pb(theme::SPACING_5)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_wrap()
                .gap_x(theme::SPACING_12)
                .gap_y(theme::SPACING_2)
                .children(figures.iter().map(figure)),
        )
}

fn figure(shown: &Shown) -> Div {
    div()
        .flex_none()
        .flex()
        .flex_col()
        .gap(theme::SPACING_1)
        .child(
            div()
                .text_size(theme::TEXT_META)
                .line_height(theme::LEADING_LABEL)
                .text_color(theme::COLOR_FAINT)
                .child(shown.label.clone()),
        )
        .child(
            div()
                .whitespace_nowrap()
                .text_size(theme::TEXT_KEY)
                .line_height(theme::LEADING_KEY)
                .font_weight(shown.tone.weight())
                .text_color(shown.tone.colour())
                .child(shown.value.clone()),
        )
}
