use super::*;
use crate::transfers::tests::{add, create_account, everything};
use crate::{Error, MAX_PAGE_SIZE, TempLedger, TransactionFilter, TransactionId};

fn period(first: &str, last: &str) -> Period {
    Period::new(
        Date::from_iso(first).unwrap(),
        Date::from_iso(last).unwrap(),
    )
    .unwrap()
}

fn november() -> Option<Period> {
    Some(period("2026-11-01", "2026-11-30"))
}

fn read(ledger: &Ledger, period: Option<Period>) -> Review {
    ledger.review(period, 1_000).unwrap().1
}

fn ids(review: &Review) -> Vec<Vec<TransactionId>> {
    let ids = |item: &ToReview| match item {
        ToReview::Uncategorised(transaction) => vec![transaction.id],
        ToReview::Transfer(suggested) => vec![suggested.money_out.id, suggested.money_in.id],
    };
    review.oldest.iter().map(ids).collect()
}

fn counts(review: &Review) -> (usize, usize, usize) {
    (review.earlier, review.count, review.later)
}

#[test]
fn rows_with_no_category_are_listed_oldest_first_and_counted_around_the_period() {
    let file = TempLedger::new();
    for ledger in [file.ledger.clone(), Ledger::open_in_memory().unwrap()] {
        assert_eq!(read(&ledger, None), Review::default());
        let everyday = create_account(&ledger, "Everyday", "GBP");
        let days = [
            "2026-10-31",
            "2026-11-30",
            "2026-11-01",
            "2026-12-01",
            "2026-11-01",
        ];
        let rows = days.map(|day| add(&ledger, everyday, day, -100));
        let category = ledger.list_categories().unwrap().1[0].id;
        let done = add(&ledger, everyday, "2026-11-02", -100);
        ledger.set_category(&[done], Some(category)).unwrap();
        let transfer = add(&ledger, everyday, "2026-11-03", -100);
        ledger.mark_transfers(&[transfer], None).unwrap();

        let (revision, review) = ledger.review(november(), 1_000).unwrap();

        assert_eq!(revision, ledger.revision().unwrap());
        assert_eq!(ids(&review), [[rows[2]], [rows[4]], [rows[1]]]);
        assert_eq!(counts(&review), (1, 3, 1));
        assert_eq!(counts(&read(&ledger, None)), (0, 5, 0));
    }
}

#[test]
fn a_likely_pair_is_one_row_on_the_day_the_money_left_until_it_is_accepted() {
    let ledger = Ledger::open_in_memory().unwrap();
    let everyday = create_account(&ledger, "Everyday", "GBP");
    let card = create_account(&ledger, "Card", "GBP");
    let before = add(&ledger, everyday, "2026-11-04", -300);
    let into = add(&ledger, card, "2026-11-03", 10_000);
    let out = add(&ledger, everyday, "2026-11-05", -10_000);
    let after = add(&ledger, everyday, "2026-11-06", -300);
    let review = read(&ledger, november());
    assert_eq!(ids(&review), [vec![before], vec![out, into], vec![after]]);
    assert_eq!(review.count, 3);

    let change = ledger.accept_suggested_transfer(out, into).unwrap();
    let review = read(&ledger, november());
    assert_eq!(ids(&review), [[before], [after]]);
    assert_eq!(review.count, 2);
    ledger.undo_change(&change).unwrap();
    assert_eq!(read(&ledger, november()).count, 3);
}

#[test]
fn dismissing_a_pair_gives_back_the_sides_with_no_category_and_undoing_it_the_pair() {
    let ledger = Ledger::open_in_memory().unwrap();
    let everyday = create_account(&ledger, "Everyday", "GBP");
    let card = create_account(&ledger, "Card", "GBP");
    let out = add(&ledger, everyday, "2026-11-04", -10_000);
    let into = add(&ledger, card, "2026-11-05", 10_000);
    let category = ledger.list_categories().unwrap().1[0].id;
    let before = everything(&ledger);

    let change = ledger.dismiss_suggested_transfer(out, into).unwrap();
    assert_eq!(ids(&read(&ledger, november())), [[out], [into]]);
    ledger.undo_change(&change).unwrap();
    assert_eq!(everything(&ledger), before);

    ledger.set_category(&[into], Some(category)).unwrap();
    let review = read(&ledger, november());
    assert_eq!((ids(&review), review.count), (vec![vec![out, into]], 1));
    ledger.dismiss_suggested_transfer(out, into).unwrap();
    let review = read(&ledger, november());
    assert_eq!((ids(&review), review.count), (vec![vec![out]], 1));
}

#[test]
fn a_pair_over_the_end_of_a_month_shows_in_both_and_is_counted_once_elsewhere() {
    let ledger = Ledger::open_in_memory().unwrap();
    let everyday = create_account(&ledger, "Everyday", "GBP");
    let card = create_account(&ledger, "Card", "GBP");
    let out = add(&ledger, everyday, "2026-10-30", -10_000);
    let into = add(&ledger, card, "2026-11-02", 10_000);
    for (first, last, expected) in [
        ("2026-09-01", "2026-09-30", (0, 0, 1)),
        ("2026-10-01", "2026-10-31", (0, 1, 0)),
        ("2026-11-01", "2026-11-30", (0, 1, 0)),
        ("2026-12-01", "2026-12-31", (1, 0, 0)),
    ] {
        let review = read(&ledger, Some(period(first, last)));
        assert_eq!(counts(&review), expected, "{first}");
        assert_eq!(review.oldest.len(), review.count);
    }
    assert_eq!(ids(&read(&ledger, november())), [[out, into]]);
}

#[test]
fn the_last_import_is_the_newest_into_any_account() {
    let ledger = Ledger::open_in_memory().unwrap();
    let everyday = create_account(&ledger, "Everyday", "GBP");
    let card = create_account(&ledger, "Card", "GBP");
    ledger
        .write(|tx| {
            for (account, at) in [
                (card, "2026-12-01T12:00:00Z"),
                (everyday, "2026-12-02T12:00:00Z"),
            ] {
                tx.execute(
                    "INSERT INTO imports (account_id, imported_at, file_name, added, skipped)
                     VALUES (?1, ?2, 'synthetic.csv', 1, 0)",
                    params![account.0, at],
                )?;
            }
            Ok(())
        })
        .unwrap();
    let last = read(&ledger, None).last_import;
    assert_eq!(last, Some(Date::from_iso("2026-12-02").unwrap()));
}

#[test]
fn a_newer_schema_is_refused() {
    let ledger = Ledger::open_in_memory().unwrap();
    ledger.upgrade_as_a_newer_build_would().unwrap();
    let result = ledger.review(None, 10);
    assert!(
        matches!(result, Err(Error::SchemaTooNew { .. })),
        "{result:?}"
    );
}

struct Random(u64);

impl Random {
    fn below(&mut self, bound: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        usize::try_from(self.0 >> 33).unwrap() % bound
    }
}

fn plain(ledger: &Ledger, period: Option<Period>) -> Review {
    let everything = TransactionFilter::everything();
    let (_, page) = ledger
        .list_transactions(&everything, None, MAX_PAGE_SIZE)
        .unwrap();
    assert_eq!(page.next, None);
    let suggested = ledger.suggested_transfers().unwrap().1;
    let paired: HashSet<TransactionId> = suggested
        .iter()
        .flat_map(|pair| [pair.money_out.id, pair.money_in.id])
        .collect();
    let alone = page.transactions.into_iter().filter(|row| {
        row.category.is_none() && row.transfer.is_none() && !paired.contains(&row.id)
    });
    let mut review = Review::default();
    for item in alone.map(ToReview::Uncategorised).chain(
        suggested
            .into_iter()
            .map(|pair| ToReview::Transfer(Box::new(pair))),
    ) {
        let days = match &item {
            ToReview::Uncategorised(row) => vec![row.transaction.posted],
            ToReview::Transfer(pair) => vec![
                pair.money_out.transaction.posted,
                pair.money_in.transaction.posted,
            ],
        };
        let before = |day: &Date| period.is_some_and(|period| *day < period.first());
        let after = |day: &Date| period.is_some_and(|period| *day > period.last());
        if days.iter().all(before) {
            review.earlier += 1;
        } else if days.iter().all(after) {
            review.later += 1;
        } else {
            review.count += 1;
            review.oldest.push(item);
        }
    }
    review
        .oldest
        .sort_by_key(|item| (item.dated_by().transaction.posted, item.dated_by().id));
    review
}

#[test]
fn every_period_and_length_reads_what_a_plain_model_does() {
    let random = &mut Random(0x5EED);
    let mut pairs = 0;
    for _ in 0..25 {
        let ledger = Ledger::open_in_memory().unwrap();
        let accounts = ["GBP", "GBP", "GBP", "EUR"]
            .iter()
            .enumerate()
            .map(|(n, code)| create_account(&ledger, &format!("Account {n}"), code))
            .collect::<Vec<_>>();
        let category = ledger.list_categories().unwrap().1[0].id;
        for _ in 0..60 {
            let day = format!(
                "2026-{:02}-{:02}",
                10 + random.below(3),
                1 + random.below(30)
            );
            let minor = [-100, 100, -250, 250, 0][random.below(5)];
            let id = add(&ledger, accounts[random.below(4)], &day, minor);
            match random.below(5) {
                0 => drop(ledger.set_category(&[id], Some(category)).unwrap()),
                1 => drop(ledger.mark_transfers(&[id], None).unwrap()),
                _ => {}
            }
        }
        for period in [
            None,
            november(),
            Some(period("2026-10-28", "2026-11-02")),
            Some(period("2027-01-01", "2027-01-31")),
        ] {
            let expected = plain(&ledger, period);
            pairs += expected
                .oldest
                .iter()
                .filter(|item| matches!(item, ToReview::Transfer(_)))
                .count();
            for most in [0, 1, 7, 1_000] {
                let mut expected = expected.clone();
                expected.oldest.truncate(most);
                assert_eq!(ledger.review(period, most).unwrap().1, expected);
            }
        }
    }
    assert!(pairs > 200, "only {pairs} pairs were compared");
}
