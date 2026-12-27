use std::collections::HashMap;
use std::ops::Range;
use std::time::{SystemTime, UNIX_EPOCH};

use gpui::{
    AnyElement, AnyView, Context, Entity, EventEmitter, FocusHandle, Pixels, SharedString,
    Subscription, UniformListScrollHandle, Window, div, prelude::*, px, uniform_list,
};
use stacktite_core::{Account, Date, Transaction};
use stacktite_ledger::{
    AccountFigures, AccountId, Error as LedgerError, Ledger, MAX_PAGE_SIZE, Revision,
    StoredTransaction, TransactionCursor, TransactionFilter,
};

use super::accounts::edit::{EditAccount, EditAccountEvent};
use super::accounts::imports::{ImportsDialog, ImportsEvent};
use super::accounts::{self, AccountOpened, centred, error_line};
use super::{GoBack, Place, title_area};
use crate::button::{self, Button};
use crate::empty_state::EmptyState;
use crate::icon::Icon;
use crate::money;
use crate::theme;
use crate::watch::{Freshness, LedgerWatch};

const PAGE_SIZE: usize = MAX_PAGE_SIZE;

const FETCH_AHEAD: usize = 100;

pub(crate) const DATE_COLUMN: Pixels = px(88.);

const SORT_ICON: Pixels = px(10.);

const ACCOUNTS_KEY: &str = if cfg!(target_os = "macos") {
    "\u{2318}4"
} else {
    "Ctrl 4"
};

pub(crate) const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

#[derive(Debug, Clone, PartialEq, Eq)]
struct Row {
    date: SharedString,
    description: SharedString,
    account: SharedString,
    amount: SharedString,
    money_in: bool,
}

impl Row {
    fn new(
        stored: &StoredTransaction,
        accounts: &HashMap<AccountId, SharedString>,
        this_year: u16,
    ) -> Self {
        let transaction = &stored.transaction;
        Row {
            date: date_label(transaction.posted, this_year).into(),
            description: description(transaction),
            account: accounts.get(&stored.account).cloned().unwrap_or_default(),
            amount: money::format(transaction.amount).into(),
            money_in: transaction.amount.minor() > 0,
        }
    }
}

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
    let days = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs() / 86_400);
    year_of_day(days)
}

fn year_of_day(days: u64) -> u16 {
    let days = days + 719_468;
    let era = days / 146_097;
    let day_of_era = days % 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_from_march = (5 * day_of_year + 2) / 153;
    let year = era * 400 + year_of_era + u64::from(month_from_march >= 10);
    u16::try_from(year).unwrap_or(u16::MAX)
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

#[derive(Debug, Clone, PartialEq, Eq)]
struct Figures {
    name: SharedString,
    detail: SharedString,
    balance: SharedString,
    money_in: SharedString,
    money_out: SharedString,
    last_import: SharedString,
}

impl Figures {
    fn new(figures: &AccountFigures, this_year: u16) -> Self {
        let account = &figures.account.account;
        Figures {
            name: account.name().to_owned().into(),
            detail: accounts::detail(account),
            balance: money::format_figure(figures.account.balance).into(),
            money_in: money::format_figure(figures.money_in).into(),
            money_out: money::format_figure_unsigned(figures.money_out).into(),
            last_import: figures
                .last_import
                .map_or("Never".into(), |on| date_label(on, this_year).into()),
        }
    }
}

#[derive(Debug)]
struct Register {
    filter: TransactionFilter,
    account: Option<Account>,
    figures: Option<Figures>,
    revision: Revision,
    rows: Vec<Row>,
    next: Option<TransactionCursor>,
    accounts: HashMap<AccountId, SharedString>,
    this_year: u16,
    stalled: Option<SharedString>,
    stale: bool,
}

impl Register {
    fn read(
        ledger: &Ledger,
        filter: TransactionFilter,
        at_least: usize,
        this_year: u16,
    ) -> stacktite_ledger::Result<Self> {
        let (revision, first) = ledger.list_transactions(&filter, None, PAGE_SIZE)?;
        let mut transactions = first.transactions;
        let mut next = first.next;
        while let Some(after) = next
            && transactions.len() < at_least
        {
            let (read_at, page) = ledger.list_transactions(&filter, Some(after), PAGE_SIZE)?;
            if read_at != revision {
                break;
            }
            transactions.extend(page.transactions);
            next = page.next;
        }
        let (account, figures) = match filter.account {
            Some(account) => {
                let (_, figures) = ledger.account_figures(account, None)?;
                let shown = Figures::new(&figures, this_year);
                (Some(figures.account.account), Some(shown))
            }
            None => (None, None),
        };
        let (_, accounts) = ledger.list_accounts()?;
        let accounts: HashMap<_, _> = accounts
            .into_iter()
            .map(|stored| {
                (
                    stored.id,
                    SharedString::from(stored.account.name().to_owned()),
                )
            })
            .collect();
        let rows = transactions
            .iter()
            .map(|stored| Row::new(stored, &accounts, this_year))
            .collect();
        Ok(Register {
            filter,
            account,
            figures,
            revision,
            rows,
            next,
            accounts,
            this_year,
            stalled: None,
            stale: false,
        })
    }

    fn wants_more(&self) -> bool {
        self.next.is_some() && self.stalled.is_none() && !self.stale
    }

    fn append(
        &mut self,
        read_at: Revision,
        transactions: &[StoredTransaction],
        next: Option<TransactionCursor>,
    ) -> bool {
        if read_at != self.revision {
            self.stale = true;
            return false;
        }
        self.rows.extend(
            transactions
                .iter()
                .map(|stored| Row::new(stored, &self.accounts, self.this_year)),
        );
        self.next = next;
        true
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
    drill: Option<Drill>,
    load: Load,
    freshness: Freshness,
    generation: u64,
    fetching: bool,
    scroll: UniformListScrollHandle,
    import_focus: FocusHandle,
    back_focus: FocusHandle,
    imports_focus: FocusHandle,
    edit_focus: FocusHandle,
    accounts_focus: FocusHandle,
    dialog: Option<AnyView>,
    _watch: Subscription,
}

impl EventEmitter<AccountDeleted> for LedgerView {}

impl LedgerView {
    pub fn new(watch: Entity<LedgerWatch>, cx: &mut Context<Self>) -> Self {
        Self::showing(None, watch, cx)
    }

    pub fn drilled(watch: Entity<LedgerWatch>, drill: Drill, cx: &mut Context<Self>) -> Self {
        Self::showing(Some(drill), watch, cx)
    }

    pub fn drill(&self) -> Option<&Drill> {
        self.drill.as_ref()
    }

    pub fn dialog(&self) -> Option<AnyView> {
        self.dialog.clone()
    }

    fn showing(drill: Option<Drill>, watch: Entity<LedgerWatch>, cx: &mut Context<Self>) -> Self {
        let subscription = cx.observe(&watch, |view: &mut Self, watch, cx| {
            if let Some(latest) = watch.read(cx).revision()
                && view.freshness.changed(latest)
            {
                view.load(cx);
            }
        });
        let mut view = LedgerView {
            watch,
            drill,
            load: Load::Loading,
            freshness: Freshness::default(),
            generation: 0,
            fetching: false,
            scroll: UniformListScrollHandle::new(),
            import_focus: cx.focus_handle(),
            back_focus: cx.focus_handle(),
            imports_focus: cx.focus_handle(),
            edit_focus: cx.focus_handle(),
            accounts_focus: cx.focus_handle(),
            dialog: None,
            _watch: subscription,
        };
        if view.freshness.start() {
            view.load(cx);
        }
        view
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let ledger = self.watch.read(cx).ledger().clone();
        let filter = match &self.drill {
            Some(drill) => TransactionFilter::account(drill.account),
            None => TransactionFilter::everything(),
        };
        let at_least = match &self.load {
            Load::Loaded(register) => register.rows.len().max(PAGE_SIZE),
            _ => PAGE_SIZE,
        };
        cx.spawn(async move |this, cx| {
            let (before, result) = cx
                .background_spawn(async move {
                    let before = ledger.revision().ok();
                    (
                        before,
                        Register::read(&ledger, filter, at_least, current_year()),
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
                let unchanged = match (&view.load, &load) {
                    (Load::Failed(shown), Load::Failed(message)) => shown == message,
                    (Load::AccountGone, Load::AccountGone) => true,
                    _ => false,
                };
                if !unchanged {
                    view.load = load;
                    view.generation += 1;
                    cx.notify();
                }
                if again {
                    view.load(cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn fetch_more(&mut self, cx: &mut Context<Self>) {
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
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    ledger.list_transactions(&filter, Some(after), PAGE_SIZE)
                })
                .await;
            this.update(cx, |view, cx| {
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

    fn rows(&mut self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Load::Loaded(register) = &self.load else {
            return Vec::new();
        };
        let near_end = range.end + FETCH_AHEAD >= register.rows.len();
        let elements = range
            .map(|index| match register.rows.get(index) {
                Some(row) => ledger_row(row).into_any_element(),
                None => {
                    stalled_row(register.stalled.clone().unwrap_or_default()).into_any_element()
                }
            })
            .collect();
        if near_end {
            self.fetch_more(cx);
        }
        elements
    }
}

impl Render for LedgerView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = match &self.load {
            Load::Loading => div().into_any_element(),
            Load::Failed(message) => failed(message.clone()).into_any_element(),
            Load::AccountGone => centred(
                EmptyState::new(
                    Icon::Accounts,
                    "This account has been deleted",
                    "It was deleted somewhere else, with its transactions and imports.",
                )
                .action(
                    Button::primary("open-accounts", "Open Accounts", &self.accounts_focus)
                        .key(ACCOUNTS_KEY)
                        .on_press(|window, cx| {
                            window.dispatch_action(Place::Accounts.open_action(), cx)
                        }),
                ),
            )
            .into_any_element(),
            Load::Loaded(register) if register.rows.is_empty() => centred(
                EmptyState::new(
                    Icon::Import,
                    "No transactions yet",
                    if self.drill.is_some() {
                        "Import a CSV export from your bank into this account. The file is read \
                         here and never leaves this computer."
                    } else {
                        "Import a CSV export from your bank. The file is read here and never \
                         leaves this computer."
                    },
                )
                .action(crate::import_button(
                    "import-into-ledger",
                    &self.import_focus,
                )),
            )
            .into_any_element(),
            Load::Loaded(register) => {
                let count = register.rows.len() + usize::from(register.stalled.is_some());
                div()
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
                            cx.processor(|view, range, _window, cx| view.rows(range, cx)),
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
            return title_area().child(Place::Ledger.title());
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
                    .child(div().min_w_0().truncate().child(name.clone()))
                    .children(figures.map(|figures| {
                        div()
                            .flex_none()
                            .whitespace_nowrap()
                            .text_size(theme::TEXT_LABEL)
                            .line_height(theme::LEADING_LABEL)
                            .font_weight(theme::FONT_WEIGHT_REGULAR)
                            .text_color(theme::COLOR_FAINT)
                            .child(figures.detail.clone())
                    })),
            )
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

fn frame() -> gpui::Div {
    div()
        .w_full()
        .h(theme::SPACING_ROW)
        .flex_none()
        .flex()
        .items_center()
        .gap(theme::SPACING_4)
        .px(theme::SPACING_8)
        .border_b_1()
}

fn select_slot() -> impl IntoElement {
    div().w(theme::SPACING_4).flex_none()
}

fn column_heads() -> impl IntoElement {
    frame()
        .border_color(theme::COLOR_HAIRLINE)
        .text_size(theme::TEXT_META)
        .line_height(theme::LEADING_LABEL)
        .text_color(theme::COLOR_FAINT)
        .child(select_slot())
        .child(
            div()
                .w(DATE_COLUMN)
                .flex_none()
                .flex()
                .items_center()
                .gap(theme::SPACING_1)
                .text_color(theme::COLOR_INK_2)
                .child("Date")
                .child(Icon::SortDown.render(SORT_ICON, theme::COLOR_INK_2)),
        )
        .child(div().flex_1().min_w_0().child("Description"))
        .child(
            div()
                .w(theme::CONTAINER_COLUMN_ACCOUNT)
                .flex_none()
                .child("Account"),
        )
        .child(
            div()
                .w(theme::CONTAINER_COLUMN_AMOUNT)
                .flex_none()
                .text_right()
                .child("Amount"),
        )
}

fn ledger_row(row: &Row) -> impl IntoElement {
    let weight = if row.money_in {
        theme::FONT_WEIGHT_MEDIUM
    } else {
        theme::FONT_WEIGHT_REGULAR
    };
    frame()
        .border_color(theme::COLOR_HAIRLINE_SOFT)
        .text_size(theme::TEXT_LABEL)
        .line_height(theme::LEADING_LABEL)
        .child(select_slot())
        .child(
            div()
                .w(DATE_COLUMN)
                .flex_none()
                .text_color(theme::COLOR_MUTED)
                .child(row.date.clone()),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(theme::COLOR_INK)
                .child(row.description.clone()),
        )
        .child(
            div()
                .w(theme::CONTAINER_COLUMN_ACCOUNT)
                .flex_none()
                .truncate()
                .text_color(theme::COLOR_MUTED)
                .child(row.account.clone()),
        )
        .child(
            div()
                .min_w(theme::CONTAINER_COLUMN_AMOUNT)
                .flex_none()
                .text_right()
                .whitespace_nowrap()
                .font_family(theme::FONT_MONO)
                .font_weight(weight)
                .text_color(theme::COLOR_INK)
                .child(row.amount.clone()),
        )
}

fn stalled_row(message: SharedString) -> impl IntoElement {
    frame()
        .border_color(theme::COLOR_HAIRLINE_SOFT)
        .child(select_slot())
        .child(div().flex_1().min_w_0().child(error_line(format!(
            "Stacktite couldn\u{2019}t read more transactions: {message}. Stacktite tries \
             again when your data changes."
        ))))
}

#[cfg(test)]
mod tests {
    use stacktite_core::{
        Account, AccountKind, Currency, Fingerprint, Money, Statement, StatementAccount,
        StatementLine,
    };
    use stacktite_ledger::ImportTarget;

    use super::*;

    fn date(year: u16, month: u8, day: u8) -> Date {
        Date::new(year, month, day).unwrap()
    }

    fn account(ledger: &Ledger, name: &str, code: &str) -> AccountId {
        let currency = Currency::new(code).unwrap();
        ledger
            .create_account(&Account::new(name, AccountKind::Current, currency, None).unwrap())
            .unwrap()
    }

    fn import(ledger: &Ledger, account: AccountId, code: &str, lines: &[(Date, i64, &str)]) {
        let currency = Currency::new(code).unwrap();
        let lines: Vec<_> = lines
            .iter()
            .map(|&(posted, minor, payee)| StatementLine {
                posted,
                amount: Money::from_minor(minor, currency),
                payee: payee.to_owned(),
                memo: None,
                bank_transaction_id: None,
            })
            .collect();
        let prints = (0..lines.len())
            .map(|index| Fingerprint::from_text(format!("synthetic|{code}|{index}")))
            .collect();
        let statement = Statement::new(StatementAccount::default(), lines, prints).unwrap();
        let preview = ledger
            .preview_import(ImportTarget::Account(account), statement, "synthetic.csv")
            .unwrap();
        ledger.commit_import(&preview).unwrap();
    }

    fn ledger_with(count: usize) -> Ledger {
        let ledger = Ledger::open_in_memory().unwrap();
        let everyday = account(&ledger, "Everyday", "GBP");
        let lines: Vec<_> = (0..count)
            .map(|n| {
                let n = u32::try_from(n).unwrap();
                let year = u16::try_from(2026 - n / 336).unwrap();
                let month = u8::try_from(n / 28 % 12 + 1).unwrap();
                let day = u8::try_from(n % 28 + 1).unwrap();
                (date(year, month, day), -100, "Corner Shop")
            })
            .collect();
        import(&ledger, everyday, "GBP", &lines);
        ledger
    }

    fn read(
        ledger: &Ledger,
        at_least: usize,
        this_year: u16,
    ) -> stacktite_ledger::Result<Register> {
        Register::read(ledger, TransactionFilter::everything(), at_least, this_year)
    }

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
    fn the_year_comes_from_days_since_the_epoch() {
        assert_eq!(year_of_day(0), 1970);
        assert_eq!(year_of_day(364), 1970);
        assert_eq!(year_of_day(365), 1971);
        assert_eq!(year_of_day(11_016), 2000);
        assert_eq!(year_of_day(11_322), 2000);
        assert_eq!(year_of_day(11_323), 2001);
        assert_eq!(year_of_day(20_453), 2025);
        assert_eq!(year_of_day(20_454), 2026);
        assert_eq!(year_of_day(20_818), 2026);
        assert_eq!(year_of_day(20_819), 2027);
    }

    #[test]
    fn rows_show_the_date_payee_account_and_canonical_amount() {
        let ledger = Ledger::open_in_memory().unwrap();
        let everyday = account(&ledger, "Everyday", "GBP");
        let tokyo = account(&ledger, "Tokyo saver", "JPY");
        let kuwait = account(&ledger, "Kuwait current", "KWD");
        import(
            &ledger,
            everyday,
            "GBP",
            &[
                (date(2026, 11, 29), -6_140, "GREENWAY SUPERMARKET 112"),
                (date(2026, 11, 30), 284_000, "NORTHGATE DESIGN LTD SALARY"),
                (date(2026, 12, 1), 0, "Fee waived"),
            ],
        );
        import(
            &ledger,
            tokyo,
            "JPY",
            &[(date(2025, 12, 31), -1_000, "Konbini")],
        );
        import(
            &ledger,
            kuwait,
            "KWD",
            &[(date(2026, 12, 2), 1_234, "Refund")],
        );

        let register = read(&ledger, PAGE_SIZE, 2026).unwrap();
        let row = |date: &str, description: &str, account: &str, amount: &str, money_in| Row {
            date: date.to_owned().into(),
            description: description.to_owned().into(),
            account: account.to_owned().into(),
            amount: amount.to_owned().into(),
            money_in,
        };
        assert_eq!(
            register.rows,
            [
                row("2 Dec", "Refund", "Kuwait current", "KWD 1.234", true),
                row("1 Dec", "Fee waived", "Everyday", "£0.00", false),
                row(
                    "30 Nov",
                    "NORTHGATE DESIGN LTD SALARY",
                    "Everyday",
                    "£2,840.00",
                    true
                ),
                row(
                    "29 Nov",
                    "GREENWAY SUPERMARKET 112",
                    "Everyday",
                    "\u{2212}£61.40",
                    false
                ),
                row(
                    "31 Dec 2025",
                    "Konbini",
                    "Tokyo saver",
                    "\u{2212}¥1,000",
                    false
                ),
            ]
        );
        assert_eq!(register.next, None);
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

    #[test]
    fn an_empty_ledger_has_no_rows_and_nothing_more_to_read() {
        let ledger = Ledger::open_in_memory().unwrap();
        let register = read(&ledger, PAGE_SIZE, 2026).unwrap();
        assert!(register.rows.is_empty());
        assert!(!register.wants_more());
    }

    #[test]
    fn the_first_read_takes_one_page_and_leaves_the_rest_for_scrolling() {
        let ledger = ledger_with(PAGE_SIZE + 10);
        let register = read(&ledger, PAGE_SIZE, 2026).unwrap();
        assert_eq!(register.rows.len(), PAGE_SIZE);
        assert!(register.wants_more());
    }

    #[test]
    fn a_reload_reads_as_many_rows_as_were_shown() {
        let ledger = ledger_with(2 * PAGE_SIZE + 10);
        let register = read(&ledger, PAGE_SIZE + 1, 2026).unwrap();
        assert_eq!(register.rows.len(), 2 * PAGE_SIZE);
        let register = read(&ledger, 3 * PAGE_SIZE, 2026).unwrap();
        assert_eq!(register.rows.len(), 2 * PAGE_SIZE + 10);
        assert!(!register.wants_more());
    }

    #[test]
    fn following_pages_reads_every_transaction_once_newest_first() {
        let ledger = ledger_with(2 * PAGE_SIZE + 10);
        let mut register = read(&ledger, PAGE_SIZE, 2026).unwrap();
        while register.wants_more() {
            let (read_at, page) = ledger
                .list_transactions(&register.filter, register.next, PAGE_SIZE)
                .unwrap();
            assert!(register.append(read_at, &page.transactions, page.next));
        }
        assert_eq!(register.rows.len(), 2 * PAGE_SIZE + 10);
        let everything = read(&ledger, usize::MAX, 2026).unwrap();
        assert_eq!(register.rows, everything.rows);
    }

    #[test]
    fn a_page_from_a_later_revision_is_dropped_and_asks_for_a_reload() {
        let ledger = ledger_with(PAGE_SIZE + 10);
        let mut register = read(&ledger, PAGE_SIZE, 2026).unwrap();
        account(&ledger, "Joint saver", "GBP");
        let (read_at, page) = ledger
            .list_transactions(&register.filter, register.next, PAGE_SIZE)
            .unwrap();
        assert!(!register.append(read_at, &page.transactions, page.next));
        assert_eq!(register.rows.len(), PAGE_SIZE);
        assert!(!register.wants_more());
    }

    #[test]
    fn a_failed_page_stops_further_reads() {
        let ledger = ledger_with(PAGE_SIZE + 10);
        let mut register = read(&ledger, PAGE_SIZE, 2026).unwrap();
        register.stalled = Some("disk I/O error".into());
        assert!(!register.wants_more());
    }

    fn read_account(ledger: &Ledger, account: AccountId) -> Register {
        Register::read(ledger, TransactionFilter::account(account), PAGE_SIZE, 2026).unwrap()
    }

    #[test]
    fn a_filtered_ledger_pages_through_only_its_own_account() {
        let ledger = ledger_with(PAGE_SIZE + 10);
        let saver = account(&ledger, "Saver", "EUR");
        let lines: Vec<_> = (0..PAGE_SIZE + 3)
            .map(|n| {
                let day = u8::try_from(n % 28 + 1).unwrap();
                (date(2026, 6, day), 200, "Interest")
            })
            .collect();
        import(&ledger, saver, "EUR", &lines);

        let mut register = read_account(&ledger, saver);
        assert_eq!(register.rows.len(), PAGE_SIZE);
        while register.wants_more() {
            let (read_at, page) = ledger
                .list_transactions(&register.filter, register.next, PAGE_SIZE)
                .unwrap();
            assert!(register.append(read_at, &page.transactions, page.next));
        }
        assert_eq!(register.rows.len(), PAGE_SIZE + 3);
        assert!(register.rows.iter().all(|row| row.account == "Saver"));
    }

    #[test]
    fn a_filtered_ledger_has_its_accounts_figures() {
        let ledger = Ledger::open_in_memory().unwrap();
        let kuwait = account(&ledger, "Kuwait current", "KWD");
        import(
            &ledger,
            kuwait,
            "KWD",
            &[
                (date(2026, 11, 29), -1_826_400, "Rent"),
                (date(2026, 11, 30), 600_000, "Refund"),
            ],
        );
        let mut figures = read_account(&ledger, kuwait).figures.unwrap();
        assert_ne!(figures.last_import, "Never");
        figures.last_import = "11 Dec".into();
        assert_eq!(
            figures,
            Figures {
                name: "Kuwait current".into(),
                detail: "Current account · KWD · no opening balance".into(),
                balance: "\u{2212}KWD 1,226.400".into(),
                money_in: "KWD 600.000".into(),
                money_out: "KWD 1,826.400".into(),
                last_import: "11 Dec".into(),
            }
        );
    }

    #[test]
    fn an_account_with_nothing_imported_has_zero_figures_and_no_rows() {
        let ledger = ledger_with(3);
        let tokyo = account(&ledger, "Tokyo saver", "JPY");
        let register = read_account(&ledger, tokyo);
        assert!(register.rows.is_empty());
        let figures = register.figures.unwrap();
        assert_eq!(figures.balance, "¥0");
        assert_eq!(figures.money_in, "¥0");
        assert_eq!(figures.money_out, "¥0");
        assert_eq!(figures.last_import, "Never");
    }

    #[test]
    fn a_filtered_ledger_holds_the_account_its_edit_form_starts_from() {
        let ledger = ledger_with(3);
        let tokyo = account(&ledger, "Tokyo saver", "JPY");
        let register = read_account(&ledger, tokyo);
        let (_, details) = ledger.account_details(tokyo).unwrap();
        assert_eq!(register.account, Some(details.account));
    }

    #[test]
    fn a_ledger_filtered_by_a_deleted_account_says_the_account_is_unknown() {
        let ledger = ledger_with(3);
        let tokyo = account(&ledger, "Tokyo saver", "JPY");
        let (_, details) = ledger.account_details(tokyo).unwrap();
        ledger.delete_account(tokyo, &details.contents).unwrap();
        let read = Register::read(&ledger, TransactionFilter::account(tokyo), PAGE_SIZE, 2026);
        assert!(matches!(read, Err(LedgerError::UnknownAccount(id)) if id == tokyo));
    }

    #[test]
    fn the_accounts_key_is_the_accounts_places_digit() {
        assert!(ACCOUNTS_KEY.ends_with(&Place::Accounts.digit().to_string()));
    }

    #[test]
    fn the_unfiltered_ledger_has_no_figures() {
        let register = read(&ledger_with(3), PAGE_SIZE, 2026).unwrap();
        assert_eq!(register.figures, None);
        assert_eq!(register.account, None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn an_undo_updates_the_account_behind_the_imports_dialog_and_closing_it_returns_to_its_button()
    {
        use gpui::{AnyWindowHandle, AsyncApp, WindowHandle, WindowOptions};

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
                let drill = Drill {
                    account,
                    name: "Everyday".into(),
                    from: Place::Accounts,
                };
                let watch = cx.new(|cx| LedgerWatch::new(ledger.clone(), cx));
                let shown = watch.clone();
                let opening = cx.update(|cx| {
                    cx.open_window(WindowOptions::default(), |_, cx| {
                        cx.new(|cx| LedgerView::drilled(shown, drill, cx))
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
