//! The Accounts place: every account with its balance, and the form that
//! adds one.
//!
//! The list follows the "Account row" board in Paper, with the columns the
//! ledger can fill today: the account, its kind and currency on the second
//! line, and its balance. The board's Last import and Statement columns, and
//! its bank and last four digits, wait until the ledger records them, so no
//! column says the same thing on every row. Below the rows, one total per
//! currency: amounts in different currencies are never added together.
//!
//! "Add an account" opens the form in place, under the list, as on the
//! Accounts screen in Paper. Its rules live in [`form`]. ↵ in any of its
//! fields adds the account, and esc closes it.
//!
//! With no accounts the place shows the "nothing yet" empty state, whose one
//! button opens the form.
//!
//! The view loads on the background executor and keeps only a small view
//! model. It polls [`Ledger::revision`] and reloads when another process (or
//! this one) has written, so an account added anywhere shows up here.

pub mod form;

use std::time::Duration;

use gpui::{
    App, Context, Entity, FocusHandle, Focusable, IntoElement, KeyBinding, ScrollHandle,
    SharedString, Subscription, Task, Window, actions, div, prelude::*,
};
use stacktite_core::{AccountKind, Currency};
use stacktite_ledger::{AccountBalances, Ledger, Revision};

use crate::button::Button;
use crate::empty_state::EmptyState;
use crate::icon::Icon;
use crate::input::{TextInput, TextInputEvent};
use crate::money;
use crate::segmented::Segmented;
use crate::theme;

/// The key context the form's own keys live in.
pub const FORM_KEY_CONTEXT: &str = "AccountForm";

/// How often the view asks the ledger whether anything has changed. Asking
/// is cheap, and the view only reloads and redraws when it has.
const POLL: Duration = Duration::from_millis(500);

actions!(
    accounts,
    [
        /// Closes the "Add account" form without adding anything.
        CancelAccount,
    ]
);

/// Registers the form's keys: esc closes it. Call it once at start-up.
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([KeyBinding::new(
        "escape",
        CancelAccount,
        Some(FORM_KEY_CONTEXT),
    )]);
}

/// What an account kind is called in the app.
pub fn kind_name(kind: AccountKind) -> &'static str {
    match kind {
        AccountKind::Current => "Current account",
        AccountKind::Savings => "Savings account",
        AccountKind::CreditCard => "Credit card",
        AccountKind::Cash => "Cash",
    }
}

/// A kind's label in the form's segmented control, where space is short.
fn kind_label(kind: AccountKind) -> &'static str {
    match kind {
        AccountKind::Current => "Current",
        AccountKind::Savings => "Savings",
        AccountKind::CreditCard => "Credit card",
        AccountKind::Cash => "Cash",
    }
}

/// One account as the list shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Row {
    name: SharedString,
    /// The second line: kind, currency, and whether the balance has a
    /// starting point.
    detail: SharedString,
    balance: SharedString,
}

/// One currency's total under the list.
#[derive(Debug, Clone, PartialEq, Eq)]
struct TotalRow {
    label: SharedString,
    total: SharedString,
}

/// What the view shows, built from what the ledger returned.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Model {
    rows: Vec<Row>,
    totals: Vec<TotalRow>,
    /// The currency a new account's form starts with.
    starting_currency: Currency,
}

impl Model {
    fn new(balances: &AccountBalances) -> Self {
        let rows = balances
            .accounts
            .iter()
            .map(|entry| {
                let account = &entry.account;
                let mut detail = format!("{} · {}", kind_name(account.kind()), account.currency());
                if account.opening_balance().is_none() {
                    detail.push_str(" · no opening balance");
                }
                Row {
                    name: account.name().to_owned().into(),
                    detail: detail.into(),
                    balance: money::format(entry.balance).into(),
                }
            })
            .collect();
        let one_currency = balances.totals.len() == 1;
        let totals = balances
            .totals
            .iter()
            .map(|total| {
                let noun = if total.accounts == 1 {
                    "account"
                } else {
                    "accounts"
                };
                let label = if one_currency {
                    format!("{} {noun}", total.accounts)
                } else {
                    format!("{} {noun} in {}", total.accounts, total.total.currency())
                };
                TotalRow {
                    label: label.into(),
                    total: money::format(total.total).into(),
                }
            })
            .collect();
        Model {
            rows,
            totals,
            starting_currency: form::starting_currency(balances),
        }
    }
}

/// Where loading stands.
enum Load {
    /// Nothing has loaded yet. Reading takes milliseconds, so this draws
    /// nothing rather than flashing a message.
    Loading,
    Loaded(Model),
    /// The ledger couldn't be read. The message says why.
    Failed(SharedString),
}

/// The "Add account" form while it is open.
struct AccountForm {
    /// Tells this form apart from any opened before it, so a save's result
    /// only ever lands on the form that started it.
    id: u64,
    name: Entity<TextInput>,
    kind: AccountKind,
    currency: Entity<TextInput>,
    amount: Entity<TextInput>,
    date: Entity<TextInput>,
    errors: form::Errors,
    /// Why saving failed, when it isn't about one field.
    failure: Option<SharedString>,
    /// True while the account is being written.
    saving: bool,
    _subscriptions: Vec<Subscription>,
}

/// The Accounts place.
pub struct AccountsView {
    ledger: Ledger,
    load: Load,
    /// The revision the shown data was read at.
    revision: Option<Revision>,
    /// True while a load is running, so polls don't start a second.
    loading: bool,
    form: Option<AccountForm>,
    /// The id the next form opened gets.
    next_form_id: u64,
    /// Focus for "Add an account", in the list's actions or the empty state.
    add_focus: FocusHandle,
    kind_focus: FocusHandle,
    submit_focus: FocusHandle,
    cancel_focus: FocusHandle,
    /// The scroll position of the list and form, so an opened form can be
    /// brought into view.
    scroll: ScrollHandle,
    _poll: Task<()>,
}

impl AccountsView {
    pub fn new(ledger: Ledger, cx: &mut Context<Self>) -> Self {
        let poll = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(POLL).await;
                let Ok(ledger) = this.read_with(cx, |view, _| view.ledger.clone()) else {
                    break;
                };
                let revision = cx
                    .background_executor()
                    .spawn(async move { ledger.revision() })
                    .await;
                // A failed poll changes nothing; the next one tries again.
                let Ok(revision) = revision else { continue };
                let updated = this.update(cx, |view, cx| {
                    if view.revision != Some(revision) {
                        view.reload(cx);
                    }
                });
                if updated.is_err() {
                    break;
                }
            }
        });
        let mut view = AccountsView {
            ledger,
            load: Load::Loading,
            revision: None,
            loading: false,
            form: None,
            next_form_id: 0,
            add_focus: cx.focus_handle(),
            kind_focus: cx.focus_handle(),
            submit_focus: cx.focus_handle(),
            cancel_focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            _poll: poll,
        };
        view.reload(cx);
        view
    }

    /// Reads every account and its balance on the background executor, then
    /// shows them. Does nothing if a read is already running; the next poll
    /// catches anything it missed.
    fn reload(&mut self, cx: &mut Context<Self>) {
        if self.loading {
            return;
        }
        self.loading = true;
        let ledger = self.ledger.clone();
        cx.spawn(async move |this, cx| {
            let (before, result) = cx
                .background_executor()
                .spawn(async move { (ledger.revision().ok(), ledger.list_account_balances()) })
                .await;
            this.update(cx, |view, cx| {
                view.loading = false;
                match result {
                    Ok((revision, balances)) => {
                        view.revision = Some(revision);
                        view.load = Load::Loaded(Model::new(&balances));
                    }
                    Err(error) => {
                        // Polls try again once the data moves on from the
                        // revision that failed, not every time they look.
                        view.revision = before;
                        let message = SharedString::from(error.to_string());
                        if matches!(&view.load, Load::Failed(shown) if *shown == message) {
                            return;
                        }
                        view.load = Load::Failed(message);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn starting_currency(&self) -> Currency {
        match &self.load {
            Load::Loaded(model) => model.starting_currency,
            _ => Currency::new(form::FIRST_CURRENCY).expect("GBP is an ISO 4217 currency"),
        }
    }

    /// Opens the form, empty but for the currency, with focus on the name.
    fn open_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.form.is_some() {
            return;
        }
        let currency = self.starting_currency();
        let name = cx.new(|cx| TextInput::new(window, cx).with_placeholder("Joint saver"));
        let currency_input = cx.new(|cx| TextInput::new(window, cx).with_text(currency.code()));
        let amount = cx.new(|cx| {
            let input = TextInput::new(window, cx)
                .with_placeholder(form::amount_placeholder(Some(currency)))
                .align_right();
            match form::amount_prefix(currency.code()) {
                Some(prefix) => input.with_prefix(prefix),
                None => input,
            }
        });
        let date = cx.new(|cx| TextInput::new(window, cx).with_placeholder("DD/MM/YYYY"));

        let mut subscriptions = Vec::new();
        for input in [&name, &currency_input, &amount, &date] {
            subscriptions.push(cx.subscribe_in(input, window, Self::on_input_event));
        }
        let focus = name.focus_handle(cx);
        let id = self.next_form_id;
        self.next_form_id += 1;
        self.form = Some(AccountForm {
            id,
            name,
            kind: AccountKind::Current,
            currency: currency_input,
            amount,
            date,
            errors: form::Errors::default(),
            failure: None,
            saving: false,
            _subscriptions: subscriptions,
        });
        window.focus(&focus, cx);
        // The form opens under the list, which may run past the window.
        self.scroll.scroll_to_bottom();
        cx.notify();
    }

    /// Closes the form without adding anything, from Cancel or esc. While
    /// the account is being written the form stays, because the write can't
    /// be called back: closing would claim nothing was added.
    fn cancel_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.form.as_ref().is_some_and(|form| form.saving) {
            return;
        }
        self.close_form(window, cx);
    }

    /// Closes the form and puts focus back on "Add an account".
    fn close_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.form.take().is_some() {
            window.focus(&self.add_focus, cx);
            cx.notify();
        }
    }

    fn on_input_event(
        &mut self,
        input: &Entity<TextInput>,
        event: &TextInputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            TextInputEvent::Submitted => self.submit(window, cx),
            TextInputEvent::Changed => {
                let Some(form) = &self.form else { return };
                if *input == form.currency {
                    self.currency_changed(cx);
                }
                self.recheck(cx);
            }
            TextInputEvent::Blurred => {}
        }
    }

    /// Keeps the amount field's symbol and decimal places in step with the
    /// currency typed.
    fn currency_changed(&mut self, cx: &mut Context<Self>) {
        let Some(form) = &self.form else { return };
        let text = form.currency.read(cx).text().to_owned();
        let prefix = form::amount_prefix(&text).map(SharedString::from);
        let placeholder = form::amount_placeholder(form::currency_of(&text));
        form.amount.update(cx, |amount, cx| {
            amount.set_prefix(prefix, cx);
            amount.set_placeholder(placeholder, cx);
        });
    }

    /// While a field shows an error, checks it again as the user types, so
    /// the error goes as soon as the field is fixed. Fields without an error
    /// aren't judged until the form is submitted.
    fn recheck(&mut self, cx: &mut Context<Self>) {
        let Some(form) = &self.form else { return };
        if form.errors.is_empty() {
            return;
        }
        let fresh = match self.validate(cx) {
            Ok(_) => form::Errors::default(),
            Err(errors) => errors,
        };
        let Some(form) = &mut self.form else { return };
        form.errors = form.errors.recheck(fresh);
        self.show_errors(cx);
    }

    fn validate(&self, cx: &App) -> Result<stacktite_core::Account, form::Errors> {
        let form = self.form.as_ref().expect("the form is open");
        form::validate(form::Fields {
            name: form.name.read(cx).text(),
            kind: form.kind,
            currency: form.currency.read(cx).text(),
            amount: form.amount.read(cx).text(),
            date: form.date.read(cx).text(),
        })
    }

    /// Marks each field with an error invalid, and the rest valid.
    fn show_errors(&mut self, cx: &mut Context<Self>) {
        let Some(form) = &self.form else { return };
        for (input, error) in [
            (&form.name, &form.errors.name),
            (&form.currency, &form.errors.currency),
            (&form.amount, &form.errors.amount),
            (&form.date, &form.errors.date),
        ] {
            let invalid = error.is_some();
            input.update(cx, |input, cx| {
                if input.is_invalid() != invalid {
                    input.set_invalid(invalid, cx);
                }
            });
        }
        cx.notify();
    }

    /// Checks the form and, if it holds an account, adds it on the
    /// background executor. On success the form closes and the list reloads
    /// at once; on failure the form says why and nothing is added.
    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &self.form else { return };
        if form.saving {
            return;
        }
        let account = match self.validate(cx) {
            Ok(account) => account,
            Err(errors) => {
                let form = self.form.as_mut().expect("the form is open");
                let first_invalid = [
                    (errors.name.is_some(), &form.name),
                    (errors.currency.is_some(), &form.currency),
                    (errors.amount.is_some(), &form.amount),
                    (errors.date.is_some(), &form.date),
                ]
                .into_iter()
                .find_map(|(invalid, input)| invalid.then(|| input.focus_handle(cx)));
                form.errors = errors;
                form.failure = None;
                self.show_errors(cx);
                if let Some(focus) = first_invalid {
                    window.focus(&focus, cx);
                }
                return;
            }
        };
        let form = self.form.as_mut().expect("the form is open");
        let id = form.id;
        form.saving = true;
        form.failure = None;
        form.errors = form::Errors::default();
        self.show_errors(cx);

        let ledger = self.ledger.clone();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { ledger.create_account(&account) })
                .await;
            this.update_in(cx, |view, window, cx| {
                match result {
                    // Cancel waits for the write, so the form that started
                    // it is still open, unless the place was torn down.
                    Ok(_) => {
                        if view.form.as_ref().is_some_and(|form| form.id == id) {
                            view.close_form(window, cx);
                        }
                        view.reload(cx);
                    }
                    Err(error) => {
                        let Some(form) = view.form.as_mut().filter(|form| form.id == id) else {
                            return;
                        };
                        form.saving = false;
                        match form::duplicate_name_message(&error) {
                            Some(message) => {
                                form.errors.name = Some(message);
                                let focus = form.name.focus_handle(cx);
                                window.focus(&focus, cx);
                            }
                            None => {
                                form.failure = Some(
                                    format!(
                                        "Stacktite couldn\u{2019}t save the account, so nothing \
                                         was added: {error}."
                                    )
                                    .into(),
                                );
                            }
                        }
                        view.show_errors(cx);
                    }
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn set_kind(&mut self, kind: AccountKind, cx: &mut Context<Self>) {
        if let Some(form) = &mut self.form {
            form.kind = kind;
            cx.notify();
        }
    }
}

impl Render for AccountsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = match &self.load {
            Load::Loading => div().into_any_element(),
            Load::Failed(message) => failed(message.clone()).into_any_element(),
            Load::Loaded(model) if model.rows.is_empty() && self.form.is_none() => {
                let open = cx.listener(|view, _: &(), window, cx| view.open_form(window, cx));
                centred(
                    EmptyState::new(
                        Icon::Accounts,
                        "No accounts yet",
                        "Add one for each bank account, card or wallet you keep, then import \
                         its transactions from your bank\u{2019}s files.",
                    )
                    .action(
                        Button::primary("add-first-account", "Add an account", &self.add_focus)
                            .on_press(move |window, cx| open(&(), window, cx)),
                    ),
                )
                .into_any_element()
            }
            Load::Loaded(model) => {
                let below = match &self.form {
                    Some(form) => self.render_form(form, window, cx).into_any_element(),
                    None => {
                        let open =
                            cx.listener(|view, _: &(), window, cx| view.open_form(window, cx));
                        div()
                            .pt(theme::SPACING_5)
                            .flex()
                            .child(
                                Button::quiet("add-account", "Add an account", &self.add_focus)
                                    .icon(Icon::Plus)
                                    .on_press(move |window, cx| open(&(), window, cx)),
                            )
                            .into_any_element()
                    }
                };
                // Scrolling clips to the container on both sides, so it
                // reaches 4px past the content each side, room for the
                // focus rings and field glows that sit outside a control.
                div()
                    .id("accounts-content")
                    .track_scroll(&self.scroll)
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .mx(-theme::SPACING_1)
                    .px(theme::SPACING_1)
                    .pb(theme::SPACING_8)
                    .when(!model.rows.is_empty(), |content| content.child(list(model)))
                    .child(below)
                    .into_any_element()
            }
        };
        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .on_action(
                cx.listener(|view, _: &CancelAccount, window, cx| view.cancel_form(window, cx)),
            )
            .child(content)
    }
}

impl AccountsView {
    fn render_form(
        &self,
        form: &AccountForm,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let labels = AccountKind::ALL
            .iter()
            .map(|kind| SharedString::from(kind_label(*kind)))
            .collect();
        let selected = AccountKind::ALL
            .iter()
            .position(|kind| *kind == form.kind)
            .unwrap_or(0);
        let entity = cx.entity();
        let kind = Segmented::new(
            "account-kind",
            &self.kind_focus,
            labels,
            selected,
            move |index, _window, cx| {
                entity.update(cx, |view, cx| view.set_kind(AccountKind::ALL[index], cx));
            },
        );
        let submit = cx.listener(|view, _: &(), window, cx| view.submit(window, cx));
        let cancel = cx.listener(|view, _: &(), window, cx| view.cancel_form(window, cx));

        div()
            .key_context(FORM_KEY_CONTEXT)
            .pt(theme::SPACING_6)
            .w(theme::CONTAINER_FIELD)
            .flex()
            .flex_col()
            .gap(theme::SPACING_4)
            .child(
                div()
                    .text_size(theme::TEXT_TITLE)
                    .line_height(theme::LEADING_TITLE)
                    .font_weight(theme::FONT_WEIGHT_MEDIUM)
                    .child("New account"),
            )
            .child(field("Name", form.name.clone(), &form.errors.name))
            .child(labelled("Kind", div().flex().child(kind)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(theme::SPACING_1_5)
                    .child(label("Currency"))
                    .child(div().w(CURRENCY_FIELD).child(form.currency.clone()))
                    .children(form.errors.currency.clone().map(error_line)),
            )
            .child(opening_balance(form))
            .children(form.failure.clone().map(error_line))
            .child(
                div()
                    .pt(theme::SPACING_1)
                    .flex()
                    .gap(theme::SPACING_2)
                    .child(
                        Button::primary("add-account-submit", "Add account", &self.submit_focus)
                            .key("\u{21b5}")
                            .disabled(form.saving)
                            .on_press(move |window, cx| submit(&(), window, cx)),
                    )
                    .child(
                        Button::quiet("add-account-cancel", "Cancel", &self.cancel_focus)
                            .key("esc")
                            .disabled(form.saving)
                            .on_press(move |window, cx| cancel(&(), window, cx)),
                    ),
            )
    }
}

/// Width of the currency field: a three-letter code, from the short end of
/// the column widths.
const CURRENCY_FIELD: gpui::Pixels = theme::CONTAINER_COLUMN_FIGURE;
/// Width of the opening balance's date field.
const DATE_FIELD: gpui::Pixels = theme::CONTAINER_COLUMN_AMOUNT;

/// The opening balance: the amount and its day side by side, their errors
/// under both, then what the figure means.
fn opening_balance(form: &AccountForm) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .gap(theme::SPACING_1_5)
        .child(
            div()
                .flex()
                .gap(theme::SPACING_2)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(theme::SPACING_1_5)
                        .child(label("Opening balance"))
                        .child(form.amount.clone()),
                )
                .child(
                    div()
                        .w(DATE_FIELD)
                        .flex_none()
                        .flex()
                        .flex_col()
                        .gap(theme::SPACING_1_5)
                        .child(label("At the end of"))
                        .child(form.date.clone()),
                ),
        )
        .children(form.errors.amount.clone().map(error_line))
        .children(form.errors.date.clone().map(error_line))
        .child(help(
            "Optional. What the account held at the end of that day, from your statement. \
             Without it, the balance is the sum of its transactions.",
        ))
}

/// A field's label: muted 12, as on the Inputs board.
fn label(text: &'static str) -> impl IntoElement {
    div()
        .text_size(theme::TEXT_META)
        .line_height(theme::LEADING_LABEL)
        .text_color(theme::COLOR_MUTED)
        .child(text)
}

/// A line of help under a field, in muted 12.
fn help(text: &'static str) -> impl IntoElement {
    div()
        .text_size(theme::TEXT_META)
        .line_height(theme::LEADING_LABEL)
        .text_color(theme::COLOR_MUTED)
        .child(text)
}

/// A control with its label above it, 6px apart.
fn labelled(text: &'static str, control: impl IntoElement) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .gap(theme::SPACING_1_5)
        .child(label(text))
        .child(control)
}

/// A text field with its label above and its error, if any, below.
fn field(text: &'static str, input: Entity<TextInput>, error: &Option<String>) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .gap(theme::SPACING_1_5)
        .child(label(text))
        .child(input)
        .children(error.clone().map(error_line))
}

/// The error under a field: the broken icon and a sentence in broken 12,
/// so colour is never the only cue.
fn error_line(message: impl Into<SharedString>) -> impl IntoElement {
    div()
        .flex()
        .items_start()
        .gap(theme::SPACING_1_5)
        .text_size(theme::TEXT_META)
        .line_height(theme::LEADING_LABEL)
        .text_color(theme::COLOR_BROKEN)
        .child(
            div()
                .pt(theme::SPACING_0_5)
                .flex_none()
                .child(Icon::Error.render(theme::SPACING_3, theme::COLOR_BROKEN)),
        )
        .child(div().flex_1().min_w_0().child(message.into()))
}

/// `element` in the middle of the place, as the First run screen centres
/// its empty state: the bottom padding matches the title area, so it sits
/// in the middle of the window rather than of the space under the title.
fn centred(element: impl IntoElement) -> impl IntoElement {
    div()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .pb(theme::SPACING_TITLE_AREA)
        .child(element)
}

/// The place when the ledger can't be read: what went wrong, and that
/// nothing changed. It is an error, not an empty state.
fn failed(message: SharedString) -> impl IntoElement {
    centred(
        div()
            .w(theme::CONTAINER_FIELD * 2.)
            .child(error_line(format!(
                "Stacktite couldn\u{2019}t read your accounts: {message}. Nothing has changed. \
                 Stacktite tries again when your data changes."
            ))),
    )
}

/// The account list: column heads, one row per account, then the totals.
fn list(model: &Model) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .text_size(theme::TEXT_META)
        .line_height(theme::LEADING_LABEL)
        .child(
            div()
                .h(LIST_HEAD)
                .flex_none()
                .flex()
                .items_center()
                .gap(theme::SPACING_4)
                .px(theme::SPACING_4)
                .border_b_1()
                .border_color(theme::COLOR_HAIRLINE)
                .text_color(theme::COLOR_FAINT)
                .child(div().flex_1().min_w_0().child("Account"))
                .child(
                    div()
                        .w(theme::CONTAINER_COLUMN_AMOUNT)
                        .flex_none()
                        .text_right()
                        .child("Balance"),
                ),
        )
        .children(model.rows.iter().map(row))
        .children(model.totals.iter().map(total))
}

/// Height of the column heads, from the "Account row" board.
const LIST_HEAD: gpui::Pixels = gpui::px(28.);

/// One account: name over its detail, and its balance. 44px, with a soft
/// hairline under it. The board's hover fill and focus bar wait until a row
/// opens the account, so a row never looks clickable when it isn't.
fn row(row: &Row) -> impl IntoElement {
    div()
        .h(theme::SPACING_ROW_CHECKLIST)
        .flex_none()
        .flex()
        .items_center()
        .gap(theme::SPACING_4)
        .px(theme::SPACING_4)
        .border_b_1()
        .border_color(theme::COLOR_HAIRLINE_SOFT)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(theme::SPACING_0_5)
                .child(
                    div()
                        .text_size(theme::TEXT_LABEL)
                        .line_height(theme::LEADING_LABEL)
                        .font_weight(theme::FONT_WEIGHT_MEDIUM)
                        .text_color(theme::COLOR_INK)
                        .truncate()
                        .child(row.name.clone()),
                )
                .child(
                    div()
                        .text_size(theme::TEXT_META)
                        .line_height(theme::LEADING_LABEL)
                        .text_color(theme::COLOR_MUTED)
                        .truncate()
                        .child(row.detail.clone()),
                ),
        )
        .child(figure(row.balance.clone()))
}

/// One currency's total: how many accounts, and their balances added up.
fn total(total: &TotalRow) -> impl IntoElement {
    div()
        .h(theme::SPACING_ROW_CHECKLIST)
        .flex_none()
        .flex()
        .items_center()
        .gap(theme::SPACING_4)
        .px(theme::SPACING_4)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(theme::TEXT_LABEL)
                .line_height(theme::LEADING_LABEL)
                .text_color(theme::COLOR_MUTED)
                .child(total.label.clone()),
        )
        .child(figure(total.total.clone()))
}

/// A balance: medium 14/18 in ink, right-aligned in the amount column. It
/// may be wider than the column for a very large figure, so it never wraps.
fn figure(text: SharedString) -> impl IntoElement {
    div()
        .min_w(theme::CONTAINER_COLUMN_AMOUNT)
        .flex_none()
        .text_right()
        .whitespace_nowrap()
        .text_size(theme::TEXT_BODY)
        .line_height(theme::LEADING_BODY)
        .font_weight(theme::FONT_WEIGHT_MEDIUM)
        .text_color(theme::COLOR_INK)
        .child(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use stacktite_core::{Account, Date, Money, OpeningBalance};

    fn ledger_with(accounts: &[(&str, AccountKind, &str, Option<i64>)]) -> Ledger {
        let ledger = Ledger::open_in_memory().unwrap();
        for &(name, kind, code, opening) in accounts {
            let currency = Currency::new(code).unwrap();
            let opening = opening.map(|minor| OpeningBalance {
                amount: Money::from_minor(minor, currency),
                on: Date::new(2026, 11, 30).unwrap(),
            });
            ledger
                .create_account(&Account::new(name, kind, currency, opening).unwrap())
                .unwrap();
        }
        ledger
    }

    fn model(ledger: &Ledger) -> Model {
        Model::new(&ledger.list_account_balances().unwrap().1)
    }

    #[test]
    fn each_row_shows_the_name_kind_currency_and_balance() {
        let ledger = ledger_with(&[
            ("Everyday", AccountKind::Current, "GBP", Some(214_836)),
            ("Meridian", AccountKind::CreditCard, "GBP", Some(-120_462)),
        ]);
        let rows = model(&ledger).rows;
        assert_eq!(
            rows,
            [
                Row {
                    name: "Everyday".into(),
                    detail: "Current account · GBP".into(),
                    balance: "£2,148.36".into(),
                },
                Row {
                    name: "Meridian".into(),
                    detail: "Credit card · GBP".into(),
                    balance: "\u{2212}£1,204.62".into(),
                },
            ]
        );
    }

    #[test]
    fn a_row_says_when_the_balance_has_no_starting_point() {
        let ledger = ledger_with(&[("Wallet", AccountKind::Cash, "GBP", None)]);
        let rows = model(&ledger).rows;
        assert_eq!(rows[0].detail, "Cash · GBP · no opening balance");
        assert_eq!(rows[0].balance, "£0.00");
    }

    #[test]
    fn one_currency_has_one_total_without_naming_it() {
        let ledger = ledger_with(&[
            ("A", AccountKind::Current, "GBP", Some(200_000)),
            ("B", AccountKind::CreditCard, "GBP", Some(-50_000)),
        ]);
        assert_eq!(
            model(&ledger).totals,
            [TotalRow {
                label: "2 accounts".into(),
                total: "£1,500.00".into(),
            }]
        );
    }

    #[test]
    fn several_currencies_are_totalled_apart_and_named() {
        let ledger = ledger_with(&[
            ("A", AccountKind::Current, "GBP", Some(100)),
            ("B", AccountKind::Savings, "JPY", Some(5_000)),
            ("C", AccountKind::Savings, "KWD", Some(1_234)),
            ("D", AccountKind::Current, "GBP", Some(100)),
        ]);
        assert_eq!(
            model(&ledger).totals,
            [
                TotalRow {
                    label: "2 accounts in GBP".into(),
                    total: "£2.00".into(),
                },
                TotalRow {
                    label: "1 account in JPY".into(),
                    total: "¥5,000".into(),
                },
                TotalRow {
                    label: "1 account in KWD".into(),
                    total: "KWD 1.234".into(),
                },
            ]
        );
    }

    #[test]
    fn no_accounts_make_an_empty_model_that_starts_new_accounts_in_gbp() {
        let ledger = Ledger::open_in_memory().unwrap();
        let model = model(&ledger);
        assert!(model.rows.is_empty());
        assert!(model.totals.is_empty());
        assert_eq!(model.starting_currency.code(), "GBP");
    }

    #[test]
    fn every_kind_has_a_name_and_a_label() {
        for kind in AccountKind::ALL {
            assert!(!kind_name(kind).is_empty());
            assert!(!kind_label(kind).is_empty());
        }
    }
}
