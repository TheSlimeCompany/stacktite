pub mod edit;
pub mod form;
pub mod imports;

use std::collections::HashMap;

use gpui::{
    App, BoxShadow, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement, KeyBinding,
    Pixels, Rgba, ScrollHandle, SharedString, Subscription, Window, actions, div, point,
    prelude::*, px,
};
use stacktite_core::{Account, AccountKind, Currency};
use stacktite_ledger::{AccountBalances, AccountId};

use crate::button::Button;
use crate::empty_state::EmptyState;
use crate::focus;
use crate::icon::Icon;
use crate::input::{TextInput, TextInputEvent};
use crate::money;
use crate::segmented::Segmented;
use crate::theme;
use crate::watch::{Freshness, LedgerWatch};

pub const FORM_KEY_CONTEXT: &str = "AccountForm";

pub const LIST_KEY_CONTEXT: &str = "AccountList";

actions!(
    accounts,
    [
        CancelAccount,
        FocusRowAbove,
        FocusRowBelow,
        OpenFocusedAccount,
    ]
);

pub fn bind_keys(cx: &mut App) {
    let list = Some(LIST_KEY_CONTEXT);
    cx.bind_keys([
        KeyBinding::new("escape", CancelAccount, Some(FORM_KEY_CONTEXT)),
        KeyBinding::new("up", FocusRowAbove, list),
        KeyBinding::new("down", FocusRowBelow, list),
        KeyBinding::new("enter", OpenFocusedAccount, list),
        KeyBinding::new("space", OpenFocusedAccount, list),
    ]);
    imports::bind_keys(cx);
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountOpened {
    pub account: AccountId,
    pub name: SharedString,
}

pub fn kind_name(kind: AccountKind) -> &'static str {
    match kind {
        AccountKind::Current => "Current account",
        AccountKind::Savings => "Savings account",
        AccountKind::CreditCard => "Credit card",
        AccountKind::Cash => "Cash",
    }
}

pub(crate) fn kind_label(kind: AccountKind) -> &'static str {
    match kind {
        AccountKind::Current => "Current",
        AccountKind::Savings => "Savings",
        AccountKind::CreditCard => "Credit card",
        AccountKind::Cash => "Cash",
    }
}

pub(super) fn detail(account: &Account) -> SharedString {
    let mut detail = format!("{} · {}", kind_name(account.kind()), account.currency());
    if account.opening_balance().is_none() {
        detail.push_str(" · no opening balance");
    }
    detail.into()
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Row {
    id: AccountId,
    name: SharedString,
    detail: SharedString,
    balance: SharedString,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct TotalRow {
    label: SharedString,
    total: SharedString,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Model {
    rows: Vec<Row>,
    totals: Vec<TotalRow>,
    starting_currency: Currency,
}

impl Model {
    fn new(balances: &AccountBalances) -> Self {
        let rows = balances
            .accounts
            .iter()
            .map(|entry| Row {
                id: entry.id,
                name: entry.account.name().to_owned().into(),
                detail: detail(&entry.account),
                balance: money::format_figure(entry.balance).into(),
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
                    total: money::format_figure(total.total).into(),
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

enum Load {
    Loading,
    Loaded(Model),
    Failed(SharedString),
}

struct AccountForm {
    id: u64,
    name: Entity<TextInput>,
    kind: AccountKind,
    currency: Entity<TextInput>,
    amount: Entity<TextInput>,
    date: Entity<TextInput>,
    errors: form::Errors,
    failure: Option<SharedString>,
    saving: bool,
    _subscriptions: Vec<Subscription>,
}

pub struct AccountsView {
    watch: Entity<LedgerWatch>,
    load: Load,
    freshness: Freshness,
    form: Option<AccountForm>,
    next_form_id: u64,
    row_focus: HashMap<AccountId, FocusHandle>,
    add_focus: FocusHandle,
    kind_focus: FocusHandle,
    submit_focus: FocusHandle,
    cancel_focus: FocusHandle,
    scroll: ScrollHandle,
    _watch: Subscription,
}

impl EventEmitter<AccountOpened> for AccountsView {}

impl AccountsView {
    pub fn new(watch: Entity<LedgerWatch>, cx: &mut Context<Self>) -> Self {
        let subscription = cx.observe(&watch, |view: &mut Self, watch, cx| {
            if let Some(latest) = watch.read(cx).revision()
                && view.freshness.changed(latest)
            {
                view.load(cx);
            }
        });
        let mut view = AccountsView {
            watch,
            load: Load::Loading,
            freshness: Freshness::default(),
            form: None,
            next_form_id: 0,
            row_focus: HashMap::new(),
            add_focus: cx.focus_handle(),
            kind_focus: cx.focus_handle(),
            submit_focus: cx.focus_handle(),
            cancel_focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            _watch: subscription,
        };
        if view.freshness.start() {
            view.load(cx);
        }
        view
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let ledger = self.watch.read(cx).ledger().clone();
        cx.spawn(async move |this, cx| {
            let (before, result) = cx
                .background_spawn(async move {
                    (ledger.revision().ok(), ledger.list_account_balances())
                })
                .await;
            this.update(cx, |view, cx| {
                let (read_at, load) = match result {
                    Ok((revision, balances)) => {
                        let model = Model::new(&balances);
                        for row in &model.rows {
                            view.row_focus
                                .entry(row.id)
                                .or_insert_with(|| cx.focus_handle());
                        }
                        (Some(revision), Load::Loaded(model))
                    }
                    Err(error) => (before, Load::Failed(error.to_string().into())),
                };
                let again = view.freshness.loaded(read_at);
                let same_failure = matches!(
                    (&view.load, &load),
                    (Load::Failed(shown), Load::Failed(message)) if shown == message
                );
                if !same_failure {
                    view.load = load;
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

    fn rows(&self) -> &[Row] {
        match &self.load {
            Load::Loaded(model) => &model.rows,
            _ => &[],
        }
    }

    pub fn focus_account(
        &mut self,
        account: AccountId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(index) = self.rows().iter().position(|row| row.id == account) {
            self.focus_row(index, window, cx);
        }
    }

    pub fn focus_beside(
        &mut self,
        deleted: AccountId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let rows = self.rows();
        let was_at = rows.iter().position(|row| row.id == deleted);
        match row_beside(was_at, rows.len()) {
            Some(index) => self.focus_row(index, window, cx),
            None => window.focus(&self.add_focus, cx),
        }
    }

    fn focused_row(&self, window: &Window) -> Option<usize> {
        self.rows().iter().position(|row| {
            self.row_focus
                .get(&row.id)
                .is_some_and(|handle| handle.is_focused(window))
        })
    }

    fn focus_row(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(handle) = self
            .rows()
            .get(index)
            .and_then(|row| self.row_focus.get(&row.id))
        else {
            return;
        };
        window.focus(handle, cx);
        let top = LIST_HEAD + theme::SPACING_ROW_CHECKLIST * index as f32;
        let mut offset = self.scroll.offset();
        offset.y = offset_showing(
            offset.y,
            top,
            top + theme::SPACING_ROW_CHECKLIST,
            self.scroll.bounds().size.height,
        );
        self.scroll.set_offset(offset);
        cx.notify();
    }

    fn step_row(&mut self, down: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(focused) = self.focused_row(window) {
            let next = next_row(focused, down, self.rows().len());
            self.focus_row(next, window, cx);
        }
    }

    fn open_row(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(row) = self.rows().get(index) {
            let opened = AccountOpened {
                account: row.id,
                name: row.name.clone(),
            };
            cx.emit(opened);
        }
    }

    fn starting_currency(&self) -> Currency {
        match &self.load {
            Load::Loaded(model) => model.starting_currency,
            _ => Currency::new(form::FIRST_CURRENCY).expect("GBP is an ISO 4217 currency"),
        }
    }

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
        self.scroll.scroll_to_bottom();
        cx.notify();
    }

    fn cancel_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.form.as_ref().is_some_and(|form| form.saving) {
            return;
        }
        self.close_form(window, cx);
    }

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

    fn show_errors(&mut self, cx: &mut Context<Self>) {
        let Some(form) = &self.form else { return };
        mark_invalid(
            [
                (&form.name, &form.errors.name),
                (&form.currency, &form.errors.currency),
                (&form.amount, &form.errors.amount),
                (&form.date, &form.errors.date),
            ],
            cx,
        );
        cx.notify();
    }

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

        let write = self.watch.update(cx, |watch, cx| {
            watch.write(move |ledger| ledger.create_account(&account), cx)
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = write.await;
            this.update_in(cx, |view, window, cx| match result {
                Ok(_) => {
                    if view.form.as_ref().is_some_and(|form| form.id == id) {
                        view.close_form(window, cx);
                    }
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
                div()
                    .id("accounts-content")
                    .track_scroll(&self.scroll)
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .mx(-theme::SPACING_1)
                    .px(theme::SPACING_1)
                    .pb(theme::SPACING_8)
                    .when(!model.rows.is_empty(), |content| {
                        content.child(self.render_list(model, window, cx))
                    })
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
        let entity = cx.entity();
        let kind = kind_control(
            "account-kind",
            &self.kind_focus,
            form.kind,
            move |kind, cx| entity.update(cx, |view, cx| view.set_kind(kind, cx)),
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
            .child(opening_balance(
                &form.amount,
                &form.date,
                &form.errors,
                "Optional. What the account held at the end of that day, from your statement. \
                 Without it, the balance is the sum of its transactions.",
            ))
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

const CURRENCY_FIELD: Pixels = theme::CONTAINER_COLUMN_FIGURE;
const DATE_FIELD: Pixels = theme::CONTAINER_COLUMN_AMOUNT;

fn kind_control(
    id: &'static str,
    focus: &FocusHandle,
    kind: AccountKind,
    on_select: impl Fn(AccountKind, &mut App) + 'static,
) -> impl IntoElement {
    let labels = AccountKind::ALL
        .iter()
        .map(|kind| SharedString::from(kind_label(*kind)))
        .collect();
    let selected = AccountKind::ALL
        .iter()
        .position(|each| *each == kind)
        .unwrap_or(0);
    Segmented::new(id, focus, labels, selected, move |index, _window, cx| {
        on_select(AccountKind::ALL[index], cx)
    })
}

fn opening_balance(
    amount: &Entity<TextInput>,
    date: &Entity<TextInput>,
    errors: &form::Errors,
    about: &'static str,
) -> impl IntoElement {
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
                        .child(amount.clone()),
                )
                .child(
                    div()
                        .w(DATE_FIELD)
                        .flex_none()
                        .flex()
                        .flex_col()
                        .gap(theme::SPACING_1_5)
                        .child(label("At the end of"))
                        .child(date.clone()),
                ),
        )
        .children(errors.amount.clone().map(error_line))
        .children(errors.date.clone().map(error_line))
        .child(help(about))
}

pub(crate) fn label(text: &'static str) -> impl IntoElement {
    div()
        .text_size(theme::TEXT_META)
        .line_height(theme::LEADING_LABEL)
        .text_color(theme::COLOR_MUTED)
        .child(text)
}

pub(crate) fn help(text: impl Into<SharedString>) -> impl IntoElement {
    div()
        .text_size(theme::TEXT_META)
        .line_height(theme::LEADING_LABEL)
        .text_color(theme::COLOR_MUTED)
        .child(text.into())
}

pub(crate) fn labelled(text: &'static str, control: impl IntoElement) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .gap(theme::SPACING_1_5)
        .child(label(text))
        .child(control)
}

pub(crate) fn field(
    text: &'static str,
    input: Entity<TextInput>,
    error: &Option<String>,
) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .gap(theme::SPACING_1_5)
        .child(label(text))
        .child(input)
        .children(error.clone().map(error_line))
}

pub(crate) fn mark_invalid<const N: usize>(
    fields: [(&Entity<TextInput>, &Option<String>); N],
    cx: &mut App,
) {
    for (input, error) in fields {
        let invalid = error.is_some();
        input.update(cx, |input, cx| {
            if input.is_invalid() != invalid {
                input.set_invalid(invalid, cx);
            }
        });
    }
}

pub(crate) fn error_line(message: impl Into<SharedString>) -> impl IntoElement {
    status_line(message, theme::COLOR_BROKEN)
}

fn status_line(message: impl Into<SharedString>, colour: Rgba) -> impl IntoElement {
    icon_line(Icon::Error, message, colour)
}

pub(crate) fn icon_line(
    icon: Icon,
    message: impl Into<SharedString>,
    colour: Rgba,
) -> impl IntoElement {
    div()
        .flex()
        .items_start()
        .gap(theme::SPACING_1_5)
        .text_size(theme::TEXT_META)
        .line_height(theme::LEADING_LABEL)
        .text_color(colour)
        .child(
            div()
                .pt(theme::SPACING_0_5)
                .flex_none()
                .child(icon.render(theme::SPACING_3, colour)),
        )
        .child(div().flex_1().min_w_0().child(message.into()))
}

pub(crate) fn centred(element: impl IntoElement) -> impl IntoElement {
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

fn next_row(focused: usize, down: bool, rows: usize) -> usize {
    if down {
        (focused + 1).min(rows.saturating_sub(1))
    } else {
        focused.saturating_sub(1)
    }
}

fn row_beside(deleted: Option<usize>, rows: usize) -> Option<usize> {
    match deleted {
        Some(index) if index + 1 < rows => Some(index + 1),
        Some(index) => index.checked_sub(1),
        None => (rows > 0).then_some(0),
    }
}

fn offset_showing(offset: Pixels, top: Pixels, bottom: Pixels, viewport: Pixels) -> Pixels {
    if viewport <= px(0.) {
        offset
    } else if top + offset < px(0.) {
        -top
    } else if bottom + offset > viewport {
        viewport - bottom
    } else {
        offset
    }
}

impl AccountsView {
    fn render_list(
        &self,
        model: &Model,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let tab_stop = self.focused_row(window).unwrap_or(0);
        let rows: Vec<_> = model
            .rows
            .iter()
            .enumerate()
            .filter_map(|(index, row)| {
                let handle = focus::tab_stop(self.row_focus.get(&row.id)?, index == tab_stop);
                Some(
                    account_row(row, handle)
                        .on_click(cx.listener(move |view, _, _, cx| view.open_row(index, cx))),
                )
            })
            .collect();
        let rows = div()
            .key_context(LIST_KEY_CONTEXT)
            .on_action(
                cx.listener(|view, _: &FocusRowAbove, window, cx| view.step_row(false, window, cx)),
            )
            .on_action(
                cx.listener(|view, _: &FocusRowBelow, window, cx| view.step_row(true, window, cx)),
            )
            .on_action(cx.listener(|view, _: &OpenFocusedAccount, window, cx| {
                if let Some(index) = view.focused_row(window) {
                    view.open_row(index, cx);
                }
            }))
            .flex()
            .flex_col()
            .children(rows);
        div()
            .flex()
            .flex_col()
            .text_size(theme::TEXT_META)
            .line_height(theme::LEADING_LABEL)
            .child(list_head())
            .child(rows)
            .children(model.totals.iter().map(total))
    }
}

fn list_head() -> impl IntoElement {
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
        )
}

const LIST_HEAD: Pixels = px(28.);

const ACCENT_BAR: Pixels = px(2.);

fn accent_bar() -> BoxShadow {
    BoxShadow {
        color: theme::COLOR_ACCENT.into(),
        offset: point(ACCENT_BAR, px(0.)),
        blur_radius: px(0.),
        spread_radius: px(0.),
        inset: true,
    }
}

fn account_row(row: &Row, focus: &FocusHandle) -> gpui::Stateful<gpui::Div> {
    div()
        .id(SharedString::from(format!("account-{}", row.id)))
        .track_focus(focus)
        .cursor_pointer()
        .hover(|style| style.bg(theme::COLOR_SURFACE))
        .active(|style| style.bg(theme::COLOR_SURFACE_HOVER))
        .focus_visible(|style| {
            style
                .bg(theme::COLOR_SURFACE_HOVER)
                .shadow(vec![accent_bar()])
        })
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
    use stacktite_ledger::Ledger;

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
        let (_, balances) = ledger.list_account_balances().unwrap();
        assert_eq!(
            rows,
            [
                Row {
                    id: balances.accounts[0].id,
                    name: "Everyday".into(),
                    detail: "Current account · GBP".into(),
                    balance: "£2,148.36".into(),
                },
                Row {
                    id: balances.accounts[1].id,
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
    fn a_total_too_large_to_hold_says_so_and_the_rows_keep_their_balances() {
        let ledger = ledger_with(&[
            ("A", AccountKind::Current, "JPY", Some(i64::MAX)),
            ("B", AccountKind::Current, "JPY", Some(1)),
        ]);
        let model = model(&ledger);
        assert_eq!(model.totals[0].total, "Too large");
        assert_eq!(model.rows[0].balance, "¥9,223,372,036,854,775,807");
        assert_eq!(model.rows[1].balance, "¥1");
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

    #[test]
    fn arrows_move_one_account_and_stop_at_the_ends() {
        assert_eq!(next_row(0, true, 3), 1);
        assert_eq!(next_row(2, true, 3), 2);
        assert_eq!(next_row(2, false, 3), 1);
        assert_eq!(next_row(0, false, 3), 0);
    }

    #[test]
    fn deleting_an_account_moves_to_the_next_one_or_the_one_above_it() {
        assert_eq!(row_beside(Some(0), 3), Some(1));
        assert_eq!(row_beside(Some(1), 3), Some(2));
        assert_eq!(row_beside(Some(2), 3), Some(1));
        assert_eq!(row_beside(Some(0), 1), None);
        assert_eq!(row_beside(None, 2), Some(0));
        assert_eq!(row_beside(None, 0), None);
    }

    #[test]
    fn a_focused_row_off_screen_scrolls_just_into_view() {
        let shown = |offset: f32, top: f32| {
            f32::from(offset_showing(px(offset), px(top), px(top + 44.), px(200.)))
        };
        assert_eq!(shown(0., 28.), 0.);
        assert_eq!(shown(0., 204.), -48.);
        assert_eq!(shown(-100., 28.), -28.);
        assert_eq!(shown(-100., 116.), -100.);
    }

    #[test]
    fn a_list_not_laid_out_yet_keeps_its_scroll() {
        assert_eq!(offset_showing(px(-10.), px(28.), px(72.), px(0.)), px(-10.));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_bracket_typed_in_a_text_field_is_text_and_leaves_the_period_alone() {
        use crate::synthetic::{account, import_on};

        let ledger = stacktite_ledger::Ledger::open_in_memory().unwrap();
        let everyday = account(&ledger, "Everyday");
        import_on(&ledger, everyday, &["2026-01-05", "2026-12-05"]);
        crate::tests::in_a_window_over(ledger, async |open, cx| {
            open.press("ctrl-4", cx);
            let (accounts, period) = open.shell.read_with(cx, |shell, _| {
                (shell.accounts.clone(), shell.period.clone())
            });
            for _ in 0..300 {
                let loaded = accounts.read_with(cx, |view, _| !view.rows().is_empty())
                    && period.read_with(cx, |period, _| period.months().is_some());
                if loaded {
                    break;
                }
                let wait = std::time::Duration::from_millis(10);
                cx.background_executor().timer(wait).await;
            }
            let before = period.read_with(cx, |period, _| period.shown());
            assert!(before.is_some());
            open.window
                .update(cx, |_, window, cx| {
                    accounts.update(cx, |view, cx| view.open_form(window, cx))
                })
                .unwrap();
            open.draw(cx);
            for key in ["a", "[", "]", "["] {
                open.press(key, cx);
            }
            accounts.read_with(cx, |view, cx| {
                let form = view.form.as_ref().unwrap();
                assert_eq!(form.name.read(cx).text(), "a[][");
            });
            assert_eq!(period.read_with(cx, |period, _| period.shown()), before);

            open.press("escape", cx);
            open.press("[", cx);
            assert_ne!(period.read_with(cx, |period, _| period.shown()), before);
        });
    }
}
