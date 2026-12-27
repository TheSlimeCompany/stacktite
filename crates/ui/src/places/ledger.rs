pub mod editing;
mod empty;
mod register;
mod rows;
mod selection;

use std::ops::Range;

use gpui::{
    AnyElement, AnyView, AnyWindowHandle, Context, Entity, EventEmitter, FocusHandle, Pixels,
    ScrollStrategy, SharedString, Subscription, UniformListScrollHandle, Window, div, prelude::*,
    px, uniform_list,
};
use stacktite_core::{Date, Month, Transaction};
use stacktite_ledger::{
    AccountId, ChosenPeriod, Error as LedgerError, MAX_PAGE_SIZE, Period, TransactionFilter,
    TransactionId,
};

use super::accounts::edit::{EditAccount, EditAccountEvent};
use super::accounts::imports::{ImportsDialog, ImportsEvent};
use super::accounts::{AccountOpened, centred, error_line};
use super::{GoBack, Place, title_area};
use crate::button::{self, Button};
use crate::changes::Changes;
use crate::period::{AppPeriod, Shown};
use crate::period_picker::PeriodPicker;
use crate::theme;
use crate::watch::{Freshness, LedgerWatch};
use editing::Editing;
use register::{Figures, Register, Row};
use rows::{column_heads, stalled_row};
use selection::Selection;

const PAGE_SIZE: usize = MAX_PAGE_SIZE;

const FETCH_AHEAD: usize = 100;

pub(crate) const DATE_COLUMN: Pixels = px(88.);

pub(crate) const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

pub(crate) fn date_label(date: Date, this_year: u16) -> String {
    let month = MONTHS[usize::from(date.month() - 1)];
    if date.year() == this_year {
        format!("{} {month}", date.day())
    } else {
        format!("{} {month} {}", date.day(), date.year())
    }
}

pub(crate) fn description(transaction: &Transaction) -> SharedString {
    if transaction.payee.trim().is_empty() {
        transaction.memo.clone().unwrap_or_default().into()
    } else {
        transaction.payee.clone().into()
    }
}

pub(crate) fn current_year() -> u16 {
    current_month().year()
}

pub(crate) fn current_month() -> Month {
    stacktite_ledger::today().map_or(Month::MAX, Month::from)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Drill {
    pub account: AccountId,
    pub name: SharedString,
    pub from: Place,
}

impl Drill {
    pub fn from_account(opened: &AccountOpened, from: Place) -> Self {
        Drill {
            account: opened.account,
            name: opened.name.clone(),
            from,
        }
    }
}

enum Load {
    Loading,
    Loaded(Box<Register>),
    AccountGone,
    Failed(SharedString),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AccountDeleted(pub AccountId);

pub struct LedgerView {
    watch: Entity<LedgerWatch>,
    period: Entity<AppPeriod>,
    period_picker: Entity<PeriodPicker>,
    changes: Entity<Changes>,
    drill: Option<Drill>,
    wanted: Option<Shown>,
    load: Load,
    freshness: Freshness,
    generation: u64,
    fetching: bool,
    scroll: UniformListScrollHandle,
    selection: Selection<TransactionId>,
    editing: Option<Editing>,
    seeking: Option<TransactionId>,
    rows_focus: FocusHandle,
    window: AnyWindowHandle,
    import_focus: FocusHandle,
    back_focus: FocusHandle,
    imports_focus: FocusHandle,
    edit_focus: FocusHandle,
    accounts_focus: FocusHandle,
    dialog: Option<AnyView>,
    _subscriptions: [Subscription; 5],
}

impl EventEmitter<AccountDeleted> for LedgerView {}

impl LedgerView {
    pub fn new(
        watch: Entity<LedgerWatch>,
        period: Entity<AppPeriod>,
        period_picker: Entity<PeriodPicker>,
        changes: Entity<Changes>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::showing(None, watch, period, period_picker, changes, window, cx)
    }

    pub fn drilled(
        watch: Entity<LedgerWatch>,
        period: Entity<AppPeriod>,
        period_picker: Entity<PeriodPicker>,
        changes: Entity<Changes>,
        drill: Drill,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let drill = Some(drill);
        Self::showing(drill, watch, period, period_picker, changes, window, cx)
    }

    pub fn drill(&self) -> Option<&Drill> {
        self.drill.as_ref()
    }

    pub fn dialog(&self) -> Option<AnyView> {
        self.dialog.clone()
    }

    fn showing(
        drill: Option<Drill>,
        watch: Entity<LedgerWatch>,
        period: Entity<AppPeriod>,
        period_picker: Entity<PeriodPicker>,
        changes: Entity<Changes>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let rows_focus = cx.focus_handle();
        let subscriptions = [
            cx.observe(&watch, |view: &mut Self, watch, cx| {
                if view.wanted.is_some()
                    && let Some(latest) = watch.read(cx).revision()
                    && view.freshness.changed(latest)
                {
                    view.load(cx);
                }
            }),
            cx.observe(&period, |view: &mut Self, _, cx| view.follow_period(cx)),
            cx.observe(&changes, |_, _, cx| cx.notify()),
            cx.subscribe(&changes, |view: &mut Self, _, event, cx| {
                view.changed(event, cx)
            }),
            cx.on_focus(&rows_focus, window, |view, _, cx| view.rows_focused(cx)),
        ];
        let mut view = LedgerView {
            watch,
            period,
            period_picker,
            changes,
            drill,
            wanted: None,
            load: Load::Loading,
            freshness: Freshness::default(),
            generation: 0,
            fetching: false,
            scroll: UniformListScrollHandle::new(),
            selection: Selection::default(),
            editing: None,
            seeking: None,
            rows_focus,
            window: window.window_handle(),
            import_focus: cx.focus_handle(),
            back_focus: cx.focus_handle(),
            imports_focus: cx.focus_handle(),
            edit_focus: cx.focus_handle(),
            accounts_focus: cx.focus_handle(),
            dialog: None,
            _subscriptions: subscriptions,
        };
        view.follow_period(cx);
        view
    }

    fn follow_period(&mut self, cx: &mut Context<Self>) {
        let (shown, problem) = {
            let period = self.period.read(cx);
            (period.shown(), period.problem().cloned())
        };
        if let Some(problem) = problem {
            self.load = Load::Failed(problem);
            cx.notify();
        }
        if shown.is_some() && self.wanted != shown {
            self.wanted = shown;
            if self.freshness.start() {
                self.load(cx);
            }
        }
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let ledger = self.watch.read(cx).ledger().clone();
        let asked = self.wanted;
        let filter = TransactionFilter {
            account: self.drill.as_ref().map(|drill| drill.account),
            period: match asked {
                Some(Shown::Months(months)) => Some(Period::from(months)),
                Some(Shown::NoTransactions) | None => None,
            },
            ..TransactionFilter::everything()
        };
        let all_time = self.period.read(cx).is_all_time();
        let as_far_as = match &self.load {
            Load::Loaded(register)
                if register.filter == filter || (register.all_time && all_time) =>
            {
                register.rows.last().map(Row::position)
            }
            _ => None,
        };
        cx.spawn(async move |this, cx| {
            let (before, result) = cx
                .background_spawn(async move {
                    let before = ledger.revision().ok();
                    (
                        before,
                        Register::read(&ledger, filter, as_far_as, current_year())
                            .map(|register| register.for_all_time(all_time)),
                    )
                })
                .await;
            this.update(cx, |view, cx| {
                let (read_at, load) = match result {
                    Ok(register) => (Some(register.revision), Load::Loaded(Box::new(register))),
                    Err(LedgerError::UnknownAccount(_)) => (before, Load::AccountGone),
                    Err(error) => (before, Load::Failed(error.to_string().into())),
                };
                let again = view.freshness.loaded(read_at);
                if view.wanted != asked {
                    if again || view.freshness.start() {
                        view.load(cx);
                    }
                    return;
                }
                if view.should_show(&load) {
                    view.show(load, cx);
                }
                if again {
                    view.load(cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn should_show(&self, load: &Load) -> bool {
        match (&self.load, load) {
            (_, Load::Loaded(register)) => {
                let overtaken = !register.reads_as_far && self.shows_the_period_of(load);
                !register.is_ahead_of_the_period() && !overtaken
            }
            (Load::Failed(shown), Load::Failed(message)) => shown != message,
            (Load::AccountGone, Load::AccountGone) => false,
            _ => true,
        }
    }

    fn show(&mut self, load: Load, cx: &mut Context<Self>) {
        self.seeking = None;
        if !self.shows_the_period_of(&load) {
            self.scroll.scroll_to_item_strict(0, ScrollStrategy::Top);
            self.selection = Selection::default();
            self.drop_editor(cx);
        } else if let Load::Loaded(register) = &load
            && register.reads_as_far
        {
            self.keep_place(register);
        }
        self.load = load;
        self.generation += 1;
        self.follow_edited_row(cx);
        cx.notify();
    }

    fn shows_the_period_of(&self, load: &Load) -> bool {
        match (&self.load, load) {
            (Load::Loaded(shown), Load::Loaded(next)) => {
                shown.filter == next.filter || (shown.all_time && next.all_time)
            }
            _ => false,
        }
    }

    fn fetch_more(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.fetching {
            return;
        }
        let Load::Loaded(register) = &self.load else {
            return;
        };
        let Some(after) = register.next.filter(|_| register.wants_more()) else {
            return;
        };
        self.fetching = true;
        let generation = self.generation;
        let filter = register.filter.clone();
        let ledger = self.watch.read(cx).ledger().clone();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    ledger.list_transactions(&filter, Some(after), PAGE_SIZE)
                })
                .await;
            this.update_in(cx, |view, window, cx| {
                view.fetching = false;
                if view.generation != generation {
                    return;
                }
                let Load::Loaded(register) = &mut view.load else {
                    return;
                };
                match result {
                    Ok((read_at, page)) => {
                        if !register.append(read_at, &page.transactions, page.next)
                            && view.freshness.changed(read_at)
                        {
                            view.load(cx);
                        }
                    }
                    Err(error) => register.stalled = Some(error.to_string().into()),
                }
                cx.notify();
                view.keep_seeking(window, cx);
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn edit_account(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(drill), Load::Loaded(register)) = (&self.drill, &self.load) else {
            return;
        };
        let Some(account) = register.account.clone().filter(|_| self.dialog.is_none()) else {
            return;
        };
        let id = drill.account;
        let watch = self.watch.clone();
        let dialog = cx.new(|cx| EditAccount::new(id, account, watch, window, cx));
        cx.subscribe_in(&dialog, window, move |view, _dialog, event, window, cx| {
            view.dialog = None;
            match event {
                EditAccountEvent::Closed => window.focus(&view.edit_focus, cx),
                EditAccountEvent::Deleted => cx.emit(AccountDeleted(id)),
                EditAccountEvent::Gone => view.account_gone(window, cx),
            }
            cx.notify();
        })
        .detach();
        self.dialog = Some(dialog.into());
        cx.notify();
    }

    pub(crate) fn show_imports(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(account) = self.drill.as_ref().map(|drill| drill.account) else {
            return;
        };
        if self.dialog.is_some() || self.figures().is_none() {
            return;
        }
        let watch = self.watch.clone();
        let dialog = cx.new(|cx| ImportsDialog::new(account, watch, window, cx));
        cx.subscribe_in(&dialog, window, |view, _dialog, event, window, cx| {
            view.dialog = None;
            match event {
                ImportsEvent::Closed => window.focus(&view.imports_focus, cx),
                ImportsEvent::Gone => view.account_gone(window, cx),
            }
            cx.notify();
        })
        .detach();
        self.dialog = Some(dialog.into());
        cx.notify();
    }

    fn account_gone(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.load = Load::AccountGone;
        self.generation += 1;
        window.focus(&self.back_focus, cx);
    }

    fn rows(
        &mut self,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let focused = self.rows_focus.contains_focused(window, cx);
        let Load::Loaded(register) = &self.load else {
            return Vec::new();
        };
        let near_end = range.end + FETCH_AHEAD >= register.rows.len();
        let elements = range
            .map(|index| match register.rows.get(index) {
                Some(row) => self.render_row(row, focused, cx),
                None => {
                    stalled_row(register.stalled.clone().unwrap_or_default()).into_any_element()
                }
            })
            .collect();
        if near_end {
            self.fetch_more(window, cx);
        }
        elements
    }
}

impl Render for LedgerView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = match &self.load {
            Load::Loading => div().into_any_element(),
            Load::Failed(message) => failed(message.clone()).into_any_element(),
            Load::AccountGone => empty::account_gone(&self.accounts_focus).into_any_element(),
            Load::Loaded(register) if register.rows.is_empty() => {
                self.render_empty(register).into_any_element()
            }
            Load::Loaded(register) => {
                let count = register.rows.len() + usize::from(register.stalled.is_some());
                self.takes_keys(div(), cx)
                    .flex_1()
                    .min_h_0()
                    .mx(-theme::SPACING_8)
                    .flex()
                    .flex_col()
                    .border_t_1()
                    .border_color(theme::COLOR_HAIRLINE)
                    .child(column_heads())
                    .child(
                        uniform_list(
                            "ledger-rows",
                            count,
                            cx.processor(|view, range, window, cx| view.rows(range, window, cx)),
                        )
                        .track_scroll(&self.scroll)
                        .flex_1()
                        .min_h_0(),
                    )
                    .into_any_element()
            }
        };
        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .child(self.render_title())
            .children(
                self.figures()
                    .map(|figures| render_header(figures, self.render_actions(cx))),
            )
            .children(self.changes.read(cx).problem().map(|problem| {
                div()
                    .flex_none()
                    .pb(theme::SPACING_3)
                    .child(error_line(problem.clone()))
            }))
            .child(content)
    }
}

impl LedgerView {
    fn figures(&self) -> Option<&Figures> {
        match &self.load {
            Load::Loaded(register) => register.figures.as_ref(),
            _ => None,
        }
    }

    fn render_empty(&self, register: &Register) -> impl IntoElement + use<> {
        let in_an_account = self.drill.is_some();
        match register.months().filter(|_| register.outside_period) {
            Some(months) => {
                let period = self.period.clone();
                empty::nothing_in(months, in_an_account, &self.import_focus, move |_, cx| {
                    period.update(cx, |period, cx| period.choose(ChosenPeriod::AllTime, cx))
                })
                .into_any_element()
            }
            None => empty::no_transactions(in_an_account, &self.import_focus).into_any_element(),
        }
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

    fn render_title(&self) -> impl IntoElement {
        let Some(drill) = &self.drill else {
            return title_area()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(Place::Ledger.title()),
                )
                .children(self.render_selected())
                .child(self.period_picker.clone());
        };
        let figures = self.figures();
        let name = figures.map_or(&drill.name, |figures| &figures.name);
        title_area()
            .child(
                div()
                    .font_weight(theme::FONT_WEIGHT_REGULAR)
                    .flex_none()
                    .child(button::back(
                        "ledger-back",
                        drill.from.title(),
                        &self.back_focus,
                        |window, cx| window.dispatch_action(Box::new(GoBack), cx),
                    )),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(theme::SPACING_2_5)
                    .overflow_hidden()
                    .child(
                        div()
                            .flex_none()
                            .max_w_full()
                            .truncate()
                            .child(name.clone()),
                    )
                    .children(figures.map(|figures| {
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(theme::TEXT_LABEL)
                            .line_height(theme::LEADING_LABEL)
                            .font_weight(theme::FONT_WEIGHT_REGULAR)
                            .text_color(theme::COLOR_FAINT)
                            .child(figures.detail.clone())
                    })),
            )
            .children(self.render_selected())
            .child(self.period_picker.clone())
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
}

fn render_header(figures: &Figures, actions: impl IntoElement) -> impl IntoElement {
    div()
        .flex_none()
        .flex()
        .items_end()
        .gap(theme::SPACING_8)
        .pt(theme::SPACING_1)
        .pb(theme::SPACING_5)
        .child(render_figures(figures))
        .child(actions)
}

fn render_figures(figures: &Figures) -> impl IntoElement {
    let medium = theme::FONT_WEIGHT_MEDIUM;
    let regular = theme::FONT_WEIGHT_REGULAR;
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_wrap()
        .gap_x(theme::SPACING_12)
        .gap_y(theme::SPACING_2)
        .children(
            [
                ("Balance", &figures.balance, medium, theme::COLOR_INK),
                ("Money in", &figures.money_in, medium, theme::COLOR_INK),
                ("Money out", &figures.money_out, regular, theme::COLOR_INK),
                (
                    "Last import",
                    &figures.last_import,
                    regular,
                    theme::COLOR_INK_2,
                ),
            ]
            .map(|(label, value, weight, colour)| {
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
                            .child(label),
                    )
                    .child(
                        div()
                            .whitespace_nowrap()
                            .text_size(theme::TEXT_KEY)
                            .line_height(theme::LEADING_KEY)
                            .font_weight(weight)
                            .text_color(colour)
                            .child(value.clone()),
                    )
            }),
        )
}

pub(super) fn failed(message: SharedString) -> impl IntoElement {
    centred(
        div()
            .w(theme::CONTAINER_FIELD * 2.)
            .child(error_line(format!(
                "Stacktite couldn\u{2019}t read your transactions: {message}. Nothing has \
                 changed. Stacktite tries again when your data changes."
            ))),
    )
}

#[cfg(all(test, target_os = "linux"))]
mod editing_tests;

#[cfg(all(test, target_os = "linux"))]
mod period_tests;

#[cfg(test)]
mod tests {
    use stacktite_core::{Currency, Fingerprint, Money};

    use super::register::tests::date;
    #[cfg(target_os = "linux")]
    use super::register::tests::{import, ledger_with};
    use super::*;

    #[test]
    fn dates_this_year_read_day_and_month() {
        assert_eq!(date_label(date(2026, 12, 12), 2026), "12 Dec");
        assert_eq!(date_label(date(2026, 1, 5), 2026), "5 Jan");
    }

    #[test]
    fn dates_in_any_other_year_add_the_year() {
        assert_eq!(date_label(date(2025, 12, 12), 2026), "12 Dec 2025");
        assert_eq!(date_label(date(2027, 3, 1), 2026), "1 Mar 2027");
    }

    #[test]
    fn every_month_has_its_short_name() {
        let names: Vec<_> = (1..=12)
            .map(|month| date_label(date(2026, month, 1), 2026))
            .collect();
        assert_eq!(
            names,
            [
                "1 Jan", "1 Feb", "1 Mar", "1 Apr", "1 May", "1 Jun", "1 Jul", "1 Aug", "1 Sep",
                "1 Oct", "1 Nov", "1 Dec"
            ]
        );
    }

    #[test]
    fn a_transaction_without_a_payee_shows_its_memo() {
        let mut transaction = Transaction {
            posted: date(2026, 12, 1),
            amount: Money::from_minor(-500, Currency::new("GBP").unwrap()),
            payee: " ".to_owned(),
            memo: Some("CARD PAYMENT 1234".to_owned()),
            fingerprint: Fingerprint::from_text("x".to_owned()),
            bank_transaction_id: None,
        };
        assert_eq!(description(&transaction), "CARD PAYMENT 1234");
        transaction.memo = None;
        assert_eq!(description(&transaction), "");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn an_undo_updates_the_account_behind_the_imports_dialog_and_closing_it_returns_to_its_button()
    {
        use gpui::{AsyncApp, WindowHandle, WindowOptions};

        async fn until(
            window: &WindowHandle<LedgerView>,
            cx: &mut AsyncApp,
            reached: impl Fn(&LedgerView) -> bool,
        ) {
            for _ in 0..300 {
                AnyWindowHandle::from(*window)
                    .update(cx, |_, window, cx| window.draw(cx).clear(cx))
                    .unwrap();
                if window.update(cx, |view, _, _| reached(view)).unwrap() {
                    return;
                }
                let wait = std::time::Duration::from_millis(10);
                cx.background_executor().timer(wait).await;
            }
            panic!("the view never got there");
        }

        gpui_platform::headless().run(|cx| {
            cx.spawn(async move |cx| {
                let ledger = ledger_with(3);
                let (_, accounts) = ledger.list_accounts().unwrap();
                let account = accounts[0].id;
                let more = [(date(2026, 12, 24), -500, "Bakery"); 4];
                import(&ledger, account, "GBP", &more);
                ledger.choose_period(ChosenPeriod::AllTime).unwrap();
                let drill = Drill {
                    account,
                    name: "Everyday".into(),
                    from: Place::Accounts,
                };
                let watch = cx.new(|cx| LedgerWatch::new(ledger.clone(), cx));
                let shown = watch.clone();
                let opening = cx.update(|cx| {
                    cx.open_window(WindowOptions::default(), |window, cx| {
                        let period = cx.new(|cx| AppPeriod::new(shown.clone(), cx));
                        let picker = cx.new(|cx| PeriodPicker::new(period.clone(), window, cx));
                        let changes = cx.new(|_| Changes::new(shown.clone()));
                        cx.new(|cx| {
                            LedgerView::drilled(shown, period, picker, changes, drill, window, cx)
                        })
                    })
                });
                let window = opening.await.unwrap();
                let rows = |view: &LedgerView| match &view.load {
                    Load::Loaded(register) => register.rows.len(),
                    _ => 0,
                };
                until(&window, cx, |view| rows(view) == 4).await;
                window
                    .update(cx, |view, window, cx| view.show_imports(window, cx))
                    .unwrap();
                let dialog = window
                    .update(cx, |view, _, _| view.dialog().unwrap())
                    .unwrap();
                let dialog = dialog.downcast::<ImportsDialog>().unwrap();

                let newest = ledger.list_imports(account).unwrap().1.imports.remove(0);
                let undo = watch.update(cx, |watch, cx| {
                    watch.write(
                        move |ledger| ledger.undo_import(newest.id, &newest.undo),
                        cx,
                    )
                });
                undo.await.unwrap();
                until(&window, cx, |view| rows(view) == 3).await;

                dialog.update(cx, |_, cx| cx.emit(ImportsEvent::Closed));
                until(&window, cx, |view| view.dialog.is_none()).await;
                let focused = window
                    .update(cx, |view, window, _| view.imports_focus.is_focused(window))
                    .unwrap();
                assert!(focused);
                cx.update(|cx| cx.quit());
            })
            .detach();
        });
    }
}
