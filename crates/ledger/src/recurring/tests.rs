use stacktite_core::{Fingerprint, Money, Month, Statement, StatementAccount, StatementLine};

use super::*;
use crate::transfers::tests::{create_account, delete_account, everything};
use crate::{ImportId, ImportTarget, TempLedger, TransactionFilter, TransactionId};

fn day(iso: &str) -> Date {
    Date::from_iso(iso).unwrap()
}

fn import(ledger: &Ledger, account: AccountId, lines: &[(&str, i64, &str)]) -> ImportId {
    let currency = ledger
        .read(|conn| crate::accounts::find_account(conn, account))
        .unwrap()
        .currency();
    let lines: Vec<StatementLine> = lines
        .iter()
        .map(|&(posted, minor, payee)| StatementLine {
            posted: day(posted),
            amount: Money::from_minor(minor, currency),
            payee: payee.to_owned(),
            memo: None,
            bank_transaction_id: None,
        })
        .collect();
    let prints = lines
        .iter()
        .enumerate()
        .map(|(n, line)| {
            let same = lines[..n].iter().filter(|other| *other == line).count();
            Fingerprint::from_text(format!(
                "{}|{}|{}|{same}",
                line.posted,
                line.amount.to_decimal_string(),
                line.payee
            ))
        })
        .collect();
    let statement = Statement::new(StatementAccount::default(), lines, prints).unwrap();
    let preview = ledger
        .preview_import(ImportTarget::Account(account), statement, "synthetic.csv")
        .unwrap();
    ledger.commit_import(&preview).unwrap().import
}

fn undo(ledger: &Ledger, account: AccountId, import: ImportId) {
    let imports = ledger.list_imports(account).unwrap().1.imports;
    let effect = imports.iter().find(|each| each.id == import).unwrap().undo;
    ledger.undo_import(import, &effect).unwrap();
}

fn suggested(ledger: &Ledger) -> Vec<SuggestedPayment> {
    ledger.suggested_recurring_payments().unwrap().1
}

fn payments_on(ledger: &Ledger, today: &str) -> Vec<RecurringPayment> {
    ledger.recurring_payments(day(today)).unwrap().1
}

fn payments(ledger: &Ledger) -> Vec<RecurringPayment> {
    payments_on(ledger, "2026-12-15")
}

fn confirm_only(ledger: &Ledger) -> PaymentPattern {
    let found = suggested(ledger);
    let [one] = &found[..] else {
        panic!("{found:?}");
    };
    ledger.confirm_recurring_payment(&one.pattern).unwrap();
    one.pattern.clone()
}

fn ids_paid_to(ledger: &Ledger, payee: &str) -> Vec<TransactionId> {
    ledger
        .list_transactions(&TransactionFilter::everything(), None, 500)
        .unwrap()
        .1
        .transactions
        .into_iter()
        .filter(|row| row.transaction.payee.starts_with(payee))
        .map(|row| row.id)
        .collect()
}

fn money(minor: i64, code: &str) -> Figure {
    Figure::Exact(Money::from_minor(minor, Currency::new(code).unwrap()))
}

fn looks_stopped(payment: &RecurringPayment) -> bool {
    matches!(payment.state, PaymentState::LooksStopped { .. })
}

const TV: [(&str, i64, &str); 4] = [
    ("2026-08-18", -1_099, "STREAMLINE TV 8841"),
    ("2026-09-18", -1_099, "STREAMLINE TV 8902"),
    ("2026-10-19", -1_299, "Streamline  TV 9017"),
    ("2026-11-18", -1_299, "STREAMLINE TV 9120"),
];

#[test]
fn a_pattern_is_only_a_suggestion_until_it_is_confirmed() {
    let file = TempLedger::new();
    for ledger in [file.ledger.clone(), Ledger::open_in_memory().unwrap()] {
        let card = create_account(&ledger, "Card", "GBP");
        import(&ledger, card, &TV);
        let before = everything(&ledger);
        let found = suggested(&ledger);

        assert_eq!(everything(&ledger), before);
        assert_eq!(payments(&ledger), []);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].pattern.account(), card);
        assert_eq!(found[0].pattern.cadence(), Cadence::Monthly);

        ledger.confirm_recurring_payment(&found[0].pattern).unwrap();

        assert_eq!(suggested(&ledger), []);
        let listed = payments(&ledger);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].account, card);
        assert_eq!(listed[0].history, found[0].history);
        assert_eq!(
            listed[0].history,
            PaymentHistory {
                payee: "STREAMLINE TV 9120".to_owned(),
                category: None,
                payments: 4,
                first_paid: day("2026-08-18"),
                last_paid: day("2026-11-18"),
                each_time: money(-1_299, "GBP"),
                a_year: money(-15_588, "GBP"),
                last_change: Some(PriceChange {
                    on: day("2026-10-19"),
                    before: money(-1_099, "GBP"),
                    by: money(-200, "GBP"),
                }),
            }
        );
        assert_eq!(
            listed[0].state,
            PaymentState::Expected {
                next: Some(NextDue {
                    on: day("2026-12-18"),
                    exact: true
                })
            }
        );
    }
}

#[test]
fn a_dismissed_pattern_is_not_suggested_again_but_can_still_be_confirmed() {
    let ledger = Ledger::open_in_memory().unwrap();
    let card = create_account(&ledger, "Card", "GBP");
    import(&ledger, card, &TV);
    let pattern = suggested(&ledger)[0].pattern.clone();

    ledger.dismiss_recurring_payment(&pattern).unwrap();
    assert_eq!(suggested(&ledger), []);
    assert_eq!(payments(&ledger), []);
    import(
        &ledger,
        card,
        &[("2026-12-18", -1_299, "STREAMLINE TV 9300")],
    );
    assert_eq!(suggested(&ledger), []);

    ledger.confirm_recurring_payment(&pattern).unwrap();
    assert_eq!(payments(&ledger).len(), 1);
}

#[test]
fn a_removed_payment_is_dismissed() {
    let ledger = Ledger::open_in_memory().unwrap();
    let card = create_account(&ledger, "Card", "GBP");
    import(&ledger, card, &TV);
    confirm_only(&ledger);
    let id = payments(&ledger)[0].id;
    let before = everything(&ledger);

    let removed = ledger.remove_recurring_payment(id).unwrap();

    assert_eq!(payments(&ledger), []);
    assert_eq!(suggested(&ledger), []);
    let again = ledger.remove_recurring_payment(id);
    assert!(matches!(again, Err(Error::UnknownRecurringPayment(gone)) if gone == id));
    ledger.undo_change(&removed).unwrap();
    assert_eq!(everything(&ledger), before);
}

#[test]
fn every_answer_can_be_undone_until_another_replaces_it() {
    let ledger = Ledger::open_in_memory().unwrap();
    let card = create_account(&ledger, "Card", "GBP");
    import(&ledger, card, &TV);
    let found = suggested(&ledger);
    let pattern = &found[0].pattern;
    let before = everything(&ledger);

    for answer in [
        Ledger::confirm_recurring_payment,
        Ledger::dismiss_recurring_payment,
    ] {
        let change = answer(&ledger, pattern).unwrap();
        assert!(!change.is_empty());
        assert!(answer(&ledger, pattern).unwrap().is_empty());
        assert_eq!(suggested(&ledger), []);
        ledger.undo_change(&change).unwrap();
        assert_eq!(suggested(&ledger), found);
        assert_eq!(everything(&ledger), before);
    }

    let confirmed = ledger.confirm_recurring_payment(pattern).unwrap();
    let dismissed = ledger.dismiss_recurring_payment(pattern).unwrap();
    let late = ledger.undo_change(&confirmed);
    assert!(matches!(late, Err(Error::ChangeOutdated)), "{late:?}");
    ledger.undo_change(&dismissed).unwrap();
    assert_eq!(payments(&ledger).len(), 1);
    ledger.undo_change(&confirmed).unwrap();
    assert_eq!(everything(&ledger), before);
}

#[test]
fn an_answer_to_a_pattern_that_has_gone_is_refused() {
    let ledger = Ledger::open_in_memory().unwrap();
    let card = create_account(&ledger, "Card", "GBP");
    let import = import(&ledger, card, &TV);
    let pattern = suggested(&ledger)[0].pattern.clone();
    undo(&ledger, card, import);
    let before = everything(&ledger);

    for answer in [
        Ledger::confirm_recurring_payment,
        Ledger::dismiss_recurring_payment,
    ] {
        let refused = answer(&ledger, &pattern);
        assert!(
            matches!(refused, Err(Error::PaymentPatternChanged)),
            "{refused:?}"
        );
    }
    assert_eq!(everything(&ledger), before);
}

#[test]
fn it_stops_after_two_misses_and_comes_back_when_it_is_paid_again() {
    let ledger = Ledger::open_in_memory().unwrap();
    let card = create_account(&ledger, "Card", "GBP");
    import(&ledger, card, &TV[..3]);
    confirm_only(&ledger);
    let id = payments(&ledger)[0].id;

    import(&ledger, card, &[("2026-12-20", -350, "LANTERN COFFEE")]);
    assert!(!looks_stopped(&payments(&ledger)[0]));
    import(&ledger, card, &[("2026-12-24", -350, "LANTERN COFFEE")]);
    assert_eq!(
        payments(&ledger)[0].state,
        PaymentState::LooksStopped {
            missed: [day("2026-11-18"), day("2026-12-18")]
        }
    );

    import(&ledger, card, &[("2027-01-18", -1_299, "STREAMLINE TV 1")]);
    let back = &payments_on(&ledger, "2027-01-20")[0];
    assert_eq!(back.id, id);
    assert_eq!(back.history.payments, 4);
    assert!(!looks_stopped(back));
}

#[test]
fn misses_are_judged_by_the_days_its_own_account_has_been_imported_to() {
    let ledger = Ledger::open_in_memory().unwrap();
    let card = create_account(&ledger, "Card", "GBP");
    let everyday = create_account(&ledger, "Everyday", "GBP");
    import(&ledger, card, &TV[..3]);
    import(&ledger, everyday, &[("2028-06-01", -350, "LANTERN COFFEE")]);
    confirm_only(&ledger);

    let listed = payments_on(&ledger, "2028-06-02");
    assert_eq!(
        listed[0].state,
        PaymentState::Expected {
            next: Some(NextDue {
                on: day("2028-06-18"),
                exact: false
            })
        }
    );
    import(&ledger, card, &[("2028-06-01", 5_000, "REFUND")]);
    assert!(looks_stopped(&payments_on(&ledger, "2028-06-02")[0]));
}

#[test]
fn a_pattern_that_already_looks_stopped_is_not_suggested() {
    let ledger = Ledger::open_in_memory().unwrap();
    let card = create_account(&ledger, "Card", "GBP");
    import(&ledger, card, &TV);
    assert_eq!(suggested(&ledger).len(), 1);
    import(&ledger, card, &[("2027-02-01", -350, "LANTERN COFFEE")]);
    assert_eq!(suggested(&ledger), []);
}

#[test]
fn undoing_imports_leaves_only_what_the_remaining_rows_say() {
    let ledger = Ledger::open_in_memory().unwrap();
    let card = create_account(&ledger, "Card", "GBP");
    let older = import(&ledger, card, &TV[..2]);
    let newer = import(&ledger, card, &TV[2..]);
    confirm_only(&ledger);
    let whole = payments(&ledger);

    undo(&ledger, card, newer);
    let left = payments(&ledger);
    assert_eq!(left[0].id, whole[0].id);
    assert_eq!(left[0].history.payments, 2);
    assert_eq!(left[0].history.last_paid, day("2026-09-18"));
    assert_eq!(left[0].history.last_change, None);
    assert_eq!(left[0].history.each_time, money(-1_099, "GBP"));

    undo(&ledger, card, older);
    assert_eq!(payments(&ledger), []);
    assert_eq!(suggested(&ledger), []);

    import(&ledger, card, &TV);
    assert_eq!(payments(&ledger), whole);
}

#[test]
fn deleting_the_account_forgets_its_answers_and_no_others() {
    let ledger = Ledger::open_in_memory().unwrap();
    let card = create_account(&ledger, "Card", "GBP");
    let other = create_account(&ledger, "Other card", "GBP");
    for account in [card, other] {
        import(&ledger, account, &TV);
        confirm_only(&ledger);
    }
    let pattern = PaymentPattern {
        source: Source {
            account: card,
            text: "streamline tv".to_owned(),
        },
        cadence: Cadence::Monthly,
    };
    let dismissed = ledger.dismiss_recurring_payment(&pattern).unwrap();

    delete_account(&ledger, card);

    let listed = payments(&ledger);
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].account, other);
    let stored: i64 = ledger
        .read(|conn| {
            Ok(
                conn.query_row("SELECT count(*) FROM recurring_payments", [], |row| {
                    row.get(0)
                })?,
            )
        })
        .unwrap();
    assert_eq!(stored, 1);
    let late = ledger.undo_change(&dismissed);
    assert!(matches!(late, Err(Error::ChangeOutdated)), "{late:?}");
}

#[test]
fn money_coming_in_and_transfers_are_not_payments() {
    let ledger = Ledger::open_in_memory().unwrap();
    let everyday = create_account(&ledger, "Everyday", "GBP");
    import(
        &ledger,
        everyday,
        &[
            ("2026-09-25", 250_000, "NORTHGATE DESIGN SALARY"),
            ("2026-10-25", 250_000, "NORTHGATE DESIGN SALARY"),
            ("2026-11-25", 250_000, "NORTHGATE DESIGN SALARY"),
            ("2026-09-01", -20_000, "HARBOUR SAVINGS"),
            ("2026-10-01", -20_000, "HARBOUR SAVINGS"),
            ("2026-11-01", -20_000, "HARBOUR SAVINGS"),
        ],
    );
    assert_eq!(suggested(&ledger).len(), 1);
    let savings = ids_paid_to(&ledger, "HARBOUR SAVINGS");
    ledger.mark_transfers(&savings, None).unwrap();
    assert_eq!(suggested(&ledger), []);
}

#[test]
fn payments_on_one_day_count_as_one_and_a_payment_in_between_is_left_out() {
    let ledger = Ledger::open_in_memory().unwrap();
    let everyday = create_account(&ledger, "Everyday", "GBP");
    let gym = "CITY GYM MEMBERSHIP";
    import(
        &ledger,
        everyday,
        &[
            ("2026-09-01", -3_200, gym),
            ("2026-09-01", -3_200, gym),
            ("2026-10-01", -3_200, gym),
            ("2026-10-01", -3_200, gym),
            ("2026-11-02", -3_200, gym),
            ("2026-11-02", -3_200, gym),
        ],
    );
    confirm_only(&ledger);
    import(&ledger, everyday, &[("2026-11-12", -450, gym)]);

    let history = &payments(&ledger)[0].history;
    assert_eq!(history.payments, 3);
    assert_eq!(history.each_time, money(-6_400, "GBP"));
    assert_eq!(history.a_year, money(-76_800, "GBP"));
    assert_eq!(history.last_change, None);
}

#[test]
fn the_newest_payment_gives_the_category() {
    let ledger = Ledger::open_in_memory().unwrap();
    let card = create_account(&ledger, "Card", "GBP");
    import(&ledger, card, &TV);
    let entertainment = ledger.list_categories().unwrap().1[2].id;
    let rows = ids_paid_to(&ledger, "STREAMLINE");
    ledger.set_category(&rows, Some(entertainment)).unwrap();
    assert_eq!(suggested(&ledger)[0].history.category, Some(entertainment));
}

#[test]
fn payments_are_listed_by_currency_then_yearly_cost_with_stopped_ones_last() {
    let ledger = Ledger::open_in_memory().unwrap();
    let pounds = create_account(&ledger, "Pounds", "GBP");
    let yen = create_account(&ledger, "Yen", "JPY");
    let dinars = create_account(&ledger, "Dinars", "KWD");
    let monthly =
        |payee, minor| ["2026-10-05", "2026-11-05", "2026-12-07"].map(|on| (on, minor, payee));
    import(&ledger, pounds, &monthly("SMALL", -500));
    import(&ledger, pounds, &monthly("LARGE", -90_000));
    import(
        &ledger,
        pounds,
        &[
            ("2025-01-10", -5_999, "YEARLY"),
            ("2026-01-12", -5_999, "YEARLY"),
        ],
    );
    import(&ledger, yen, &monthly("YEN", -1_200));
    import(&ledger, dinars, &monthly("DINAR", -1_234));
    import(&ledger, dinars, &monthly("ENORMOUS", i64::MIN));
    for found in suggested(&ledger) {
        ledger.confirm_recurring_payment(&found.pattern).unwrap();
    }
    import(&ledger, pounds, &[("2028-02-20", -100, "LANTERN COFFEE")]);

    let listed: Vec<(String, Figure)> = payments_on(&ledger, "2026-12-15")
        .into_iter()
        .map(|payment| (payment.history.payee, payment.history.a_year))
        .collect();
    let named = |payee: &str, a_year| (payee.to_owned(), a_year);
    let kwd = Currency::new("KWD").unwrap();
    assert_eq!(
        listed,
        [
            named("YEN", money(-14_400, "JPY")),
            named("ENORMOUS", Figure::TooLarge(kwd)),
            named("DINAR", money(-14_808, "KWD")),
            named("LARGE", money(-1_080_000, "GBP")),
            named("SMALL", money(-6_000, "GBP")),
            named("YEARLY", money(-5_999, "GBP")),
        ]
    );
}

#[test]
fn a_supermarket_visited_often_is_not_suggested_beside_the_payments_that_repeat() {
    let ledger = Ledger::open_in_memory().unwrap();
    let everyday = create_account(&ledger, "Everyday", "GBP");
    let first = Month::new(2024, 1).unwrap();
    let mut lines: Vec<(String, i64, &str)> = Vec::new();
    for month in 0..35 {
        let month = first.plus(month).unwrap();
        for visit in 0..9_u8 {
            let on = month.day_or_last(visit * 3 + month.number() % 3 + 1);
            let minor = -1_500 - i64::from(on.day()) * 137 - i64::from(month.number()) * 41;
            lines.push((on.to_iso_string(), minor, "GREENWAY SUPERMARKET 112"));
        }
        let rent = month.day_or_last(31);
        lines.push((rent.to_iso_string(), -90_000, "HILLSIDE LETTINGS"));
    }
    let lines: Vec<(&str, i64, &str)> = lines
        .iter()
        .map(|(on, minor, payee)| (on.as_str(), *minor, *payee))
        .collect();
    import(&ledger, everyday, &lines);

    let found = suggested(&ledger);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].history.payee, "HILLSIDE LETTINGS");
    assert_eq!(found[0].history.payments, 35);
}
