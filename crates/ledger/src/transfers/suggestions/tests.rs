use super::*;
use crate::transfers::tests::{
    add, assert_every_transfer_is_sound, categorise, create_account, delete_account, everything,
    row,
};
use crate::{AccountId, TempLedger};

fn pairs(ledger: &Ledger) -> Vec<(TransactionId, TransactionId)> {
    let (_, suggested) = ledger.suggested_transfers().unwrap();
    suggested
        .into_iter()
        .map(|suggested| (suggested.money_out.id, suggested.money_in.id))
        .collect()
}

fn two_accounts() -> (Ledger, AccountId, AccountId) {
    let ledger = Ledger::open_in_memory().unwrap();
    let everyday = create_account(&ledger, "Everyday", "GBP");
    let card = create_account(&ledger, "Card", "GBP");
    (ledger, everyday, card)
}

fn assert_no_longer_likely<T: std::fmt::Debug>(result: Result<T>) {
    assert!(matches!(result, Err(Error::SuggestedChanged)), "{result:?}");
}

#[test]
fn a_likely_pair_is_suggested_with_its_categories_and_nothing_is_stored() {
    let file = TempLedger::new();
    for ledger in [file.ledger.clone(), Ledger::open_in_memory().unwrap()] {
        let everyday = create_account(&ledger, "Everyday", "GBP");
        let card = create_account(&ledger, "Card", "GBP");
        assert_eq!(ledger.suggested_transfers().unwrap().1, []);
        let out = add(&ledger, everyday, "2026-12-04", -10_000);
        let into = add(&ledger, card, "2026-12-07", 10_000);
        let category = categorise(&ledger, out, 5);
        let before = everything(&ledger);

        let (revision, suggested) = ledger.suggested_transfers().unwrap();

        assert_eq!(revision, ledger.revision().unwrap());
        assert_eq!(
            suggested,
            [SuggestedTransfer {
                money_out: row(&ledger, out),
                money_in: row(&ledger, into),
            }]
        );
        assert_eq!(suggested[0].money_out.category, Some(category));
        assert_eq!(everything(&ledger), before);
    }
}

#[test]
fn only_exact_opposites_in_two_accounts_of_one_currency_are_likely() {
    let (ledger, everyday, card) = two_accounts();
    let euros = create_account(&ledger, "Euros", "EUR");
    for (account, minor) in [
        (everyday, -10_000),
        (everyday, 10_000),
        (euros, 10_000),
        (card, 9_999),
        (card, 10_001),
        (card, 0),
        (everyday, 0),
        (everyday, i64::MIN),
        (card, i64::MIN),
        (card, i64::MAX),
    ] {
        add(&ledger, account, "2026-12-04", minor);
    }
    assert_eq!(pairs(&ledger), []);

    let largest = add(&ledger, everyday, "2026-12-04", -i64::MAX);
    let found = pairs(&ledger);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].0, largest);
}

#[test]
fn a_pair_is_likely_up_to_four_days_apart_in_either_order() {
    assert_eq!(MOST_DAYS_APART, 4);
    for (out_on, in_on, likely) in [
        ("2026-12-04", "2026-12-08", true),
        ("2026-12-08", "2026-12-04", true),
        ("2026-12-04", "2026-12-09", false),
        ("2026-12-09", "2026-12-04", false),
        ("2024-02-27", "2024-03-02", true),
        ("2026-02-26", "2026-03-02", true),
        ("2026-02-25", "2026-03-02", false),
        ("2026-12-29", "2027-01-02", true),
        ("9999-12-27", "9999-12-31", true),
        ("9999-12-31", "9999-12-28", true),
        ("9999-12-26", "9999-12-31", false),
        ("0001-01-01", "0001-01-05", true),
        ("0001-01-05", "0001-01-01", true),
        ("0001-01-06", "0001-01-01", false),
    ] {
        let (ledger, everyday, card) = two_accounts();
        let out = add(&ledger, everyday, out_on, -10_000);
        let into = add(&ledger, card, in_on, 10_000);
        let found = pairs(&ledger);
        assert_eq!(found.len(), usize::from(likely), "{out_on} {in_on}");
        if !likely {
            assert_no_longer_likely(ledger.accept_suggested_transfer(out, into));
        }
    }
}

#[test]
fn a_one_sided_transfer_is_suggested_only_with_the_account_it_names() {
    let (ledger, everyday, card) = two_accounts();
    let savings = create_account(&ledger, "Savings", "GBP");
    let out = add(&ledger, everyday, "2026-12-04", -10_000);
    let into = add(&ledger, card, "2026-12-07", 10_000);

    for (marked, right) in [(out, card), (into, everyday)] {
        ledger.mark_transfers(&[marked], None).unwrap();
        assert_eq!(pairs(&ledger), [(out, into)]);
        ledger.mark_transfers(&[marked], Some(right)).unwrap();
        assert_eq!(pairs(&ledger), [(out, into)]);
        ledger.mark_transfers(&[marked], Some(savings)).unwrap();
        assert_eq!(pairs(&ledger), []);
        assert_no_longer_likely(ledger.accept_suggested_transfer(out, into));
        ledger.unmark_transfers(&[marked]).unwrap();
    }

    ledger.mark_transfers(&[out], Some(card)).unwrap();
    ledger.mark_transfers(&[into], Some(everyday)).unwrap();
    ledger.accept_suggested_transfer(out, into).unwrap();
    assert_eq!(row(&ledger, out).transfer.unwrap().other_side, Some(into));
    assert_eq!(pairs(&ledger), []);
    assert_every_transfer_is_sound(&ledger);
}

#[test]
fn a_transaction_is_in_one_suggestion_and_the_closest_dates_win() {
    let (ledger, everyday, card) = two_accounts();
    let near = add(&ledger, everyday, "2026-12-05", -10_000);
    let far = add(&ledger, everyday, "2026-12-03", -10_000);
    let into = add(&ledger, card, "2026-12-06", 10_000);
    assert_eq!(pairs(&ledger), [(near, into)]);

    ledger.dismiss_suggested_transfer(near, into).unwrap();
    assert_eq!(pairs(&ledger), [(far, into)]);
}

#[test]
fn among_equally_close_pairs_the_earliest_money_out_and_then_the_lowest_ids_win() {
    let (ledger, everyday, card) = two_accounts();
    let later = add(&ledger, everyday, "2026-12-07", -10_000);
    let earlier = add(&ledger, everyday, "2026-12-05", -10_000);
    let into = add(&ledger, card, "2026-12-06", 10_000);
    assert_eq!(pairs(&ledger), [(earlier, into)]);
    ledger.dismiss_suggested_transfer(earlier, into).unwrap();
    assert_eq!(pairs(&ledger), [(later, into)]);

    let (ledger, everyday, card) = two_accounts();
    let outs = [(); 3].map(|()| add(&ledger, everyday, "2026-12-05", -10_000));
    let ins = [(); 2].map(|()| add(&ledger, card, "2026-12-05", 10_000));
    assert_eq!(pairs(&ledger), [(outs[1], ins[1]), (outs[0], ins[0])]);
}

#[test]
fn suggestions_are_listed_newest_first_by_the_later_of_their_two_dates() {
    let (ledger, everyday, card) = two_accounts();
    let pair = |out_on, in_on, minor: i64| {
        (
            add(&ledger, everyday, out_on, -minor),
            add(&ledger, card, in_on, minor),
        )
    };
    let middle = pair("2026-12-08", "2026-12-08", 100);
    let oldest = pair("2026-12-07", "2026-12-03", 200);
    let newest = pair("2026-12-06", "2026-12-10", 300);
    let added_after_middle = pair("2026-12-08", "2026-12-07", 400);
    assert_eq!(pairs(&ledger), [newest, added_after_middle, middle, oldest]);
}

#[test]
fn accepting_links_the_pair_and_undoing_it_puts_the_suggestion_back() {
    let (ledger, everyday, card) = two_accounts();
    let out = add(&ledger, everyday, "2026-12-04", -10_000);
    let into = add(&ledger, card, "2026-12-07", 10_000);
    let category = categorise(&ledger, out, 5);
    ledger.mark_transfers(&[into], Some(everyday)).unwrap();
    let before = everything(&ledger);
    let suggested = ledger.suggested_transfers().unwrap().1;
    assert_eq!(suggested.len(), 1);

    let change = ledger.accept_suggested_transfer(out, into).unwrap();

    let cleared: Vec<_> = change.categories_cleared().collect();
    assert_eq!(cleared, [(out, category)]);
    assert_eq!(row(&ledger, out).transfer.unwrap().other_side, Some(into));
    assert_eq!(pairs(&ledger), []);

    ledger.undo_change(&change).unwrap();
    assert_eq!(everything(&ledger), before);
    assert_eq!(ledger.suggested_transfers().unwrap().1, suggested);
}

#[test]
fn accepting_or_dismissing_a_pair_that_is_not_likely_is_refused_and_stores_nothing() {
    let app = TempLedger::new();
    let ledger = &app.ledger;
    let elsewhere = Ledger::open(&app.path).unwrap();
    let everyday = create_account(ledger, "Everyday", "GBP");
    let card = create_account(ledger, "Card", "GBP");
    let out = add(ledger, everyday, "2026-12-04", -10_000);
    let other_out = add(ledger, everyday, "2026-12-05", -10_000);
    let into = add(ledger, card, "2026-12-07", 10_000);
    let refused = |money_out, money_in| {
        let before = everything(ledger);
        assert_no_longer_likely(ledger.accept_suggested_transfer(money_out, money_in));
        assert_no_longer_likely(ledger.dismiss_suggested_transfer(money_out, money_in));
        assert_eq!(everything(ledger), before);
    };

    refused(into, out);
    refused(out, other_out);
    refused(out, out);

    elsewhere.link_transfer(other_out, into).unwrap();
    refused(out, into);
    refused(other_out, into);
    elsewhere.unmark_transfers(&[into]).unwrap();

    elsewhere.dismiss_suggested_transfer(out, into).unwrap();
    assert_no_longer_likely(ledger.accept_suggested_transfer(out, into));
    elsewhere.restore_suggested_transfer(out, into).unwrap();
    assert_eq!(pairs(ledger), [(out, into)]);

    delete_account(&elsewhere, card);
    refused(out, into);
}

#[test]
fn a_dismissed_pair_stays_away_until_it_is_restored() {
    let (ledger, everyday, card) = two_accounts();
    let out = add(&ledger, everyday, "2026-12-04", -10_000);
    let into = add(&ledger, card, "2026-12-07", 10_000);
    let before = everything(&ledger);

    let change = ledger.dismiss_suggested_transfer(out, into).unwrap();
    assert!(!change.is_empty());
    assert_eq!(pairs(&ledger), []);
    let dismissed = everything(&ledger);
    let again = ledger.dismiss_suggested_transfer(out, into).unwrap();
    assert!(again.is_empty());
    assert_eq!(everything(&ledger), dismissed);

    ledger.undo_change(&change).unwrap();
    assert_eq!(everything(&ledger), before);
    assert_eq!(pairs(&ledger), [(out, into)]);
    let undone = ledger.undo_change(&change);
    assert!(matches!(undone, Err(Error::ChangeOutdated)), "{undone:?}");

    for _ in 0..2 {
        ledger.restore_suggested_transfer(out, into).unwrap();
        assert_eq!(everything(&ledger), before);
        assert_eq!(pairs(&ledger), [(out, into)]);
    }
}

#[test]
fn each_side_of_a_dismissed_pair_can_be_suggested_with_another_and_the_pair_linked_by_hand() {
    let (ledger, everyday, card) = two_accounts();
    let out = add(&ledger, everyday, "2026-12-04", -10_000);
    let into = add(&ledger, card, "2026-12-07", 10_000);
    ledger.dismiss_suggested_transfer(out, into).unwrap();
    let other = add(&ledger, card, "2026-12-08", 10_000);
    assert_eq!(pairs(&ledger), [(out, other)]);
    ledger.link_transfer(out, into).unwrap();
    assert_eq!(row(&ledger, out).transfer.unwrap().other_side, Some(into));
}

#[test]
fn taking_the_mark_off_a_linked_pair_keeps_it_from_being_suggested_again() {
    let (ledger, everyday, card) = two_accounts();
    let out = add(&ledger, everyday, "2026-12-04", -10_000);
    let into = add(&ledger, card, "2026-12-07", 10_000);
    ledger.accept_suggested_transfer(out, into).unwrap();
    ledger.unmark_transfers(&[into]).unwrap();
    assert_eq!(pairs(&ledger), []);
    ledger.restore_suggested_transfer(out, into).unwrap();
    assert_eq!(pairs(&ledger), [(out, into)]);

    ledger.mark_transfers(&[out], None).unwrap();
    ledger.unmark_transfers(&[out]).unwrap();
    assert_eq!(
        pairs(&ledger),
        [(out, into)],
        "a one-sided transfer has no pair to dismiss"
    );
}

#[test]
fn likely_pairs_are_found_through_indexes() {
    let ledger = Ledger::open_in_memory().unwrap();
    for (only, seek) in [
        ("", "amount_minor=? AND posted>? AND posted<?"),
        ("AND o.id = 1 AND i.id = 2", "rowid=?"),
    ] {
        let plan: Vec<String> = ledger
            .read(|conn| {
                let sql = format!("EXPLAIN QUERY PLAN {}", likely_pairs(only));
                let mut statement = conn.prepare(&sql)?;
                let rows = statement.query_map([], |row| row.get(3))?;
                Ok(rows.collect::<rusqlite::Result<_>>()?)
            })
            .unwrap();
        assert!(
            plan.iter()
                .all(|step| step.starts_with("SEARCH") || step.contains("SUBQUERY")),
            "{plan:?}"
        );
        assert!(
            plan.iter()
                .any(|step| step.starts_with("SEARCH o ") && step.contains(seek)),
            "{plan:?}"
        );
    }
}
