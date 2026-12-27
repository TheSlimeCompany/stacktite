use gpui::{
    App, Context, Entity, FocusHandle, HighlightStyle, IntoElement, Pixels, SharedString,
    StyledText, Subscription, Window, div, prelude::*, px, rgba,
};
use stacktite_core::{CsvDelimiter, Currency};

use crate::button::Button;
use crate::input::TextInput;
use crate::places::accounts::{error_line, form};
use crate::places::ledger::DATE_COLUMN;
use crate::select::{Select, SelectEvent, SelectOption};
use crate::theme;

use super::columns::{self, Draft, Origin, Role, SampleLine};
use super::model::Target;
use super::{Choice, File, ImportSheet, PROCEED_KEY, footer, labelled};

const COLUMN_ROW: Pixels = px(40.);
const COLUMN_NAME: Pixels = px(140.);
const COLUMN_NUMBER: Pixels = px(16.);
const ROLE_MENU: Pixels = px(168.);
const UNDER_VALUES: Pixels = px(188.);
const HINT_ROW: Pixels = px(36.);
const PENDING_FIELD: Pixels = px(104.);
const SKIP_FIELD: Pixels = px(88.);
const DELIMITER_MENU: Pixels = px(112.);
const DATE_ORDER_MENU: Pixels = px(156.);
const DECIMAL_MENU: Pixels = px(140.);
const MONEY_OUT_MENU: Pixels = px(148.);
const SAMPLE_LINE: Pixels = theme::CONTAINER_COLUMN_DATE;
const SAMPLE_DATE: Pixels = DATE_COLUMN;

pub(super) struct ColumnsStep {
    pub(super) draft: Draft,
    pub(super) origin: Origin,
    pub(super) detected: CsvDelimiter,
    pub(super) read: Option<columns::Read>,
    failure: Option<SharedString>,
    readings: u64,
    pub(super) skip: Entity<TextInput>,
    skip_invalid: bool,
    pub(super) pending: Entity<TextInput>,
    pub(super) delimiter: Entity<Select>,
    pub(super) date_order: Entity<Select>,
    pub(super) decimal: Entity<Select>,
    pub(super) money_out: Entity<Select>,
    pub(super) roles: Vec<Entity<Select>>,
    pub(super) preview_focus: FocusHandle,
}

impl ColumnsStep {
    pub(super) fn new(window: &mut Window, cx: &mut Context<ImportSheet>) -> Self {
        let draft = Draft::new(CsvDelimiter::Comma);
        let skip =
            cx.new(|cx| TextInput::new(window, cx).with_text(&draft.header_rows.to_string()));
        let pending = cx.new(|cx| {
            TextInput::new(window, cx)
                .compact()
                .with_text(&draft.pending_value)
        });
        let format_select = |min_width: Pixels,
                             options: Vec<SelectOption>,
                             chosen: usize,
                             window: &mut Window,
                             cx: &mut Context<ImportSheet>| {
            cx.new(|cx| {
                let mut select = Select::new("", window, cx)
                    .with_min_width(min_width)
                    .regular();
                select.set_options(options, Some(chosen), cx);
                select
            })
        };
        let delimiter = format_select(
            DELIMITER_MENU,
            CsvDelimiter::ALL
                .iter()
                .map(|d| SelectOption::new(columns::delimiter_label(*d)))
                .collect(),
            index_of(&CsvDelimiter::ALL, draft.delimiter),
            window,
            cx,
        );
        let date_order = format_select(
            DATE_ORDER_MENU,
            columns::DATE_ORDERS
                .iter()
                .map(|order| SelectOption::new(columns::date_order_label(*order)))
                .collect(),
            index_of(&columns::DATE_ORDERS, draft.date_order),
            window,
            cx,
        );
        let decimal = format_select(
            DECIMAL_MENU,
            columns::DECIMALS
                .iter()
                .map(|(_, label, example)| SelectOption::new(*label).detail(*example))
                .collect(),
            columns::DECIMALS
                .iter()
                .position(|(value, ..)| *value == draft.decimal_separator)
                .unwrap_or(0),
            window,
            cx,
        );
        let money_out = format_select(
            MONEY_OUT_MENU,
            columns::MONEY_OUT
                .iter()
                .map(|(_, label, example)| SelectOption::new(*label).detail(*example))
                .collect(),
            columns::MONEY_OUT
                .iter()
                .position(|(value, ..)| *value == draft.money_out)
                .unwrap_or(0),
            window,
            cx,
        );

        ColumnsStep {
            draft,
            origin: Origin::Fresh,
            detected: CsvDelimiter::Comma,
            read: None,
            failure: None,
            readings: 0,
            skip,
            skip_invalid: false,
            pending,
            delimiter,
            date_order,
            decimal,
            money_out,
            roles: Vec::new(),
            preview_focus: cx.focus_handle(),
        }
    }

    pub(super) fn subscriptions(
        &self,
        window: &mut Window,
        cx: &mut Context<ImportSheet>,
    ) -> [Subscription; 4] {
        [
            cx.subscribe_in(
                &self.delimiter,
                window,
                |sheet, _, event: &SelectEvent, window, cx| {
                    let SelectEvent::Chosen(index) = *event;
                    if let Some(delimiter) = CsvDelimiter::ALL.get(index) {
                        sheet.change_draft(|draft| draft.delimiter = *delimiter, window, cx);
                    }
                },
            ),
            cx.subscribe_in(
                &self.date_order,
                window,
                |sheet, _, event: &SelectEvent, window, cx| {
                    let SelectEvent::Chosen(index) = *event;
                    if let Some(order) = columns::DATE_ORDERS.get(index) {
                        sheet.change_draft(|draft| draft.date_order = *order, window, cx);
                    }
                },
            ),
            cx.subscribe_in(
                &self.decimal,
                window,
                |sheet, _, event: &SelectEvent, window, cx| {
                    let SelectEvent::Chosen(index) = *event;
                    if let Some((decimal, ..)) = columns::DECIMALS.get(index) {
                        sheet.change_draft(|draft| draft.decimal_separator = *decimal, window, cx);
                    }
                },
            ),
            cx.subscribe_in(
                &self.money_out,
                window,
                |sheet, _, event: &SelectEvent, window, cx| {
                    let SelectEvent::Chosen(index) = *event;
                    if let Some((money_out, ..)) = columns::MONEY_OUT.get(index) {
                        sheet.change_draft(|draft| draft.money_out = *money_out, window, cx);
                    }
                },
            ),
        ]
    }
}

impl ImportSheet {
    pub(super) fn load_saved_columns(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let saved = self
            .chosen_account()
            .and_then(|account| self.saved.get(&account.id));
        let Some((draft, origin)) =
            columns::draft_for_account(self.columns.origin, saved, self.columns.detected)
        else {
            return;
        };
        self.columns.draft = draft;
        self.columns.origin = origin;
        self.show_draft(window, cx);
    }

    pub(super) fn show_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let step = &self.columns;
        let draft = &step.draft;
        let chosen = [
            (
                &step.delimiter,
                index_of(&CsvDelimiter::ALL, draft.delimiter),
            ),
            (
                &step.date_order,
                index_of(&columns::DATE_ORDERS, draft.date_order),
            ),
            (
                &step.decimal,
                columns::DECIMALS
                    .iter()
                    .position(|(value, ..)| *value == draft.decimal_separator)
                    .unwrap_or(0),
            ),
            (
                &step.money_out,
                columns::MONEY_OUT
                    .iter()
                    .position(|(value, ..)| *value == draft.money_out)
                    .unwrap_or(0),
            ),
        ];
        for (select, index) in chosen {
            select.update(cx, |select, cx| select.set_chosen(Some(index), cx));
        }
        for (column, select) in step.roles.iter().enumerate() {
            let role = draft.role(column);
            select.update(cx, |select, cx| select.set_chosen(Some(role.index()), cx));
        }
        let texts = [
            (step.skip.clone(), draft.header_rows.to_string()),
            (step.pending.clone(), draft.pending_value.clone()),
        ];
        for (input, text) in texts {
            input.update(cx, |input, cx| {
                if input.text() != text {
                    input.set_text(&text, window, cx);
                    input.set_invalid(false, cx);
                }
            });
        }
        self.columns.skip_invalid = false;
    }

    fn change_draft(
        &mut self,
        change: impl FnOnce(&mut Draft),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        change(&mut self.columns.draft);
        self.columns.origin = Origin::Edited;
        self.read_columns(window, cx);
    }

    fn set_role(&mut self, column: usize, role: Role, window: &mut Window, cx: &mut Context<Self>) {
        self.columns.draft.set_role(column, role);
        self.columns.origin = Origin::Edited;
        for (column, select) in self.columns.roles.iter().enumerate() {
            let role = self.columns.draft.role(column);
            select.update(cx, |select, cx| select.set_chosen(Some(role.index()), cx));
        }
        self.read_columns(window, cx);
    }

    fn ensure_role_menus(&mut self, count: usize, window: &mut Window, cx: &mut Context<Self>) {
        while self.columns.roles.len() < count {
            let column = self.columns.roles.len();
            let role = self.columns.draft.role(column);
            let select = cx.new(|cx| {
                let mut select = Select::new("", window, cx).with_min_width(ROLE_MENU);
                let options = Role::ALL
                    .iter()
                    .map(|role| {
                        let option = SelectOption::new(role.label());
                        if *role == Role::Ignore {
                            option.faint()
                        } else {
                            option
                        }
                    })
                    .collect();
                select.set_options(options, Some(role.index()), cx);
                select
            });
            let subscription = cx.subscribe_in(
                &select,
                window,
                move |sheet, _, event: &SelectEvent, window, cx| {
                    let SelectEvent::Chosen(index) = *event;
                    if let Some(role) = Role::ALL.get(index) {
                        sheet.set_role(column, *role, window, cx);
                    }
                },
            );
            self._subscriptions.push(subscription);
            self.columns.roles.push(select);
        }
    }

    fn sample_currency(&self, cx: &App) -> Currency {
        self.target(cx).map_or_else(
            || form::newest_currency(self.accounts.as_deref().unwrap_or_default()),
            Target::currency,
        )
    }

    pub(super) fn read_columns(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let File::Read(bytes) = &self.file else {
            return;
        };
        self.columns.readings += 1;
        let reading = self.columns.readings;
        let bytes = bytes.clone();
        let draft = self.columns.draft.clone();
        let currency = self.sample_currency(cx);
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_spawn(async move { columns::read(&bytes, &draft, currency) })
                .await;
            this.update_in(cx, |sheet, window, cx| {
                if reading != sheet.columns.readings {
                    return;
                }
                match result {
                    Ok(read) => {
                        sheet.ensure_role_menus(read.columns.len(), window, cx);
                        sheet.columns.read = Some(read);
                        sheet.columns.failure = None;
                    }
                    Err(message) => {
                        sheet.columns.read = None;
                        sheet.columns.failure = Some(message.into());
                    }
                }
                sheet.settle_focus(window, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    pub(super) fn skip_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rows = columns::rows_to_skip(self.columns.skip.read(cx).text());
        self.columns.skip_invalid = rows.is_none();
        self.columns.skip.update(cx, |input, cx| {
            if input.is_invalid() != rows.is_none() {
                input.set_invalid(rows.is_none(), cx);
            }
        });
        match rows {
            Some(rows) if rows != self.columns.draft.header_rows => {
                self.change_draft(|draft| draft.header_rows = rows, window, cx);
            }
            _ => cx.notify(),
        }
    }

    pub(super) fn pending_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let value = self.columns.pending.read(cx).text().to_owned();
        if value != self.columns.draft.pending_value {
            self.change_draft(|draft| draft.pending_value = value, window, cx);
        }
    }

    fn columns_missing(&self) -> Option<&'static str> {
        if self.columns.skip_invalid {
            return Some("Give the rows to skip as a whole number, such as 1.");
        }
        self.columns
            .draft
            .mapping()
            .err()
            .map(columns::Missing::message)
    }

    pub(super) fn can_go_on(&self) -> bool {
        matches!(self.file, File::Read(_)) && self.columns_missing().is_none()
    }

    pub(super) fn render_columns_step(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let step = &self.columns;
        let format = div()
            .flex()
            .flex_wrap()
            .items_end()
            .gap(theme::SPACING_4)
            .child(labelled("Separated by", step.delimiter.clone()))
            .child(labelled(
                "Rows to skip",
                div().w(SKIP_FIELD).child(step.skip.clone()),
            ))
            .child(labelled("Dates read as", step.date_order.clone()))
            .child(labelled("Decimal mark", step.decimal.clone()))
            .when(step.draft.asks_how_money_out_is_written(), |format| {
                format.child(labelled("Money out is", step.money_out.clone()))
            });
        let settings = div()
            .flex_none()
            .flex()
            .flex_col()
            .gap(theme::SPACING_5)
            .py(theme::SPACING_5)
            .px(theme::SPACING_8)
            .border_b_1()
            .border_color(theme::COLOR_HAIRLINE)
            .child(self.render_into())
            .when(self.choice == Choice::New, |settings| {
                settings.child(self.render_new_account(cx))
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(theme::SPACING_2)
                    .child(format)
                    .when(
                        !step.skip_invalid
                            && step
                                .read
                                .as_ref()
                                .is_some_and(|read| read.blank_rows_above_first_read),
                        |format| {
                            format.child(
                                div()
                                    .text_color(theme::COLOR_FAINT)
                                    .child(columns::BLANK_ROWS_HINT),
                            )
                        },
                    ),
            )
            .children(
                step.skip_invalid
                    .then(|| error_line("Give the rows to skip as a whole number, such as 1.")),
            );

        let mut rows = div()
            .id("import-columns")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col();
        if let Some(message) = self
            .accounts_failure
            .clone()
            .or_else(|| step.failure.clone())
        {
            rows = rows.child(
                div()
                    .px(theme::SPACING_8)
                    .py(theme::SPACING_5)
                    .child(error_line(message)),
            );
        } else if let Some(read) = &step.read {
            rows = rows.child(
                div()
                    .h(theme::SPACING_ROW)
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(theme::SPACING_4)
                    .px(theme::SPACING_8)
                    .text_color(theme::COLOR_FAINT)
                    .child(div().w(COLUMN_NAME).flex_none().child("Column in the file"))
                    .child(div().flex_1().min_w_0().child("First values"))
                    .child(div().w(ROLE_MENU).flex_none().child("Holds")),
            );
            for (index, column) in read.columns.iter().enumerate() {
                let role = step.draft.role(index);
                let Some(menu) = step.roles.get(index) else {
                    continue;
                };
                rows = rows.child(column_row(index, column, role, menu.clone()));
                if role == Role::Status {
                    rows = rows.child(
                        div()
                            .h(theme::SPACING_ROW)
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(theme::SPACING_2)
                            .pl(UNDER_VALUES)
                            .pr(theme::SPACING_8)
                            .text_color(theme::COLOR_MUTED)
                            .child("Lines whose status is")
                            .child(
                                div()
                                    .w(PENDING_FIELD)
                                    .flex_none()
                                    .child(step.pending.clone()),
                            )
                            .child("are left out until they post."),
                    );
                }
            }
            if step.draft.column_of(Role::TransactionId).is_none() {
                rows = rows.child(
                    div()
                        .h(HINT_ROW)
                        .flex_none()
                        .flex()
                        .items_center()
                        .pl(UNDER_VALUES)
                        .pr(theme::SPACING_8)
                        .border_t_1()
                        .border_color(theme::COLOR_HAIRLINE_SOFT)
                        .text_color(theme::COLOR_FAINT)
                        .child(
                            "If the file has a transaction id column, choose it: it keeps \
                             identical lines from different exports apart.",
                        ),
                );
            }
            rows = rows.child(
                div()
                    .h(theme::SPACING_ROW)
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(theme::SPACING_2)
                    .px(theme::SPACING_8)
                    .border_t_1()
                    .border_color(theme::COLOR_HAIRLINE)
                    .text_color(theme::COLOR_FAINT)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child("The first rows, as they\u{2019}ll be added"),
                    )
                    .children(columns::unreadable_note(read.unreadable)),
            );
            match &read.sample {
                Some(sample) if sample.is_empty() => {
                    rows = rows.child(sample_note(
                        "The file holds no rows after the skipped ones.",
                    ));
                }
                Some(sample) => {
                    rows = rows.children(sample.iter().map(sample_row));
                }
                None => {
                    rows = rows.child(sample_note(
                        "They show here once the date, payee and amount columns are chosen.",
                    ));
                }
            }
        }

        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(settings)
            .child(rows)
    }

    pub(super) fn render_columns_footer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let broken = matches!(self.file, File::Broken(_));
        let (note, colour): (SharedString, _) = if broken {
            ("Nothing was added.".into(), theme::COLOR_MUTED)
        } else if let Some(missing) = self.columns_missing() {
            (missing.into(), theme::COLOR_MUTED)
        } else {
            let account = match self.choice {
                Choice::Existing(_) => self
                    .chosen_account()
                    .map(|account| account.account.name().to_owned()),
                Choice::New => Some("the new account".to_owned()),
                Choice::None => None,
            };
            let note = match account {
                Some(account) => {
                    format!("These columns are kept for {account} once you add the rows.")
                }
                None => "These columns are kept for the account once you add the rows.".to_owned(),
            };
            (note.into(), theme::COLOR_MUTED)
        };
        let cancel = cx.listener(|sheet, _: &(), _window, cx| sheet.cancel(cx));
        let go_on = cx.listener(|sheet, _: &(), window, cx| sheet.go_on(window, cx));
        footer()
            .child(div().flex_1().min_w_0().text_color(colour).child(note))
            .child(
                Button::quiet(
                    "import-cancel",
                    if broken { "Close" } else { "Cancel" },
                    &self.cancel_focus,
                )
                .key("esc")
                .on_press(move |window, cx| cancel(&(), window, cx)),
            )
            .when(!broken, |footer| {
                footer.child(
                    Button::primary(
                        "import-preview",
                        "Preview rows",
                        &self.columns.preview_focus,
                    )
                    .large()
                    .key(PROCEED_KEY)
                    .disabled(!self.can_go_on())
                    .on_press(move |window, cx| go_on(&(), window, cx)),
                )
            })
    }
}

fn index_of<T: PartialEq>(all: &[T], value: T) -> usize {
    all.iter().position(|each| *each == value).unwrap_or(0)
}

fn column_row(
    index: usize,
    column: &columns::Column,
    role: Role,
    menu: Entity<Select>,
) -> impl IntoElement {
    let ignored = role == Role::Ignore;
    let separator = "  \u{b7}  ";
    let text = column.values.join(separator);
    let mut highlights = Vec::new();
    if !ignored {
        let mut at = 0;
        for value in column
            .values
            .iter()
            .take(column.values.len().saturating_sub(1))
        {
            at += value.len();
            highlights.push((
                at..at + separator.len(),
                HighlightStyle {
                    color: Some(theme::COLOR_PENCE.into()),
                    ..HighlightStyle::default()
                },
            ));
            at += separator.len();
        }
    }
    div()
        .h(COLUMN_ROW)
        .flex_none()
        .flex()
        .items_center()
        .gap(theme::SPACING_4)
        .px(theme::SPACING_8)
        .border_t_1()
        .border_color(theme::COLOR_HAIRLINE_SOFT)
        .child(
            div()
                .w(COLUMN_NAME)
                .flex_none()
                .flex()
                .items_baseline()
                .gap(theme::SPACING_2)
                .child(
                    div()
                        .w(COLUMN_NUMBER)
                        .flex_none()
                        .text_color(theme::COLOR_FAINT)
                        .child((index + 1).to_string()),
                )
                .child(
                    div()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .text_size(theme::TEXT_LABEL)
                        .text_color(if ignored {
                            theme::COLOR_FAINT
                        } else {
                            theme::COLOR_INK
                        })
                        .child(column.title.clone()),
                ),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .font_family(theme::FONT_MONO)
                .text_size(theme::TEXT_CODE)
                .line_height(theme::LEADING_CODE)
                .text_color(if ignored {
                    theme::COLOR_FAINT
                } else {
                    theme::COLOR_INK_2
                })
                .child(StyledText::new(text).with_highlights(highlights)),
        )
        .child(div().flex_none().child(menu))
}

fn sample_note(text: &'static str) -> impl IntoElement {
    div()
        .h(theme::SPACING_ROW)
        .flex_none()
        .flex()
        .items_center()
        .px(theme::SPACING_8)
        .border_t_1()
        .border_color(theme::COLOR_HAIRLINE_SOFT)
        .text_color(theme::COLOR_FAINT)
        .child(text)
}

fn sample_row(line: &SampleLine) -> impl IntoElement {
    let row = div()
        .h(theme::SPACING_ROW)
        .flex_none()
        .flex()
        .items_center()
        .gap(theme::SPACING_4)
        .px(theme::SPACING_8)
        .border_t_1();
    let number = |text: &str, colour| {
        div()
            .w(SAMPLE_LINE)
            .flex_none()
            .text_color(colour)
            .child(text.to_owned())
    };
    let date = |text: &str, colour| {
        div()
            .w(SAMPLE_DATE)
            .flex_none()
            .overflow_hidden()
            .whitespace_nowrap()
            .text_size(theme::TEXT_LABEL)
            .text_color(colour)
            .child(text.to_owned())
    };
    let lane = || {
        div()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .whitespace_nowrap()
            .text_ellipsis()
    };
    let amount = || {
        div()
            .w(theme::CONTAINER_COLUMN_AMOUNT)
            .flex_none()
            .flex()
            .justify_end()
            .whitespace_nowrap()
    };
    let mono = |element: gpui::Div| {
        element
            .font_family(theme::FONT_MONO)
            .text_size(theme::TEXT_CODE)
            .line_height(theme::LEADING_CODE)
    };
    match line {
        SampleLine::Posted {
            line,
            date: day,
            payee,
            memo,
            amount: money,
        } => {
            let text = match memo {
                Some(memo) => format!("{payee} {memo}"),
                None => payee.clone(),
            };
            let faint = memo.as_ref().map(|memo| {
                (
                    text.len() - memo.len()..text.len(),
                    HighlightStyle {
                        color: Some(theme::COLOR_FAINT.into()),
                        ..HighlightStyle::default()
                    },
                )
            });
            row.border_color(theme::COLOR_HAIRLINE_SOFT)
                .child(number(line, theme::COLOR_FAINT))
                .child(date(day, theme::COLOR_MUTED))
                .child(
                    lane()
                        .text_size(theme::TEXT_LABEL)
                        .text_color(theme::COLOR_INK)
                        .child(StyledText::new(text).with_highlights(faint)),
                )
                .child(
                    mono(amount())
                        .text_color(theme::COLOR_INK)
                        .child(money.clone()),
                )
        }
        SampleLine::Pending {
            line,
            date: day,
            payee,
        } => row
            .border_color(theme::COLOR_HAIRLINE_SOFT)
            .text_color(theme::COLOR_FAINT)
            .child(number(line, theme::COLOR_FAINT))
            .child(date(day, theme::COLOR_FAINT))
            .child(lane().text_size(theme::TEXT_LABEL).child(payee.clone()))
            .child(amount().child("Pending, left out")),
        SampleLine::Unreadable {
            line,
            date: day,
            reason,
            amount: money,
        } => row
            .bg(theme::COLOR_BROKEN_TINT)
            .border_color(rgba(0x00000000))
            .child(number(line, theme::COLOR_BROKEN))
            .child(mono(
                div()
                    .w(SAMPLE_DATE)
                    .flex_none()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_color(theme::COLOR_INK_2)
                    .child(day.clone()),
            ))
            .child(lane().text_color(theme::COLOR_INK).child(reason.clone()))
            .child(
                mono(amount())
                    .text_color(theme::COLOR_INK_2)
                    .child(money.clone()),
            ),
    }
}
