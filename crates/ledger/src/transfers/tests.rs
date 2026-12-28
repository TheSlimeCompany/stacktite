use rusqlite::types::Value;
use stacktite_core::{Account, AccountKind, Currency, Date, Fingerprint, Money};

use super::*;
use crate::transactions::{find_transaction, insert_transactions};
use crate::{CategoryFilter, CategoryId, StoredTransaction, TempLedger, TransactionFilter};

pub(crate) fn create_account(ledger: &Ledger, name: &str, code: &str) -> AccountId {
    let currency = Currency::new(code).unwrap();
    let account = Account::new(name, AccountKind::Current, currency, None).unwrap();
    ledger.create_account(&account).unwrap()
}

pub(crate) fn add(ledger: &Ledger, account: AccountId, posted: &str, minor: i64) -> TransactionId {
    ledger
        .write(|tx| {
            let newest: i64 =
                tx.query_row("SELECT coalesce(max(id), 0) FROM transactions", [], |row| {
                    row.get(0)
                })?;
            let row = stacktite_core::Transaction {
                posted: Date::from_iso(posted).unwrap(),
                amount: Money::from_minor(minor, find_account(tx, account)?.currency()),
                payee: "CARD PAYMENT".to_owned(),
                memo: None,
                fingerprint: Fingerprint::from_text(format!("synthetic {newest}|0")),
                bank_transaction_id: None,
            };
            Ok(insert_transactions(tx, account, None, &[row])?[0])
        })
        .unwrap()
}

pub(crate) fn row(ledger: &Ledger, id: TransactionId) -> StoredTransaction {
    ledger.read(|conn| find_transaction(conn, id)).unwrap()
}

fn side(ledger: &Ledger, id: TransactionId) -> (Option<AccountId>, Option<TransactionId>) {
    let side = row(ledger, id).transfer.expect("not in a transfer");
    (side.other_account, side.other_side)
}

fn transfer_of(ledger: &Ledger, id: TransactionId) -> TransferId {
    row(ledger, id).transfer.expect("not in a transfer").id
}

pub(crate) fn categorise(ledger: &Ledger, id: TransactionId, category: usize) -> CategoryId {
    let category = ledger.list_categories().unwrap().1[category].id;
    ledger.set_category(&[id], Some(category)).unwrap();
    category
}

pub(crate) fn delete_account(ledger: &Ledger, account: AccountId) {
    let contents = ledger.account_details(account).unwrap().1.contents;
    ledger.delete_account(account, &contents).unwrap();
}

pub(crate) fn everything(ledger: &Ledger) -> Vec<Vec<Value>> {
    ledger
        .read(|conn| {
            let mut rows = Vec::new();
            for table in [
                "accounts",
                "categories",
                "dismissed_transfers",
                "imports",
                "recurring_payments",
                "rules",
                "transactions",
                "transfers",
            ] {
                let mut statement =
                    conn.prepare(&format!("SELECT '{table}', * FROM {table} ORDER BY 2, 3"))?;
                let columns = statement.column_count();
                let found = statement.query_map([], |row| {
                    (0..columns).map(|column| row.get(column)).collect()
                })?;
                rows.extend(found.collect::<rusqlite::Result<Vec<_>>>()?);
            }
            Ok(rows)
        })
        .unwrap()
}

pub(crate) fn assert_every_transfer_is_sound(ledger: &Ledger) {
    for (broken, sql) in [
        (
            "a transfer without a side",
            "SELECT count(*) FROM transfers f
             WHERE NOT EXISTS (SELECT 1 FROM transactions t WHERE t.transfer_id = f.id)",
        ),
        (
            "a two-sided transfer that names an account",
            "SELECT count(*) FROM transfers f
             WHERE f.other_account_id IS NOT NULL
               AND (SELECT count(*) FROM transactions t WHERE t.transfer_id = f.id) > 1",
        ),
        (
            "a transfer that names its own account",
            "SELECT count(*) FROM transfers f JOIN transactions t ON t.transfer_id = f.id
             WHERE t.account_id = f.other_account_id",
        ),
        (
            "a transfer with more than two sides, or two that don't belong together",
            "SELECT count(*) FROM (
                 SELECT 1 FROM transactions WHERE transfer_id IS NOT NULL
                 GROUP BY transfer_id
                 HAVING count(*) > 2
                     OR (count(*) = 2 AND (
                         count(DISTINCT account_id) <> 2
                         OR min(amount_minor) >= 0 OR max(amount_minor) <= 0
                     ))
             )",
        ),
        (
            "a side with a category",
            "SELECT count(*) FROM transactions
             WHERE transfer_id IS NOT NULL AND category_id IS NOT NULL",
        ),
        (
            "a row that refers to a missing one",
            "SELECT count(*) FROM pragma_foreign_key_check",
        ),
    ] {
        let found: i64 = ledger
            .read(|conn| Ok(conn.query_row(sql, [], |row| row.get(0))?))
            .unwrap();
        assert_eq!(found, 0, "{broken}");
    }
}

struct CardPayment {
    ledger: Ledger,
    everyday: AccountId,
    card: AccountId,
    out: TransactionId,
    into: TransactionId,
}

fn a_card_payment_in(ledger: Ledger) -> CardPayment {
    let everyday = create_account(&ledger, "Everyday", "GBP");
    let card = create_account(&ledger, "Card", "GBP");
    let out = add(&ledger, everyday, "2026-12-04", -10_000);
    let into = add(&ledger, card, "2026-12-07", 10_000);
    CardPayment {
        ledger,
        everyday,
        card,
        out,
        into,
    }
}

fn a_card_payment() -> CardPayment {
    a_card_payment_in(Ledger::open_in_memory().unwrap())
}

#[test]
fn a_transfer_id_is_shown_as_a_plain_number_and_never_used_again() {
    let CardPayment { ledger, out, .. } = a_card_payment();
    ledger.mark_transfers(&[out], None).unwrap();
    let first = transfer_of(&ledger, out);
    ledger.unmark_transfers(&[out]).unwrap();
    ledger.mark_transfers(&[out], None).unwrap();
    assert_eq!(first.to_string(), "1");
    assert!(transfer_of(&ledger, out) > first);
}

#[test]
fn marking_makes_a_one_sided_transfer_and_clears_the_category() {
    let file = TempLedger::new();
    for ledger in [file.ledger.clone(), Ledger::open_in_memory().unwrap()] {
        let CardPayment { ledger, out, .. } = a_card_payment_in(ledger);
        let category = categorise(&ledger, out, 5);
        let before = ledger.revision().unwrap();

        let change = ledger.mark_transfers(&[out], None).unwrap();

        assert_ne!(ledger.revision().unwrap(), before);
        assert_eq!(side(&ledger, out), (None, None));
        assert_eq!(row(&ledger, out).category, None);
        let cleared: Vec<_> = change.categories_cleared().collect();
        assert_eq!(cleared, [(out, category)]);
        assert_eq!(change.accounts_named_before().count(), 0);
        assert_every_transfer_is_sound(&ledger);
    }
}

#[test]
fn the_other_accounts_name_can_be_added_changed_removed_and_put_back() {
    let CardPayment {
        ledger, card, out, ..
    } = a_card_payment();
    let euros = create_account(&ledger, "Euros", "EUR");
    ledger.mark_transfers(&[out], Some(card)).unwrap();
    let id = transfer_of(&ledger, out);
    let mut named = Some(card);
    for other_account in [Some(euros), None, Some(card), Some(card)] {
        let before = everything(&ledger);
        let change = ledger.mark_transfers(&[out], other_account).unwrap();
        assert_eq!(
            row(&ledger, out).transfer,
            Some(TransferSide {
                id,
                other_account,
                other_side: None
            })
        );
        let named_before: Vec<_> = change.accounts_named_before().collect();
        let expected: Vec<_> = named.map(|named| (out, named)).into_iter().collect();
        assert_eq!(named_before, expected);
        assert_every_transfer_is_sound(&ledger);

        ledger.undo_change(&change).unwrap();
        assert_eq!(everything(&ledger), before);
        ledger.mark_transfers(&[out], other_account).unwrap();
        named = other_account;
    }
}

#[test]
fn a_mark_that_breaks_a_rule_is_refused_and_changes_nothing() {
    let CardPayment {
        ledger,
        everyday,
        out,
        ..
    } = a_card_payment();
    let before = everything(&ledger);

    let own = ledger.mark_transfers(&[out], Some(everyday));
    assert!(
        matches!(own, Err(Error::TransferNamesItsOwnAccount)),
        "{own:?}"
    );
    let missing = AccountId(404);
    let unknown = ledger.mark_transfers(&[out], Some(missing));
    assert!(
        matches!(unknown, Err(Error::UnknownAccount(id)) if id == missing),
        "{unknown:?}"
    );
    let missing = TransactionId(404);
    let unknown = ledger.mark_transfers(&[missing], None);
    assert!(
        matches!(unknown, Err(Error::UnknownTransaction(id)) if id == missing),
        "{unknown:?}"
    );
    assert_eq!(everything(&ledger), before);
}

#[test]
fn linking_makes_a_two_sided_transfer_whichever_side_is_given_first() {
    let linked = [true, false].map(|out_first| {
        let CardPayment {
            ledger,
            everyday,
            card,
            out,
            into,
        } = a_card_payment();
        let categories = [(out, 5), (into, 2)].map(|(id, n)| (id, categorise(&ledger, id, n)));
        let (one, other) = if out_first { (out, into) } else { (into, out) };

        let change = ledger.link_transfer(one, other).unwrap();

        assert_eq!(side(&ledger, out), (Some(card), Some(into)));
        assert_eq!(side(&ledger, into), (Some(everyday), Some(out)));
        assert_eq!(transfer_of(&ledger, out), transfer_of(&ledger, into));
        let cleared: Vec<_> = change.categories_cleared().collect();
        assert_eq!(cleared, categories);
        assert_every_transfer_is_sound(&ledger);
        (change, everything(&ledger))
    });
    assert_eq!(linked[0], linked[1]);
}

#[test]
fn the_list_shows_the_transfer_of_every_row_on_every_page() {
    let CardPayment {
        ledger,
        everyday,
        card,
        out,
        into,
    } = a_card_payment();
    let alone = add(&ledger, card, "2026-12-08", -500);
    let plain = add(&ledger, card, "2026-12-09", -700);
    ledger.link_transfer(out, into).unwrap();
    ledger.mark_transfers(&[alone], Some(everyday)).unwrap();

    let mut shown = Vec::new();
    let mut after = None;
    loop {
        let (_, page) = ledger
            .list_transactions(&TransactionFilter::everything(), after, 1)
            .unwrap();
        shown.extend(page.transactions);
        after = page.next;
        if after.is_none() {
            break;
        }
    }

    let sides: Vec<_> = shown
        .iter()
        .map(|row| {
            let side = row
                .transfer
                .map(|side| (side.other_account, side.other_side));
            (row.id, side)
        })
        .collect();
    assert_eq!(
        sides,
        [
            (plain, None),
            (alone, Some((Some(everyday), None))),
            (into, Some((Some(everyday), Some(out)))),
            (out, Some((Some(card), Some(into)))),
        ]
    );
}

#[test]
fn linking_a_marked_transaction_keeps_its_transfer_and_replaces_the_account_it_named() {
    for marked_is_out in [true, false] {
        let CardPayment {
            ledger, out, into, ..
        } = a_card_payment();
        let elsewhere = create_account(&ledger, "Elsewhere", "GBP");
        let (marked, other) = if marked_is_out {
            (out, into)
        } else {
            (into, out)
        };
        ledger.mark_transfers(&[marked], Some(elsewhere)).unwrap();
        let kept = transfer_of(&ledger, marked);

        let change = ledger.link_transfer(out, into).unwrap();

        assert_eq!([out, into].map(|id| transfer_of(&ledger, id)), [kept; 2]);
        let others_account = row(&ledger, other).account;
        assert_eq!(side(&ledger, marked), (Some(others_account), Some(other)));
        let named_before: Vec<_> = change.accounts_named_before().collect();
        assert_eq!(named_before, [(marked, elsewhere)]);
        assert_every_transfer_is_sound(&ledger);
    }
}

#[test]
fn linking_two_marked_transactions_keeps_the_transfer_with_the_lower_id() {
    for out_marked_first in [true, false] {
        let CardPayment {
            ledger,
            everyday,
            card,
            out,
            into,
        } = a_card_payment();
        let mut marks = [(out, card), (into, everyday)];
        if !out_marked_first {
            marks.reverse();
        }
        for (id, named) in marks {
            ledger.mark_transfers(&[id], Some(named)).unwrap();
        }
        let [kept, merged] = marks.map(|(id, _)| transfer_of(&ledger, id));
        assert!(kept < merged);

        ledger.link_transfer(out, into).unwrap();

        assert_eq!([out, into].map(|id| transfer_of(&ledger, id)), [kept; 2]);
        assert_every_transfer_is_sound(&ledger);
    }
}

#[test]
fn different_amounts_and_two_currencies_can_be_linked_by_hand_and_stay_as_they_were() {
    let ledger = Ledger::open_in_memory().unwrap();
    let everyday = create_account(&ledger, "Everyday", "GBP");
    let out = add(&ledger, everyday, "2026-12-01", -10_000);
    for (name, code, minor) in [
        ("Savings", "GBP", 9_900),
        ("Tokyo", "JPY", 19_500),
        ("Kuwait", "KWD", 38_250),
    ] {
        let other = create_account(&ledger, name, code);
        let into = add(&ledger, other, "2026-12-24", minor);
        let before = [out, into].map(|id| row(&ledger, id).transaction);

        ledger.link_transfer(out, into).unwrap();

        assert_eq!(side(&ledger, out), (Some(other), Some(into)));
        assert_eq!([out, into].map(|id| row(&ledger, id).transaction), before);
        assert_every_transfer_is_sound(&ledger);
        ledger.unmark_transfers(&[out]).unwrap();
    }
}

#[test]
fn the_most_negative_amount_can_be_marked_and_linked() {
    let CardPayment {
        ledger,
        everyday,
        into,
        ..
    } = a_card_payment();
    let huge = add(&ledger, everyday, "2026-12-07", i64::MIN);
    ledger.link_transfer(into, huge).unwrap();
    assert_eq!(side(&ledger, huge).1, Some(into));
    ledger.unmark_transfers(&[huge]).unwrap();
    ledger.mark_transfers(&[huge], None).unwrap();
    assert_every_transfer_is_sound(&ledger);
}

#[test]
fn a_link_that_breaks_a_rule_is_refused_and_changes_nothing() {
    let CardPayment {
        ledger,
        everyday,
        card,
        out,
        into,
    } = a_card_payment();
    let refund = add(&ledger, everyday, "2026-12-05", 10_000);
    let bill = add(&ledger, card, "2026-12-05", -10_000);
    let nothing = add(&ledger, card, "2026-12-05", 0);
    let before = everything(&ledger);
    let refused = |one, other, expected: fn(&Error) -> bool| {
        for (one, other) in [(one, other), (other, one)] {
            let error = ledger.link_transfer(one, other).unwrap_err();
            assert!(expected(&error), "{error:?}");
            assert_eq!(everything(&ledger), before);
        }
    };
    refused(out, refund, |error| {
        matches!(error, Error::TransferWithinOneAccount)
    });
    refused(out, out, |error| {
        matches!(error, Error::TransferWithinOneAccount)
    });
    refused(out, bill, |error| matches!(error, Error::TransferOneWay));
    refused(refund, into, |error| matches!(error, Error::TransferOneWay));
    refused(out, nothing, |error| {
        matches!(error, Error::TransferOfNothing)
    });
    refused(refund, nothing, |error| {
        matches!(error, Error::TransferOfNothing)
    });
    refused(out, TransactionId(404), |error| {
        matches!(error, Error::UnknownTransaction(TransactionId(404)))
    });
}

#[test]
fn a_zero_amount_can_be_marked_but_not_linked() {
    let CardPayment {
        ledger, card, out, ..
    } = a_card_payment();
    let nothing = add(&ledger, card, "2026-12-04", 0);
    ledger.mark_transfers(&[nothing], None).unwrap();
    assert_eq!(side(&ledger, nothing), (None, None));
    let refused = ledger.link_transfer(nothing, out);
    assert!(
        matches!(refused, Err(Error::TransferOfNothing)),
        "{refused:?}"
    );
    assert_every_transfer_is_sound(&ledger);
}

#[test]
fn a_side_of_a_two_sided_transfer_cannot_be_marked_or_linked_again_until_the_mark_is_off() {
    let CardPayment {
        ledger,
        everyday,
        card,
        out,
        into,
    } = a_card_payment();
    let free_in = add(&ledger, card, "2026-12-07", 10_000);
    let free_out = add(&ledger, everyday, "2026-12-07", -10_000);
    ledger.link_transfer(out, into).unwrap();
    let before = everything(&ledger);
    for refused in [
        ledger.mark_transfers(&[out], None),
        ledger.mark_transfers(&[into], Some(everyday)),
        ledger.link_transfer(out, free_in),
        ledger.link_transfer(free_out, into),
        ledger.link_transfer(out, into),
    ] {
        assert!(
            matches!(refused, Err(Error::TransferAlreadyLinked)),
            "{refused:?}"
        );
    }
    assert_eq!(everything(&ledger), before);

    ledger.unmark_transfers(&[out]).unwrap();
    ledger.link_transfer(out, free_in).unwrap();
    assert_every_transfer_is_sound(&ledger);
}

#[test]
fn a_category_is_refused_on_a_side_and_clearing_it_changes_nothing() {
    let CardPayment {
        ledger,
        everyday,
        out,
        into,
        ..
    } = a_card_payment();
    let alone = add(&ledger, everyday, "2026-12-01", -5);
    ledger.link_transfer(out, into).unwrap();
    ledger.mark_transfers(&[alone], None).unwrap();
    let category = ledger.list_categories().unwrap().1[0].id;
    let before = everything(&ledger);
    for id in [out, into, alone] {
        let refused = ledger.set_category(&[id], Some(category));
        assert!(
            matches!(refused, Err(Error::TransferHasNoCategory)),
            "{refused:?}"
        );
        ledger.set_category(&[id], None).unwrap();
        assert_eq!(everything(&ledger), before);
    }
}

#[test]
fn a_side_is_never_listed_as_uncategorised() {
    let CardPayment {
        ledger, out, into, ..
    } = a_card_payment();
    let uncategorised = TransactionFilter {
        category: Some(CategoryFilter::Uncategorised),
        ..TransactionFilter::everything()
    };
    let shown = || -> Vec<TransactionId> {
        let (_, page) = ledger.list_transactions(&uncategorised, None, 10).unwrap();
        let (_, totals) = ledger.transaction_totals(&uncategorised).unwrap();
        assert_eq!(totals.transactions, page.transactions.len());
        page.transactions.iter().map(|row| row.id).collect()
    };
    assert_eq!(shown(), [into, out]);
    ledger.mark_transfers(&[out], None).unwrap();
    assert_eq!(shown(), [into]);
    ledger.link_transfer(out, into).unwrap();
    assert_eq!(shown(), []);
    ledger.unmark_transfers(&[out]).unwrap();
    assert_eq!(shown(), [into, out]);
}

#[test]
fn an_accounts_money_in_and_out_and_every_balance_count_transfers() {
    let CardPayment {
        ledger,
        everyday,
        card,
        out,
        into,
    } = a_card_payment();
    let figures = || {
        (
            [everyday, card].map(|id| ledger.account_figures(id, None).unwrap().1),
            ledger.list_account_balances().unwrap().1,
        )
    };
    let before = figures();
    ledger.link_transfer(out, into).unwrap();
    assert_eq!(figures(), before);
}

#[test]
fn taking_the_mark_off_leaves_both_transactions_uncategorised_and_decided_by_hand() {
    for from_out in [true, false] {
        let CardPayment {
            ledger, out, into, ..
        } = a_card_payment();
        let expected = [out, into].map(|id| StoredTransaction {
            set_by: Some(SetBy::Hand),
            ..row(&ledger, id)
        });
        categorise(&ledger, out, 5);
        ledger.link_transfer(out, into).unwrap();

        let change = ledger
            .unmark_transfers(&[if from_out { out } else { into }])
            .unwrap();

        assert_eq!([out, into].map(|id| row(&ledger, id)), expected);
        assert_eq!(change.categories_cleared().count(), 0);
        assert_every_transfer_is_sound(&ledger);
    }
}

#[test]
fn taking_the_mark_off_a_transaction_that_has_none_is_refused() {
    let CardPayment { ledger, out, .. } = a_card_payment();
    let refused = ledger.unmark_transfers(&[out]);
    assert!(matches!(refused, Err(Error::NotATransfer)), "{refused:?}");
    let refused = ledger.unmark_transfers(&[TransactionId(404)]);
    assert!(
        matches!(refused, Err(Error::UnknownTransaction(_))),
        "{refused:?}"
    );
}

#[test]
fn undoing_a_link_brings_back_the_categories_and_marks_it_replaced() {
    let CardPayment {
        ledger,
        everyday,
        out,
        into,
        ..
    } = a_card_payment();
    let elsewhere = create_account(&ledger, "Elsewhere", "GBP");
    categorise(&ledger, out, 5);
    ledger.mark_transfers(&[into], Some(elsewhere)).unwrap();
    let before = everything(&ledger);
    let change = ledger.link_transfer(out, into).unwrap();
    ledger.undo_change(&change).unwrap();
    assert_eq!(everything(&ledger), before);

    ledger.mark_transfers(&[out], Some(elsewhere)).unwrap();
    ledger.mark_transfers(&[into], Some(everyday)).unwrap();
    let ids = [into, out].map(|id| transfer_of(&ledger, id));
    let sides = [into, out].map(|id| side(&ledger, id));
    let change = ledger.link_transfer(out, into).unwrap();

    ledger.undo_change(&change).unwrap();

    assert_eq!([into, out].map(|id| side(&ledger, id)), sides);
    assert_eq!(transfer_of(&ledger, into), ids[0]);
    assert!(transfer_of(&ledger, out) > ids[1], "an id was used again");
    assert_every_transfer_is_sound(&ledger);
}

#[test]
fn undoing_an_unmark_brings_the_transfer_back_and_removes_only_its_own_dismissal() {
    let CardPayment {
        ledger,
        everyday,
        card,
        out,
        into,
    } = a_card_payment();
    let pair = Pair {
        money_out: out,
        money_in: into,
    };
    let is_dismissed = || {
        ledger
            .read(|conn| suggestions::is_dismissed(conn, pair))
            .unwrap()
    };
    ledger.link_transfer(out, into).unwrap();
    let change = ledger.unmark_transfers(&[into]).unwrap();
    assert!(is_dismissed());
    ledger.undo_change(&change).unwrap();
    assert_eq!(side(&ledger, out), (Some(card), Some(into)));
    assert!(!is_dismissed());

    ledger.unmark_transfers(&[into]).unwrap();
    ledger.link_transfer(out, into).unwrap();
    let change = ledger.unmark_transfers(&[into]).unwrap();
    ledger.undo_change(&change).unwrap();
    assert_eq!(side(&ledger, out), (Some(card), Some(into)));
    assert!(is_dismissed(), "the pair was dismissed before the change");

    let alone = add(&ledger, card, "2026-12-20", -5);
    ledger.mark_transfers(&[alone], Some(everyday)).unwrap();
    let change = ledger.unmark_transfers(&[alone]).unwrap();
    ledger.undo_change(&change).unwrap();
    assert_eq!(side(&ledger, alone), (Some(everyday), None));
    assert_every_transfer_is_sound(&ledger);
}

type Changing = fn(&CardPayment) -> Change;
type Since = fn(&Ledger, &CardPayment);

fn linked(payment: &CardPayment) -> Change {
    let CardPayment {
        ledger, out, into, ..
    } = payment;
    ledger.link_transfer(*out, *into).unwrap()
}

fn marked(payment: &CardPayment) -> Change {
    payment.ledger.mark_transfers(&[payment.out], None).unwrap()
}

fn name_removed(payment: &CardPayment) -> Change {
    let named = Some(payment.card);
    payment
        .ledger
        .mark_transfers(&[payment.out], named)
        .unwrap();
    marked(payment)
}

fn unlinked(payment: &CardPayment) -> Change {
    linked(payment);
    payment.ledger.unmark_transfers(&[payment.out]).unwrap()
}

#[test]
fn an_undo_is_refused_once_anything_it_would_touch_has_changed() {
    let unmark: Since = |ledger, payment| {
        ledger.unmark_transfers(&[payment.out]).unwrap();
    };
    let delete_card: Since = |ledger, payment| delete_account(ledger, payment.card);
    let cases: [(&str, Changing, Since); 13] = [
        ("a link whose mark was taken off", linked, unmark),
        ("a link whose other side was deleted", linked, delete_card),
        (
            "a link whose old category was deleted",
            linked,
            |ledger, _| {
                let old = ledger.list_categories().unwrap().1[5].id;
                ledger.delete_category(old).unwrap();
            },
        ),
        ("a mark that was linked", marked, |ledger, payment| {
            ledger.link_transfer(payment.out, payment.into).unwrap();
        }),
        ("a mark given a name", marked, |ledger, payment| {
            let named = Some(payment.card);
            ledger.mark_transfers(&[payment.out], named).unwrap();
        }),
        ("a mark taken off", marked, unmark),
        (
            "a mark taken off and made again",
            marked,
            |ledger, payment| {
                ledger.unmark_transfers(&[payment.out]).unwrap();
                ledger.mark_transfers(&[payment.out], None).unwrap();
            },
        ),
        (
            "a mark taken off and given a category",
            marked,
            |ledger, payment| {
                ledger.unmark_transfers(&[payment.out]).unwrap();
                categorise(ledger, payment.out, 1);
            },
        ),
        (
            "a name whose account was deleted",
            name_removed,
            delete_card,
        ),
        (
            "a transaction categorised after its mark came off",
            unlinked,
            |ledger, payment| {
                categorise(ledger, payment.into, 1);
            },
        ),
        (
            "a transaction marked after its mark came off",
            unlinked,
            |ledger, payment| {
                ledger.mark_transfers(&[payment.into], None).unwrap();
            },
        ),
        (
            "a dismissal that was taken back",
            unlinked,
            |ledger, payment| {
                ledger
                    .restore_suggested_transfer(payment.out, payment.into)
                    .unwrap();
            },
        ),
        (
            "a side deleted after its mark came off",
            unlinked,
            delete_card,
        ),
    ];
    for (case, change, since) in cases {
        let app = TempLedger::new();
        let payment = a_card_payment_in(app.ledger.clone());
        categorise(&app.ledger, payment.out, 5);
        let change = change(&payment);
        since(&Ledger::open(&app.path).unwrap(), &payment);
        let before = everything(&app.ledger);

        let refused = app.ledger.undo_change(&change);

        assert!(
            matches!(refused, Err(Error::ChangeOutdated)),
            "{case}: {refused:?}"
        );
        assert_eq!(everything(&app.ledger), before, "{case}");
        assert_every_transfer_is_sound(&app.ledger);
    }
}

#[test]
fn a_change_can_be_undone_only_once() {
    let payment = a_card_payment();
    let ledger = &payment.ledger;
    categorise(ledger, payment.out, 5);
    let change = linked(&payment);
    ledger.undo_change(&change).unwrap();
    let before = everything(ledger);
    let again = ledger.undo_change(&change);
    assert!(matches!(again, Err(Error::ChangeOutdated)), "{again:?}");
    assert_eq!(everything(ledger), before);
}

#[test]
fn a_link_that_fails_part_way_leaves_everything_as_it_was() {
    let CardPayment {
        ledger, out, into, ..
    } = a_card_payment();
    ledger.mark_transfers(&[out], None).unwrap();
    ledger.mark_transfers(&[into], None).unwrap();
    ledger
        .write(|tx| {
            Ok(tx.execute_batch(
                "CREATE TRIGGER full BEFORE DELETE ON transfers
                 BEGIN SELECT RAISE(ABORT, 'the disk is full'); END",
            )?)
        })
        .unwrap();
    let before = everything(&ledger);
    let failed = ledger.link_transfer(out, into);
    assert!(matches!(failed, Err(Error::Sqlite(_))), "{failed:?}");
    assert_eq!(everything(&ledger), before);
}
