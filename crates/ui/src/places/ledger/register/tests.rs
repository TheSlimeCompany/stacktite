use stacktite_core::{
    AccountKind, Currency, Fingerprint, Money, Statement, StatementAccount, StatementLine,
};
use stacktite_ledger::{Error as LedgerError, ImportTarget};

use super::*;

pub(crate) fn date(year: u16, month: u8, day: u8) -> Date {
    Date::new(year, month, day).unwrap()
}

pub(crate) fn account(ledger: &Ledger, name: &str, code: &str) -> AccountId {
    let currency = Currency::new(code).unwrap();
    ledger
        .create_account(&Account::new(name, AccountKind::Current, currency, None).unwrap())
        .unwrap()
}

pub(crate) fn import(ledger: &Ledger, account: AccountId, code: &str, lines: &[(Date, i64, &str)]) {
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

pub(crate) fn ledger_with(count: usize) -> Ledger {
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

fn read(ledger: &Ledger) -> Register {
    read_as_far_as(ledger, None)
}

fn read_as_far_as(ledger: &Ledger, reach: Option<Position>) -> Register {
    Register::read(ledger, TransactionFilter::everything(), reach, 2026).unwrap()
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

    let register = read(&ledger);
    let shown: Vec<_> = register
        .rows
        .iter()
        .map(|row| {
            let texts = [&row.date, &row.description, &row.account, &row.amount];
            (texts.map(|text| &**text), row.direction == Direction::From)
        })
        .collect();
    assert_eq!(
        shown,
        [
            (["2 Dec", "Refund", "Kuwait current", "KWD 1.234"], true),
            (["1 Dec", "Fee waived", "Everyday", "£0.00"], false),
            (
                [
                    "30 Nov",
                    "NORTHGATE DESIGN LTD SALARY",
                    "Everyday",
                    "£2,840.00"
                ],
                true
            ),
            (
                [
                    "29 Nov",
                    "GREENWAY SUPERMARKET 112",
                    "Everyday",
                    "\u{2212}£61.40"
                ],
                false
            ),
            (
                ["31 Dec 2025", "Konbini", "Tokyo saver", "\u{2212}¥1,000"],
                false
            ),
        ]
    );
    assert_eq!(register.next, None);
}

#[test]
fn an_empty_ledger_has_no_rows_and_nothing_more_to_read() {
    let ledger = Ledger::open_in_memory().unwrap();
    let register = read(&ledger);
    assert!(register.rows.is_empty());
    assert!(!register.wants_more());
}

#[test]
fn the_first_read_takes_one_page_and_leaves_the_rest_for_scrolling() {
    let ledger = ledger_with(PAGE_SIZE + 10);
    let register = read(&ledger);
    assert_eq!(register.rows.len(), PAGE_SIZE);
    assert!(register.wants_more());
}

#[test]
fn a_reload_reads_as_far_down_as_was_shown_however_many_rows_are_new() {
    let ledger = ledger_with(2 * PAGE_SIZE + 10);
    let whole = everything(&ledger);
    let reach = |index: usize| Some(whole[index].position());
    assert_eq!(
        read_as_far_as(&ledger, reach(PAGE_SIZE - 1)).rows.len(),
        PAGE_SIZE
    );
    let register = read_as_far_as(&ledger, reach(PAGE_SIZE));
    assert_eq!(register.rows.len(), 2 * PAGE_SIZE);
    assert!(register.reads_as_far);

    let card = account(&ledger, "Card", "GBP");
    let newer = vec![(date(2027, 1, 1), -100, "Bakery"); PAGE_SIZE];
    import(&ledger, card, "GBP", &newer);
    let register = read_as_far_as(&ledger, reach(PAGE_SIZE));
    let last = whole[PAGE_SIZE].id;
    assert!(register.rows.iter().any(|row| row.id == last));

    let register = read_as_far_as(&ledger, reach(whole.len() - 1));
    assert_eq!(register.rows.len(), 3 * PAGE_SIZE + 10);
    assert!(!register.wants_more());
}

fn everything(ledger: &Ledger) -> Vec<Row> {
    let mut register = read(ledger);
    while register.wants_more() {
        let (read_at, page) = ledger
            .list_transactions(&register.filter, register.next, PAGE_SIZE)
            .unwrap();
        assert!(register.append(read_at, &page.transactions, page.next));
    }
    register.rows
}

#[test]
fn a_row_shows_its_category_or_that_it_has_none_or_its_transfer() {
    let ledger = Ledger::open_in_memory().unwrap();
    let current = account(&ledger, "Current", "GBP");
    let savings = account(&ledger, "Savings", "GBP");
    let day = date(2026, 11, 24);
    let lines = [-300, -200, -100, 500].map(|minor| (day, minor, "Payment"));
    import(&ledger, current, "GBP", &lines);
    import(&ledger, savings, "GBP", &[(day, 200, "Payment")]);
    let id_of = |amount: &str| {
        let rows = read(&ledger).rows;
        rows.iter().find(|row| row.amount == amount).unwrap().id
    };
    let (_, categories) = ledger.list_categories().unwrap();
    let groceries = categories
        .iter()
        .find(|stored| stored.category.name.as_str() == "Groceries")
        .unwrap();
    ledger
        .set_category(&[id_of("\u{2212}£1.00")], Some(groceries.id))
        .unwrap();
    ledger
        .link_transfer(id_of("\u{2212}£2.00"), id_of("£2.00"))
        .unwrap();
    ledger.mark_transfers(&[id_of("£5.00")], None).unwrap();

    let rows = read(&ledger).rows;
    let shown = |amount: &str| {
        let row = rows.iter().find(|row| row.amount == amount).unwrap();
        match &row.category {
            Category::Uncategorised => "Uncategorised".to_owned(),
            Category::Named { name, swatch, id } => {
                assert_eq!(*id, groceries.id);
                assert_eq!(*swatch, theme::swatch(groceries.category.swatch));
                name.to_string()
            }
            Category::Transfer { label, .. } => label.to_string(),
        }
    };
    assert_eq!(shown("\u{2212}£3.00"), "Uncategorised");
    assert_eq!(shown("\u{2212}£1.00"), "Groceries");
    assert_eq!(shown("\u{2212}£2.00"), "Transfer to Savings");
    assert_eq!(shown("£2.00"), "Transfer from Current");
    assert_eq!(shown("£5.00"), "Transfer");
}

#[test]
fn following_pages_reads_every_transaction_once_newest_first() {
    let ledger = ledger_with(2 * PAGE_SIZE + 10);
    let mut register = read(&ledger);
    while register.wants_more() {
        let (read_at, page) = ledger
            .list_transactions(&register.filter, register.next, PAGE_SIZE)
            .unwrap();
        assert!(register.append(read_at, &page.transactions, page.next));
    }
    assert_eq!(register.rows.len(), 2 * PAGE_SIZE + 10);
    let last = register.rows.last().map(Row::position);
    assert_eq!(register.rows, read_as_far_as(&ledger, last).rows);
}

#[test]
fn a_page_from_a_later_revision_is_dropped_and_asks_for_a_reload() {
    let ledger = ledger_with(PAGE_SIZE + 10);
    let mut register = read(&ledger);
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
    let mut register = read(&ledger);
    register.stalled = Some("disk I/O error".into());
    assert!(!register.wants_more());
}

fn read_account(ledger: &Ledger, account: AccountId) -> Register {
    Register::read(ledger, TransactionFilter::account(account), None, 2026).unwrap()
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
    let read = Register::read(&ledger, TransactionFilter::account(tokyo), None, 2026);
    assert!(matches!(read, Err(LedgerError::UnknownAccount(id)) if id == tokyo));
}

#[test]
fn the_unfiltered_ledger_has_no_figures() {
    let register = read(&ledger_with(3));
    assert_eq!(register.figures, None);
    assert_eq!(register.account, None);
}
