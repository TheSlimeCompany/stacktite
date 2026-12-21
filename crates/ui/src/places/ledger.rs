use std::collections::HashMap;
use std::ops::Range;
use std::time::{SystemTime, UNIX_EPOCH};

use gpui::{
    AnyElement, Context, Entity, FocusHandle, Pixels, SharedString, Subscription,
    UniformListScrollHandle, Window, div, prelude::*, px, uniform_list,
};
use stacktite_core::{Date, Transaction};
use stacktite_ledger::{
    AccountId, Ledger, MAX_PAGE_SIZE, Revision, StoredTransaction, TransactionCursor,
};

use super::accounts::{centred, error_line};
use crate::empty_state::EmptyState;
use crate::icon::Icon;
use crate::money;
use crate::theme;
use crate::watch::{Freshness, LedgerWatch};

const PAGE_SIZE: usize = MAX_PAGE_SIZE;

const FETCH_AHEAD: usize = 100;

const DATE_COLUMN: Pixels = px(88.);

const SORT_ICON: Pixels = px(10.);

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

#[derive(Debug)]
struct Register {
    revision: Revision,
    rows: Vec<Row>,
    next: Option<TransactionCursor>,
    accounts: HashMap<AccountId, SharedString>,
    this_year: u16,
    stalled: Option<SharedString>,
    stale: bool,
}

impl Register {
    fn read(ledger: &Ledger, at_least: usize, this_year: u16) -> stacktite_ledger::Result<Self> {
        let (revision, first) = ledger.list_transactions(None, None, PAGE_SIZE)?;
        let mut transactions = first.transactions;
        let mut next = first.next;
        while let Some(after) = next
            && transactions.len() < at_least
        {
            let (read_at, page) = ledger.list_transactions(None, Some(after), PAGE_SIZE)?;
            if read_at != revision {
                break;
            }
            transactions.extend(page.transactions);
            next = page.next;
        }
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
    Loaded(Register),
    Failed(SharedString),
}

pub struct LedgerView {
    watch: Entity<LedgerWatch>,
    load: Load,
    freshness: Freshness,
    generation: u64,
    fetching: bool,
    scroll: UniformListScrollHandle,
    import_focus: FocusHandle,
    _watch: Subscription,
}

impl LedgerView {
    pub fn new(watch: Entity<LedgerWatch>, cx: &mut Context<Self>) -> Self {
        let subscription = cx.observe(&watch, |view: &mut Self, watch, cx| {
            if let Some(latest) = watch.read(cx).revision()
                && view.freshness.changed(latest)
            {
                view.load(cx);
            }
        });
        let mut view = LedgerView {
            watch,
            load: Load::Loading,
            freshness: Freshness::default(),
            generation: 0,
            fetching: false,
            scroll: UniformListScrollHandle::new(),
            import_focus: cx.focus_handle(),
            _watch: subscription,
        };
        if view.freshness.start() {
            view.load(cx);
        }
        view
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let ledger = self.watch.read(cx).ledger().clone();
        let at_least = match &self.load {
            Load::Loaded(register) => register.rows.len().max(PAGE_SIZE),
            _ => PAGE_SIZE,
        };
        cx.spawn(async move |this, cx| {
            let (before, result) = cx
                .background_spawn(async move {
                    let before = ledger.revision().ok();
                    (before, Register::read(&ledger, at_least, current_year()))
                })
                .await;
            this.update(cx, |view, cx| {
                let (read_at, load) = match result {
                    Ok(register) => (Some(register.revision), Load::Loaded(register)),
                    Err(error) => (before, Load::Failed(error.to_string().into())),
                };
                let again = view.freshness.loaded(read_at);
                let same_failure = matches!(
                    (&view.load, &load),
                    (Load::Failed(shown), Load::Failed(message)) if shown == message
                );
                if !same_failure {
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
        let ledger = self.watch.read(cx).ledger().clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(
                    async move { ledger.list_transactions(None, Some(after), PAGE_SIZE) },
                )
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
            Load::Loaded(register) if register.rows.is_empty() => centred(
                EmptyState::new(
                    Icon::Import,
                    "No transactions yet",
                    "Import a CSV export from your bank. The file is read here and never \
                     leaves this computer.",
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
            .child(content)
    }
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

        let register = Register::read(&ledger, PAGE_SIZE, 2026).unwrap();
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
        let register = Register::read(&ledger, PAGE_SIZE, 2026).unwrap();
        assert!(register.rows.is_empty());
        assert!(!register.wants_more());
    }

    #[test]
    fn the_first_read_takes_one_page_and_leaves_the_rest_for_scrolling() {
        let ledger = ledger_with(PAGE_SIZE + 10);
        let register = Register::read(&ledger, PAGE_SIZE, 2026).unwrap();
        assert_eq!(register.rows.len(), PAGE_SIZE);
        assert!(register.wants_more());
    }

    #[test]
    fn a_reload_reads_as_many_rows_as_were_shown() {
        let ledger = ledger_with(2 * PAGE_SIZE + 10);
        let register = Register::read(&ledger, PAGE_SIZE + 1, 2026).unwrap();
        assert_eq!(register.rows.len(), 2 * PAGE_SIZE);
        let register = Register::read(&ledger, 3 * PAGE_SIZE, 2026).unwrap();
        assert_eq!(register.rows.len(), 2 * PAGE_SIZE + 10);
        assert!(!register.wants_more());
    }

    #[test]
    fn following_pages_reads_every_transaction_once_newest_first() {
        let ledger = ledger_with(2 * PAGE_SIZE + 10);
        let mut register = Register::read(&ledger, PAGE_SIZE, 2026).unwrap();
        while register.wants_more() {
            let (read_at, page) = ledger
                .list_transactions(None, register.next, PAGE_SIZE)
                .unwrap();
            assert!(register.append(read_at, &page.transactions, page.next));
        }
        assert_eq!(register.rows.len(), 2 * PAGE_SIZE + 10);
        let everything = Register::read(&ledger, usize::MAX, 2026).unwrap();
        assert_eq!(register.rows, everything.rows);
    }

    #[test]
    fn a_page_from_a_later_revision_is_dropped_and_asks_for_a_reload() {
        let ledger = ledger_with(PAGE_SIZE + 10);
        let mut register = Register::read(&ledger, PAGE_SIZE, 2026).unwrap();
        account(&ledger, "Joint saver", "GBP");
        let (read_at, page) = ledger
            .list_transactions(None, register.next, PAGE_SIZE)
            .unwrap();
        assert!(!register.append(read_at, &page.transactions, page.next));
        assert_eq!(register.rows.len(), PAGE_SIZE);
        assert!(!register.wants_more());
    }

    #[test]
    fn a_failed_page_stops_further_reads() {
        let ledger = ledger_with(PAGE_SIZE + 10);
        let mut register = Register::read(&ledger, PAGE_SIZE, 2026).unwrap();
        register.stalled = Some("disk I/O error".into());
        assert!(!register.wants_more());
    }
}
