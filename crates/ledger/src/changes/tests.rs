use stacktite_core::{CategoryKind, CategoryName, Currency, Money, MonthlyTarget};

use super::*;
use crate::transfers::tests::{
    add, assert_every_transfer_is_sound, categorise, create_account, delete_account, everything,
    row,
};
use crate::{StoredTransaction, TempLedger};

fn category_named(ledger: &Ledger, name: &str) -> CategoryId {
    let (_, categories) = ledger.list_categories().unwrap();
    categories
        .iter()
        .find(|stored| stored.category.name.as_str() == name)
        .unwrap_or_else(|| panic!("no category named {name}"))
        .id
}

fn payments(ledger: &Ledger, account: AccountId, count: usize) -> Vec<TransactionId> {
    (0..count)
        .map(|n| add(ledger, account, &format!("2026-11-{:02}", n % 28 + 1), -100))
        .collect()
}

fn commits(ledger: &Ledger) -> u64 {
    ledger.revision().unwrap().own_commits
}

fn category_of(ledger: &Ledger, id: TransactionId) -> Option<CategoryId> {
    row(ledger, id).category
}

fn pets() -> CategoryName {
    CategoryName::new("Pets").unwrap()
}

#[test]
fn setting_five_hundred_rows_is_one_write_and_one_undo_puts_each_back() {
    let file = TempLedger::new();
    for ledger in [file.ledger.clone(), Ledger::open_in_memory().unwrap()] {
        let everyday = create_account(&ledger, "Everyday", "GBP");
        let ids = payments(&ledger, everyday, 500);
        for (n, id) in ids.iter().enumerate().filter(|(n, _)| n % 3 != 0) {
            categorise(&ledger, *id, n % 5);
        }
        let groceries = category_named(&ledger, "Groceries");
        let before = everything(&ledger);
        let writes = commits(&ledger);

        let change = ledger.set_category(&ids, Some(groceries)).unwrap();

        assert_eq!(commits(&ledger), writes + 1);
        assert!(
            ids.iter()
                .all(|&id| category_of(&ledger, id) == Some(groceries))
        );
        ledger.undo_change(&change).unwrap();
        assert_eq!(commits(&ledger), writes + 2);
        assert_eq!(everything(&ledger), before);
    }
}

#[test]
fn a_row_that_already_had_the_category_is_no_part_of_the_change() {
    let ledger = Ledger::open_in_memory().unwrap();
    let everyday = create_account(&ledger, "Everyday", "GBP");
    let ids = payments(&ledger, everyday, 2);
    let bills = category_named(&ledger, "Bills");
    ledger.set_category(&ids[..1], Some(bills)).unwrap();

    let change = ledger.set_category(&ids, Some(bills)).unwrap();
    assert_eq!(change.transactions().collect::<Vec<_>>(), ids[1..]);
    assert!(!change.is_empty());

    let income = category_named(&ledger, "Income");
    ledger.set_category(&ids[..1], Some(income)).unwrap();
    ledger.undo_change(&change).unwrap();
    assert_eq!(category_of(&ledger, ids[0]), Some(income));
    assert_eq!(category_of(&ledger, ids[1]), None);

    let nothing = ledger.set_category(&ids[..1], Some(income)).unwrap();
    assert!(nothing.is_empty());
}

#[test]
fn a_row_given_twice_is_put_back_to_what_it_was() {
    let ledger = Ledger::open_in_memory().unwrap();
    let everyday = create_account(&ledger, "Everyday", "GBP");
    let id = payments(&ledger, everyday, 1)[0];
    let bills = categorise(&ledger, id, 0);
    let income = category_named(&ledger, "Income");
    let change = ledger.set_category(&[id, id], Some(income)).unwrap();
    ledger.undo_change(&change).unwrap();
    assert_eq!(category_of(&ledger, id), Some(bills));
}

#[test]
fn one_side_of_a_transfer_among_the_rows_refuses_them_all() {
    let ledger = Ledger::open_in_memory().unwrap();
    let everyday = create_account(&ledger, "Everyday", "GBP");
    let ids = payments(&ledger, everyday, 3);
    ledger.mark_transfers(&ids[2..], None).unwrap();
    let before = everything(&ledger);
    let bills = category_named(&ledger, "Bills");

    let set = ledger.set_category(&ids, Some(bills));
    assert!(matches!(set, Err(Error::TransferHasNoCategory)), "{set:?}");
    let set = ledger.set_new_category(&ids, &pets());
    assert!(matches!(set, Err(Error::TransferHasNoCategory)), "{set:?}");
    assert_eq!(everything(&ledger), before);

    ledger.set_category(&ids, None).unwrap();
    assert_eq!(everything(&ledger), before);
}

#[test]
fn a_new_category_is_created_and_set_in_one_write_and_goes_with_its_undo() {
    let ledger = Ledger::open_in_memory().unwrap();
    let everyday = create_account(&ledger, "Everyday", "GBP");
    let ids = payments(&ledger, everyday, 3);
    categorise(&ledger, ids[1], 2);
    let before = everything(&ledger);
    let writes = commits(&ledger);

    let (created, change) = ledger.set_new_category(&ids, &pets()).unwrap();

    assert_eq!(commits(&ledger), writes + 1);
    assert_eq!(created.id, category_named(&ledger, "Pets"));
    assert!(
        ids.iter()
            .all(|&id| category_of(&ledger, id) == Some(created.id))
    );
    ledger.undo_change(&change).unwrap();
    assert_eq!(everything(&ledger), before);
}

#[test]
fn undoing_a_new_category_leaves_it_while_another_row_uses_it() {
    let ledger = Ledger::open_in_memory().unwrap();
    let everyday = create_account(&ledger, "Everyday", "GBP");
    let ids = payments(&ledger, everyday, 2);
    let (pets, change) = ledger.set_new_category(&ids[..1], &pets()).unwrap();
    ledger.set_category(&ids[1..], Some(pets.id)).unwrap();

    ledger.undo_change(&change).unwrap();

    assert_eq!(category_of(&ledger, ids[0]), None);
    assert_eq!(category_of(&ledger, ids[1]), Some(pets.id));
}

#[test]
fn undoing_a_new_category_leaves_it_once_it_has_a_target_another_name_or_another_kind() {
    type Since = fn(&Ledger, CategoryId);
    let cases: [(&str, Since); 3] = [
        ("given a target", |ledger, id| {
            let gbp = Currency::new("GBP").unwrap();
            let target = MonthlyTarget::new(Money::from_minor(5_000, gbp)).unwrap();
            ledger.set_category_target(id, Some(target)).unwrap();
        }),
        ("renamed", |ledger, id| {
            let name = CategoryName::new("Cats").unwrap();
            ledger.rename_category(id, &name).unwrap();
        }),
        ("made income", |ledger, id| {
            ledger.set_category_kind(id, CategoryKind::Income).unwrap();
        }),
    ];
    for (what, since) in cases {
        let ledger = Ledger::open_in_memory().unwrap();
        let everyday = create_account(&ledger, "Everyday", "GBP");
        let ids = payments(&ledger, everyday, 1);
        let (pets, change) = ledger.set_new_category(&ids, &pets()).unwrap();
        since(&ledger, pets.id);

        ledger.undo_change(&change).unwrap();

        assert_eq!(category_of(&ledger, ids[0]), None, "{what}");
        let (_, categories) = ledger.list_categories().unwrap();
        assert!(categories.iter().any(|c| c.id == pets.id), "{what}");
    }
}

#[test]
fn a_new_category_with_a_name_that_is_taken_changes_nothing() {
    let ledger = Ledger::open_in_memory().unwrap();
    let everyday = create_account(&ledger, "Everyday", "GBP");
    let ids = payments(&ledger, everyday, 2);
    let before = everything(&ledger);
    let taken = CategoryName::new("groceries").unwrap();
    let set = ledger.set_new_category(&ids, &taken);
    assert!(
        matches!(set, Err(Error::DuplicateCategoryName { .. })),
        "{set:?}"
    );
    assert_eq!(everything(&ledger), before);
}

#[test]
fn an_undo_is_refused_once_another_process_has_changed_a_row() {
    type Since = fn(&Ledger, TransactionId, AccountId);
    let cases: [(&str, Since); 5] = [
        ("given another category", |ledger, id, _| {
            categorise(ledger, id, 1);
        }),
        ("cleared", |ledger, id, _| {
            ledger.set_category(&[id], None).unwrap();
        }),
        ("marked as a transfer", |ledger, id, _| {
            ledger.mark_transfers(&[id], None).unwrap();
        }),
        ("deleted", |ledger, _, account| {
            delete_account(ledger, account)
        }),
        ("its old category deleted", |ledger, _, _| {
            let old = category_named(ledger, "Bills");
            ledger.delete_category(old).unwrap();
        }),
    ];
    for (what, since) in cases {
        let app = TempLedger::new();
        let everyday = create_account(&app.ledger, "Everyday", "GBP");
        let ids = payments(&app.ledger, everyday, 3);
        categorise(&app.ledger, ids[2], 0);
        let income = category_named(&app.ledger, "Income");
        let change = app.ledger.set_category(&ids, Some(income)).unwrap();

        let elsewhere = Ledger::open(&app.path).unwrap();
        since(&elsewhere, ids[1], everyday);
        let before = everything(&app.ledger);

        let undone = app.ledger.undo_change(&change);
        assert!(
            matches!(undone, Err(Error::ChangeOutdated)),
            "{what}: {undone:?}"
        );
        assert_eq!(everything(&app.ledger), before, "{what}");
    }
}

#[test]
fn several_marks_are_one_write_and_one_undo_puts_back_each_category() {
    let ledger = Ledger::open_in_memory().unwrap();
    let everyday = create_account(&ledger, "Everyday", "GBP");
    let savings = create_account(&ledger, "Savings", "GBP");
    let ids = payments(&ledger, everyday, 4);
    categorise(&ledger, ids[0], 3);
    ledger.mark_transfers(&ids[1..2], None).unwrap();
    let before = everything(&ledger);
    let writes = commits(&ledger);

    let change = ledger.mark_transfers(&ids, Some(savings)).unwrap();

    assert_eq!(commits(&ledger), writes + 1);
    let sides: BTreeSet<_> = ids
        .iter()
        .map(|&id| {
            let StoredTransaction {
                transfer, category, ..
            } = row(&ledger, id);
            let side = transfer.unwrap();
            assert_eq!((side.other_account, category), (Some(savings), None));
            side.id
        })
        .collect();
    assert_eq!(sides.len(), ids.len());
    assert_every_transfer_is_sound(&ledger);
    ledger.undo_change(&change).unwrap();
    assert_eq!(everything(&ledger), before);
}

#[test]
fn one_row_that_cannot_be_marked_refuses_them_all() {
    let ledger = Ledger::open_in_memory().unwrap();
    let everyday = create_account(&ledger, "Everyday", "GBP");
    let savings = create_account(&ledger, "Savings", "GBP");
    let out = add(&ledger, everyday, "2026-11-04", -100);
    let into = add(&ledger, savings, "2026-11-04", 100);
    let plain = add(&ledger, everyday, "2026-11-05", -300);
    let before = everything(&ledger);

    let own = ledger.mark_transfers(&[out, into], Some(savings));
    assert!(
        matches!(own, Err(Error::TransferNamesItsOwnAccount)),
        "{own:?}"
    );
    assert_eq!(everything(&ledger), before);

    ledger.link_transfer(out, into).unwrap();
    let before = everything(&ledger);
    let linked = ledger.mark_transfers(&[plain, out], None);
    assert!(
        matches!(linked, Err(Error::TransferAlreadyLinked)),
        "{linked:?}"
    );
    let unmarked = ledger.unmark_transfers(&[out, plain]);
    assert!(matches!(unmarked, Err(Error::NotATransfer)), "{unmarked:?}");
    assert_eq!(everything(&ledger), before);
}

#[test]
fn several_marks_come_off_at_once_even_both_sides_of_one_transfer() {
    let ledger = Ledger::open_in_memory().unwrap();
    let everyday = create_account(&ledger, "Everyday", "GBP");
    let savings = create_account(&ledger, "Savings", "GBP");
    let out = add(&ledger, everyday, "2026-11-04", -100);
    let into = add(&ledger, savings, "2026-11-04", 100);
    let alone = add(&ledger, everyday, "2026-11-05", -300);
    ledger.link_transfer(out, into).unwrap();
    ledger.mark_transfers(&[alone], Some(savings)).unwrap();
    let writes = commits(&ledger);

    let change = ledger.unmark_transfers(&[out, into, alone]).unwrap();

    assert_eq!(commits(&ledger), writes + 1);
    for id in [out, into, alone] {
        assert_eq!(row(&ledger, id).transfer, None);
    }
    assert!(ledger.suggested_transfers().unwrap().1.is_empty());

    ledger.undo_change(&change).unwrap();
    assert_every_transfer_is_sound(&ledger);
    assert_eq!(row(&ledger, out).transfer.unwrap().other_side, Some(into));
    let side = row(&ledger, alone).transfer.unwrap();
    assert_eq!((side.other_account, side.other_side), (Some(savings), None));
}

#[test]
fn a_change_of_a_transfers_name_alone_still_says_which_row_it_was() {
    let ledger = Ledger::open_in_memory().unwrap();
    let everyday = create_account(&ledger, "Everyday", "GBP");
    let savings = create_account(&ledger, "Savings", "GBP");
    let id = add(&ledger, everyday, "2026-11-04", -100);
    ledger.mark_transfers(&[id], None).unwrap();
    let change = ledger.mark_transfers(&[id], Some(savings)).unwrap();
    assert_eq!(change.transactions().collect::<Vec<_>>(), [id]);
    let again = ledger.mark_transfers(&[id], Some(savings)).unwrap();
    assert!(again.is_empty());
}
