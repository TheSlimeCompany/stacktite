use stacktite_core::{
    Account, AccountKind, CategoryName, Currency, Fingerprint, Money, StatementAccount,
    StatementLine,
};

use super::*;
use crate::transfers::tests::{
    assert_every_transfer_is_sound, create_account, delete_account, everything, row,
};
use crate::{ImportOutcome, ImportTarget, StoredTransaction, TempLedger, TransactionFilter};

pub(crate) trait MakeRule {
    fn make_rule(&self, rule: &Rule, set_earlier: bool) -> Result<(RuleId, Change)>;
}

impl MakeRule for Ledger {
    fn make_rule(&self, rule: &Rule, set_earlier: bool) -> Result<(RuleId, Change)> {
        let (_, counted) = self.count_rule_matches(rule, None)?;
        self.create_rule(rule, set_earlier.then_some(counted))
    }
}

fn words(text: &str) -> RuleWords {
    RuleWords::new(text).unwrap()
}

pub(super) fn into_category(ledger: &Ledger, text: &str, category: &str) -> Rule {
    Rule {
        words: words(text),
        action: RuleAction::Category(named(ledger, category)),
    }
}

pub(super) fn into_transfer(text: &str, account: Option<AccountId>) -> Rule {
    Rule {
        words: words(text),
        action: RuleAction::Transfer(account),
    }
}

pub(super) fn named(ledger: &Ledger, name: &str) -> CategoryId {
    let (_, categories) = ledger.list_categories().unwrap();
    categories
        .iter()
        .find(|stored| stored.category.name.as_str() == name)
        .unwrap_or_else(|| panic!("no category named {name}"))
        .id
}

fn statement(payees: &[&str]) -> Statement {
    let gbp = Currency::new("GBP").unwrap();
    let lines: Vec<_> = payees
        .iter()
        .enumerate()
        .map(|(n, payee)| StatementLine {
            posted: Date::new(2026, 11, u8::try_from(n % 28 + 1).unwrap()).unwrap(),
            amount: Money::from_minor(-100 - i64::try_from(n).unwrap(), gbp),
            payee: (*payee).to_owned(),
            memo: None,
            bank_transaction_id: None,
        })
        .collect();
    let account = StatementAccount {
        currency: Some(gbp),
        ..StatementAccount::default()
    };
    let prints = lines
        .iter()
        .map(|line: &StatementLine| {
            let amount = line.amount.to_decimal_string();
            let payee = line.payee.to_lowercase();
            Fingerprint::from_text(format!("{}|{amount}|{payee}|0", line.posted))
        })
        .collect();
    Statement::new(account, lines, prints).unwrap()
}

pub(super) fn import(ledger: &Ledger, account: AccountId, payees: &[&str]) -> ImportOutcome {
    let preview = ledger
        .preview_import(
            ImportTarget::Account(account),
            statement(payees),
            "synthetic.csv",
        )
        .unwrap();
    ledger.commit_import(&preview).unwrap()
}

pub(super) fn rows(ledger: &Ledger) -> Vec<StoredTransaction> {
    let (_, page) = ledger
        .list_transactions(&TransactionFilter::everything(), None, 500)
        .unwrap();
    assert!(page.next.is_none());
    page.transactions
}

pub(super) fn paid(ledger: &Ledger, payee: &str) -> StoredTransaction {
    rows(ledger)
        .into_iter()
        .find(|row| row.transaction.payee == payee)
        .unwrap_or_else(|| panic!("no transaction paid to {payee}"))
}

fn commits(ledger: &Ledger) -> u64 {
    ledger.revision().unwrap().own_commits
}

fn matches(ledger: &Ledger, rule: &Rule) -> (usize, usize) {
    let (_, counts) = ledger.count_rule_matches(rule, None).unwrap();
    (counts.matching, counts.to_set)
}

#[test]
fn words_are_tidied_and_cannot_be_blank_or_too_long() {
    assert_eq!(words("  LANTERN \t COFFEE ").as_str(), "LANTERN COFFEE");
    for blank in ["", "  ", "\u{a0}\n"] {
        assert_eq!(RuleWords::new(blank), Err(RuleWordsError::Empty));
    }
    let longest = "é".repeat(MAX_RULE_LENGTH);
    assert_eq!(words(&longest).as_str(), longest);
    assert_eq!(
        RuleWords::new(&"é".repeat(MAX_RULE_LENGTH + 1)),
        Err(RuleWordsError::TooLong {
            length: MAX_RULE_LENGTH + 1
        })
    );
}

#[test]
fn the_bank_text_must_hold_the_words_together_ignoring_case_and_spacing() {
    let ledger = Ledger::open_in_memory().unwrap();
    let everyday = create_account(&ledger, "Everyday", "GBP");
    import(
        &ledger,
        everyday,
        &[
            "LANTERN  COFFEE 0412",
            "The Lantern Coffee Co",
            "COFFEE LANTERN",
            "Cafe\u{301} Straße",
            "100% WOOL",
        ],
    );
    for (text, expected) in [
        ("lantern coffee", 2),
        ("Lantern   Coffee", 2),
        ("lantern", 3),
        ("tern cof", 2),
        ("CAFÉ STRASSE", 1),
        ("cafe", 0),
        ("%", 1),
        ("0412", 1),
        ("tea", 0),
    ] {
        let rule = into_category(&ledger, text, "Eating out");
        assert_eq!(matches(&ledger, &rule), (expected, expected), "{text}");
    }
}

#[test]
fn a_new_rule_sets_the_earlier_rows_it_promised_and_one_undo_takes_it_all_back() {
    let file = TempLedger::new();
    for ledger in [file.ledger.clone(), Ledger::open_in_memory().unwrap()] {
        let everyday = create_account(&ledger, "Everyday", "GBP");
        import(
            &ledger,
            everyday,
            &[
                "LANTERN COFFEE",
                "LANTERN COFFEE 2",
                "RIVERSIDE",
                "LANTERN COFFEE 3",
            ],
        );
        let by_hand = paid(&ledger, "LANTERN COFFEE").id;
        let eating_out = named(&ledger, "Eating out");
        ledger.set_category(&[by_hand], Some(eating_out)).unwrap();
        let rule = into_category(&ledger, "lantern coffee", "Eating out");
        let before = everything(&ledger);
        assert_eq!(matches(&ledger, &rule), (3, 2));

        let (id, change) = ledger.make_rule(&rule, true).unwrap();

        assert_eq!(change.transactions().count(), 2);
        for payee in ["LANTERN COFFEE 2", "LANTERN COFFEE 3"] {
            let row = paid(&ledger, payee);
            assert_eq!(row.category, Some(eating_out));
            assert_eq!(row.set_by, Some(SetBy::Rule(Some(id))));
        }
        assert_eq!(paid(&ledger, "LANTERN COFFEE").set_by, Some(SetBy::Hand));
        assert_eq!(paid(&ledger, "RIVERSIDE").category, None);
        let (_, listed) = ledger.list_rules().unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!((listed[0].id, &listed[0].rule), (id, &rule));
        assert_eq!(listed[0].transactions, 2);

        ledger.undo_change(&change).unwrap();
        assert_eq!(everything(&ledger), before);
        assert!(ledger.list_rules().unwrap().1.is_empty());
    }
}

#[test]
fn a_rule_is_not_made_when_the_rows_it_would_set_are_no_longer_as_many_as_counted() {
    type Since = fn(&Ledger, AccountId);
    let cases: [(&str, Since, bool); 4] = [
        (
            "a row came in",
            |ledger, account| {
                import(ledger, account, &["LANTERN TEA"]);
            },
            true,
        ),
        (
            "a row was set by hand",
            |ledger, _| {
                let id = paid(ledger, "LANTERN BAR").id;
                ledger
                    .set_category(&[id], Some(named(ledger, "Bills")))
                    .unwrap();
            },
            true,
        ),
        (
            "a longer rule was made",
            |ledger, _| {
                let longer = into_category(ledger, "lantern bar", "Bills");
                ledger.make_rule(&longer, false).unwrap();
            },
            true,
        ),
        (
            "another row came in",
            |ledger, account| {
                import(ledger, account, &["RIVERSIDE"]);
            },
            false,
        ),
    ];
    for (what, since, refused) in cases {
        let app = TempLedger::new();
        let everyday = create_account(&app.ledger, "Everyday", "GBP");
        import(&app.ledger, everyday, &["LANTERN COFFEE", "LANTERN BAR"]);
        let rule = into_category(&app.ledger, "lantern", "Eating out");
        let (_, counted) = app.ledger.count_rule_matches(&rule, None).unwrap();
        since(&Ledger::open(&app.path).unwrap(), everyday);
        let before = everything(&app.ledger);

        let made = app.ledger.create_rule(&rule, Some(counted));

        if refused {
            assert!(
                matches!(made, Err(Error::RuleMatchesChanged)),
                "{what}: {made:?}"
            );
            assert_eq!(everything(&app.ledger), before, "{what}");
            app.ledger.create_rule(&rule, None).unwrap();
        } else {
            assert_eq!(
                made.unwrap().1.transactions().count(),
                counted.to_set,
                "{what}"
            );
        }
    }
}

#[test]
fn a_new_rule_can_leave_the_earlier_rows_alone() {
    let ledger = Ledger::open_in_memory().unwrap();
    let everyday = create_account(&ledger, "Everyday", "GBP");
    import(&ledger, everyday, &["LANTERN COFFEE"]);
    let rule = into_category(&ledger, "lantern", "Eating out");
    let before = rows(&ledger);

    let (_, change) = ledger.make_rule(&rule, false).unwrap();

    assert_eq!(rows(&ledger), before);
    assert!(!change.is_empty());
    ledger.undo_change(&change).unwrap();
    assert!(ledger.list_rules().unwrap().1.is_empty());
}

#[test]
fn an_import_runs_the_rules_in_its_own_write_and_says_how_many_rows_they_set() {
    let ledger = Ledger::open_in_memory().unwrap();
    let everyday = create_account(&ledger, "Everyday", "GBP");
    let savings = create_account(&ledger, "Savings", "GBP");
    ledger
        .make_rule(&into_category(&ledger, "lantern", "Eating out"), true)
        .unwrap();
    let (to_savings, _) = ledger
        .make_rule(&into_transfer("to savings", Some(savings)), true)
        .unwrap();
    let writes = commits(&ledger);
    let payees = ["LANTERN COFFEE", "TO SAVINGS", "RIVERSIDE", "lantern bar"];

    let outcome = import(&ledger, everyday, &payees);

    assert_eq!(commits(&ledger), writes + 1);
    assert_eq!((outcome.added(), outcome.set_by_rules), (4, 3));
    let eating_out = Some(named(&ledger, "Eating out"));
    assert_eq!(paid(&ledger, "LANTERN COFFEE").category, eating_out);
    assert_eq!(paid(&ledger, "lantern bar").category, eating_out);
    assert_eq!(paid(&ledger, "RIVERSIDE").set_by, None);
    let transfer = paid(&ledger, "TO SAVINGS");
    assert_eq!(transfer.transfer.unwrap().other_account, Some(savings));
    assert_eq!(transfer.set_by, Some(SetBy::Rule(Some(to_savings))));
    assert_every_transfer_is_sound(&ledger);

    let again = import(&ledger, everyday, &payees);
    assert_eq!((again.added(), again.set_by_rules), (0, 0));
}

#[test]
fn an_import_that_creates_its_account_runs_the_rules_too() {
    let ledger = Ledger::open_in_memory().unwrap();
    ledger
        .make_rule(&into_category(&ledger, "lantern", "Eating out"), true)
        .unwrap();
    let gbp = Currency::new("GBP").unwrap();
    let mut preview = ledger
        .preview_import(
            ImportTarget::NewAccount(gbp),
            statement(&["LANTERN COFFEE", "RIVERSIDE"]),
            "synthetic.csv",
        )
        .unwrap();
    preview
        .set_new_account(Account::new("New", AccountKind::Current, gbp, None).unwrap())
        .unwrap();

    assert_eq!(ledger.commit_import(&preview).unwrap().set_by_rules, 1);
}

#[test]
fn importing_again_after_an_undo_gives_the_same_categories_from_the_rules() {
    let ledger = Ledger::open_in_memory().unwrap();
    let everyday = create_account(&ledger, "Everyday", "GBP");
    ledger
        .make_rule(&into_category(&ledger, "lantern", "Eating out"), true)
        .unwrap();
    ledger
        .make_rule(&into_transfer("savings", None), true)
        .unwrap();
    let payees = ["LANTERN COFFEE", "TO SAVINGS", "RIVERSIDE"];
    let seen = || -> Vec<_> {
        rows(&ledger)
            .into_iter()
            .map(|row| {
                (
                    row.transaction,
                    row.category,
                    row.transfer.is_some(),
                    row.set_by,
                )
            })
            .collect()
    };
    let outcome = import(&ledger, everyday, &payees);
    let before = seen();
    let (_, imports) = ledger.list_imports(everyday).unwrap();
    ledger
        .undo_import(outcome.import, &imports.imports[0].undo)
        .unwrap();
    assert!(rows(&ledger).is_empty());

    import(&ledger, everyday, &payees);

    assert_eq!(seen(), before);
}

#[test]
fn a_row_the_user_decided_is_never_touched_by_a_rule() {
    type Decide = fn(&Ledger, TransactionId);
    let cases: [(&str, Decide); 5] = [
        ("set", |ledger, id| {
            let bills = named(ledger, "Bills");
            ledger.set_category(&[id], Some(bills)).unwrap();
        }),
        ("cleared", |ledger, id| {
            let bills = named(ledger, "Bills");
            ledger.set_category(&[id], Some(bills)).unwrap();
            ledger.set_category(&[id], None).unwrap();
        }),
        ("emptied with its category", |ledger, id| {
            let bills = named(ledger, "Bills");
            ledger.set_category(&[id], Some(bills)).unwrap();
            ledger.move_category_rows(bills, None).unwrap();
        }),
        ("marked as a transfer", |ledger, id| {
            ledger.mark_transfers(&[id], None).unwrap();
        }),
        ("said not to be a transfer", |ledger, id| {
            ledger.mark_transfers(&[id], None).unwrap();
            ledger.unmark_transfers(&[id]).unwrap();
        }),
    ];
    for (what, decide) in cases {
        let ledger = Ledger::open_in_memory().unwrap();
        let everyday = create_account(&ledger, "Everyday", "GBP");
        import(&ledger, everyday, &["LANTERN COFFEE"]);
        let id = paid(&ledger, "LANTERN COFFEE").id;
        decide(&ledger, id);
        let before = row(&ledger, id);
        assert_eq!(before.set_by, Some(SetBy::Hand), "{what}");
        let rule = into_category(&ledger, "lantern", "Eating out");
        assert_eq!(matches(&ledger, &rule), (1, 0), "{what}");

        let (rule_id, change) = ledger.make_rule(&rule, true).unwrap();
        assert_eq!(change.transactions().count(), 0, "{what}");
        ledger
            .edit_rule(rule_id, &into_transfer("coffee", None), true)
            .unwrap();

        assert_eq!(row(&ledger, id), before, "{what}");
    }
}

#[test]
fn choosing_by_hand_what_a_rule_had_set_keeps_it_from_the_rule() {
    let ledger = Ledger::open_in_memory().unwrap();
    let everyday = create_account(&ledger, "Everyday", "GBP");
    import(&ledger, everyday, &["LANTERN COFFEE", "TO SAVINGS"]);
    let eating_out = named(&ledger, "Eating out");
    let (lantern, _) = ledger
        .make_rule(&into_category(&ledger, "lantern", "Eating out"), true)
        .unwrap();
    let (savings, _) = ledger
        .make_rule(&into_transfer("savings", None), true)
        .unwrap();
    let coffee = paid(&ledger, "LANTERN COFFEE").id;
    let transfer = paid(&ledger, "TO SAVINGS").id;
    let before = everything(&ledger);

    let change = ledger.set_category(&[coffee], Some(eating_out)).unwrap();
    assert_eq!(change.transactions().count(), 1);
    ledger.undo_change(&change).unwrap();
    assert_eq!(everything(&ledger), before);

    ledger.set_category(&[coffee], Some(eating_out)).unwrap();
    ledger.mark_transfers(&[transfer], None).unwrap();
    ledger
        .edit_rule(lantern, &into_category(&ledger, "lantern", "Bills"), true)
        .unwrap();
    ledger
        .edit_rule(savings, &into_category(&ledger, "savings", "Bills"), true)
        .unwrap();

    assert_eq!(row(&ledger, coffee).category, Some(eating_out));
    assert!(row(&ledger, transfer).transfer.is_some());
}

#[test]
fn the_longest_words_win_and_then_the_newest_rule_however_the_rows_arrive() {
    for rules_first in [true, false] {
        let ledger = Ledger::open_in_memory().unwrap();
        let everyday = create_account(&ledger, "Everyday", "GBP");
        let payees = ["LANTERN COFFEE", "LANTERN BAR", "GOLD LANTERN"];
        if !rules_first {
            import(&ledger, everyday, &payees);
        }
        for (text, category) in [
            ("lantern coffee", "Eating out"),
            ("lantern", "Shopping"),
            ("gold la", "Bills"),
            ("d", "Other"),
        ] {
            ledger
                .make_rule(&into_category(&ledger, text, category), true)
                .unwrap();
        }
        if rules_first {
            import(&ledger, everyday, &payees);
        }
        for (payee, category) in [
            ("LANTERN COFFEE", "Eating out"),
            ("LANTERN BAR", "Shopping"),
            ("GOLD LANTERN", "Bills"),
        ] {
            assert_eq!(
                paid(&ledger, payee).category,
                Some(named(&ledger, category)),
                "{payee} {rules_first}"
            );
        }
    }
}

#[test]
fn two_rules_cannot_look_for_the_same_words() {
    let ledger = Ledger::open_in_memory().unwrap();
    ledger
        .make_rule(
            &into_category(&ledger, "LANTERN  COFFEE", "Eating out"),
            true,
        )
        .unwrap();
    let (bar, _) = ledger
        .make_rule(&into_category(&ledger, "bar", "Eating out"), true)
        .unwrap();
    let same = into_category(&ledger, "lantern coffee", "Bills");
    let before = everything(&ledger);

    for refused in [
        ledger.make_rule(&same, true).map(drop),
        ledger.edit_rule(bar, &same, true).map(drop),
    ] {
        assert!(
            matches!(&refused, Err(Error::DuplicateRule { words }) if words == "lantern coffee"),
            "{refused:?}"
        );
    }
    assert_eq!(everything(&ledger), before);
    ledger
        .edit_rule(bar, &into_category(&ledger, "BAR", "Bills"), true)
        .unwrap();
}

#[test]
fn editing_a_rule_goes_back_over_the_rows_it_set() {
    let ledger = Ledger::open_in_memory().unwrap();
    let everyday = create_account(&ledger, "Everyday", "GBP");
    import(
        &ledger,
        everyday,
        &[
            "LANTERN COFFEE",
            "LANTERN BAR",
            "LANTERN GYM",
            "RIVERSIDE COFFEE",
        ],
    );
    let (rule, _) = ledger
        .make_rule(&into_category(&ledger, "lantern", "Eating out"), true)
        .unwrap();
    let (gym, _) = ledger
        .make_rule(&into_category(&ledger, "gym", "Bills"), true)
        .unwrap();
    let before = everything(&ledger);
    let category = |payee: &str| paid(&ledger, payee).category;

    let change = ledger
        .edit_rule(rule, &into_category(&ledger, "lantern", "Shopping"), false)
        .unwrap();
    assert_eq!(change.transactions().count(), 3);
    assert_eq!(category("LANTERN BAR"), Some(named(&ledger, "Shopping")));
    ledger.undo_change(&change).unwrap();
    assert_eq!(everything(&ledger), before);

    let coffee = into_category(&ledger, "coffee", "Eating out");
    let change = ledger.edit_rule(rule, &coffee, false).unwrap();
    assert_eq!(
        category("LANTERN COFFEE"),
        Some(named(&ledger, "Eating out"))
    );
    assert_eq!(paid(&ledger, "LANTERN BAR").set_by, None);
    assert_eq!(category("LANTERN BAR"), None);
    assert_eq!(
        paid(&ledger, "LANTERN GYM").set_by,
        Some(SetBy::Rule(Some(gym)))
    );
    assert_eq!(category("LANTERN GYM"), Some(named(&ledger, "Bills")));
    assert_eq!(category("RIVERSIDE COFFEE"), None);
    ledger.undo_change(&change).unwrap();
    assert_eq!(everything(&ledger), before);

    let change = ledger.edit_rule(rule, &coffee, true).unwrap();
    assert_eq!(
        category("RIVERSIDE COFFEE"),
        Some(named(&ledger, "Eating out"))
    );
    ledger.undo_change(&change).unwrap();
    assert_eq!(everything(&ledger), before);

    let same = into_category(&ledger, "lantern", "Eating out");
    assert!(ledger.edit_rule(rule, &same, true).unwrap().is_empty());
    let missing = RuleId(404);
    let refused = ledger.edit_rule(missing, &same, true);
    assert!(
        matches!(refused, Err(Error::UnknownRule(id)) if id == missing),
        "{refused:?}"
    );
}

#[test]
fn editing_between_a_category_and_a_transfer_leaves_no_transfer_behind() {
    let ledger = Ledger::open_in_memory().unwrap();
    let everyday = create_account(&ledger, "Everyday", "GBP");
    let savings = create_account(&ledger, "Savings", "GBP");
    import(&ledger, everyday, &["TO POT", "TO POT 2"]);
    let (rule, _) = ledger
        .make_rule(&into_category(&ledger, "to pot", "Other"), true)
        .unwrap();
    let categorised = rows(&ledger);

    for named in [None, Some(savings)] {
        ledger
            .edit_rule(rule, &into_transfer("to pot", named), false)
            .unwrap();
        for row in rows(&ledger) {
            assert_eq!(row.transfer.unwrap().other_account, named);
            assert_eq!(row.category, None);
        }
        assert_every_transfer_is_sound(&ledger);
    }
    ledger
        .edit_rule(rule, &into_category(&ledger, "to pot", "Other"), false)
        .unwrap();

    assert_eq!(rows(&ledger), categorised);
    assert_every_transfer_is_sound(&ledger);
}

#[test]
fn rows_keep_their_category_when_their_rule_is_deleted_and_a_later_rule_may_set_them() {
    let ledger = Ledger::open_in_memory().unwrap();
    let everyday = create_account(&ledger, "Everyday", "GBP");
    import(&ledger, everyday, &["LANTERN COFFEE", "RIVERSIDE"]);
    let (rule, _) = ledger
        .make_rule(&into_category(&ledger, "lantern", "Eating out"), true)
        .unwrap();
    let before = everything(&ledger);

    let change = ledger.delete_rule(rule).unwrap();

    let left = paid(&ledger, "LANTERN COFFEE");
    assert_eq!(left.category, Some(named(&ledger, "Eating out")));
    assert_eq!(left.set_by, Some(SetBy::Rule(None)));
    assert!(ledger.list_rules().unwrap().1.is_empty());
    assert!(matches!(
        ledger.delete_rule(rule),
        Err(Error::UnknownRule(_))
    ));
    ledger.undo_change(&change).unwrap();
    assert_eq!(everything(&ledger), before);

    ledger.delete_rule(rule).unwrap();
    let again = into_category(&ledger, "lantern", "Bills");
    assert_eq!(matches(&ledger, &again), (1, 1));
    let (newer, _) = ledger.make_rule(&again, true).unwrap();
    assert!(newer > rule);
    assert_eq!(
        paid(&ledger, "LANTERN COFFEE").category,
        Some(named(&ledger, "Bills"))
    );
}

#[test]
fn an_undo_is_refused_once_the_rule_or_its_rows_have_moved_on() {
    type Since = fn(&Ledger, AccountId, RuleId);
    let cases: [(&str, Since); 4] = [
        ("an import used it", |ledger, account, _| {
            import(ledger, account, &["LANTERN TEA"]);
        }),
        ("it was edited", |ledger, _, rule| {
            let edited = into_category(ledger, "lantern", "Bills");
            ledger.edit_rule(rule, &edited, false).unwrap();
        }),
        ("it was deleted", |ledger, _, rule| {
            ledger.delete_rule(rule).unwrap();
        }),
        ("a row was set by hand", |ledger, _, _| {
            let id = paid(ledger, "LANTERN COFFEE").id;
            ledger.set_category(&[id], None).unwrap();
        }),
    ];
    for (what, since) in cases {
        let app = TempLedger::new();
        let everyday = create_account(&app.ledger, "Everyday", "GBP");
        import(&app.ledger, everyday, &["LANTERN COFFEE", "RIVERSIDE"]);
        let rule = into_category(&app.ledger, "lantern", "Eating out");
        let (id, change) = app.ledger.make_rule(&rule, true).unwrap();
        since(&Ledger::open(&app.path).unwrap(), everyday, id);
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
fn a_deleted_rule_cannot_come_back_once_its_words_category_or_account_are_gone() {
    let ledger = Ledger::open_in_memory().unwrap();
    let savings = create_account(&ledger, "Savings", "GBP");
    let outdated = |change: &Change| {
        let undone = ledger.undo_change(change);
        assert!(matches!(undone, Err(Error::ChangeOutdated)), "{undone:?}");
    };
    let deleted = |rule: &Rule| {
        let (id, _) = ledger.make_rule(rule, true).unwrap();
        ledger.delete_rule(id).unwrap()
    };

    let change = deleted(&into_category(&ledger, "lantern", "Bills"));
    let (taken, _) = ledger
        .make_rule(&into_category(&ledger, "LANTERN", "Other"), true)
        .unwrap();
    outdated(&change);
    ledger.delete_rule(taken).unwrap();
    ledger.delete_category(named(&ledger, "Bills")).unwrap();
    outdated(&change);

    let change = deleted(&into_transfer("savings", Some(savings)));
    delete_account(&ledger, savings);
    outdated(&change);
}

#[test]
fn undoing_a_change_by_hand_after_the_rule_is_deleted_still_puts_the_category_back() {
    let ledger = Ledger::open_in_memory().unwrap();
    let everyday = create_account(&ledger, "Everyday", "GBP");
    import(&ledger, everyday, &["LANTERN COFFEE"]);
    let (rule, _) = ledger
        .make_rule(&into_category(&ledger, "lantern", "Eating out"), true)
        .unwrap();
    let id = paid(&ledger, "LANTERN COFFEE").id;
    let change = ledger.set_category(&[id], None).unwrap();
    ledger.delete_rule(rule).unwrap();

    ledger.undo_change(&change).unwrap();

    let row = row(&ledger, id);
    assert_eq!(row.category, Some(named(&ledger, "Eating out")));
    assert_eq!(row.set_by, Some(SetBy::Rule(None)));
}

#[test]
fn undoing_a_change_by_hand_never_puts_a_row_back_under_a_rule_that_has_changed() {
    type Edited = fn(&Ledger) -> Rule;
    let cases: [(&str, Edited, bool); 3] = [
        (
            "same",
            |ledger| into_category(ledger, "LANTERN", "Eating out"),
            true,
        ),
        (
            "category",
            |ledger| into_category(ledger, "lantern", "Bills"),
            false,
        ),
        (
            "words",
            |ledger| into_category(ledger, "tea", "Eating out"),
            false,
        ),
    ];
    for (what, edited, still) in cases {
        let ledger = Ledger::open_in_memory().unwrap();
        let everyday = create_account(&ledger, "Everyday", "GBP");
        import(&ledger, everyday, &["LANTERN COFFEE"]);
        let (rule, _) = ledger
            .make_rule(&into_category(&ledger, "lantern", "Eating out"), true)
            .unwrap();
        let id = paid(&ledger, "LANTERN COFFEE").id;
        let change = ledger.set_category(&[id], None).unwrap();
        ledger.edit_rule(rule, &edited(&ledger), false).unwrap();

        ledger.undo_change(&change).unwrap();

        let row = row(&ledger, id);
        assert_eq!(row.category, Some(named(&ledger, "Eating out")), "{what}");
        assert_eq!(
            row.set_by,
            Some(SetBy::Rule(still.then_some(rule))),
            "{what}"
        );
    }
}

#[test]
fn a_category_a_rule_uses_goes_only_with_a_word_on_its_rules() {
    let ledger = Ledger::open_in_memory().unwrap();
    let everyday = create_account(&ledger, "Everyday", "GBP");
    let other = named(&ledger, "Other");
    let bills = named(&ledger, "Bills");
    let (rule, _) = ledger
        .make_rule(&into_category(&ledger, "lantern", "Other"), true)
        .unwrap();
    let refused = |expected: &str| {
        let error = ledger.delete_category(other).unwrap_err();
        assert_eq!(error.to_string(), expected);
    };
    refused(
        "the category \"Other\" is used by 1 rule, so it can't be deleted until nothing uses it",
    );
    import(&ledger, everyday, &["LANTERN COFFEE", "LANTERN BAR"]);
    refused(
        "the category \"Other\" is used by 2 transactions and 1 rule, so it can't be deleted \
         until nothing uses it",
    );
    let year = Date::new(2026, 1, 1).unwrap()..=Date::new(2026, 12, 31).unwrap();
    let year = crate::Period::new(*year.start(), *year.end()).unwrap();
    let (_, listed) = ledger.list_category_rows(year).unwrap();
    let counts = |id| {
        let found = listed.iter().find(|each| each.stored.id == id).unwrap();
        (found.transactions, found.rules)
    };
    assert_eq!((counts(other), counts(bills)), ((2, 1), (0, 0)));

    let (_, counted) = ledger.category_use(other).unwrap();
    assert_eq!((counted.transactions, counted.rules), (2, 1));
    ledger
        .delete_category_moving_rows(other, Some(bills), counted)
        .unwrap();

    let (_, rules) = ledger.list_rules().unwrap();
    assert_eq!(rules[0].rule.action, RuleAction::Category(bills));
    assert_eq!(rules[0].transactions, 2);
    let moved = paid(&ledger, "LANTERN BAR");
    assert_eq!(moved.category, Some(bills));
    assert_eq!(moved.set_by, Some(SetBy::Rule(Some(rule))));

    let (_, counted) = ledger.category_use(bills).unwrap();
    assert_eq!((counted.transactions, counted.rules), (2, 1));
    ledger
        .delete_category_moving_rows(bills, None, counted)
        .unwrap();

    assert!(ledger.list_rules().unwrap().1.is_empty());
    assert!(
        rows(&ledger)
            .iter()
            .all(|row| row.category.is_none() && row.set_by.is_none())
    );
}

#[test]
fn undoing_a_new_category_leaves_it_while_a_rule_uses_it() {
    let ledger = Ledger::open_in_memory().unwrap();
    let everyday = create_account(&ledger, "Everyday", "GBP");
    import(&ledger, everyday, &["VET", "RIVERSIDE"]);
    let id = paid(&ledger, "VET").id;
    let pets = CategoryName::new("Pets").unwrap();
    let (_, change) = ledger.set_new_category(&[id], &pets).unwrap();
    ledger
        .make_rule(&into_category(&ledger, "vet", "Pets"), true)
        .unwrap();

    ledger.undo_change(&change).unwrap();

    assert_eq!(row(&ledger, id).category, None);
    named(&ledger, "Pets");
}

#[test]
fn a_transfer_rule_leaves_the_account_it_names_alone() {
    let ledger = Ledger::open_in_memory().unwrap();
    let everyday = create_account(&ledger, "Everyday", "GBP");
    let savings = create_account(&ledger, "Savings", "GBP");
    import(&ledger, everyday, &["SAVINGS POT"]);
    import(&ledger, savings, &["SAVINGS POT"]);
    ledger
        .make_rule(&into_category(&ledger, "pot", "Other"), true)
        .unwrap();
    let rule = into_transfer("savings", Some(savings));
    assert_eq!(matches(&ledger, &rule), (1, 1));

    let (id, change) = ledger.make_rule(&rule, true).unwrap();

    assert_eq!(change.transactions().count(), 1);
    for row in rows(&ledger) {
        assert_eq!(row.transfer.is_some(), row.account == everyday);
        assert_eq!(row.category.is_some(), row.account == savings);
    }
    assert_every_transfer_is_sound(&ledger);
    let (_, details) = ledger.account_details(savings).unwrap();
    assert_eq!(details.contents.named_by_rules(), 1);

    ledger.delete_account(savings, &details.contents).unwrap();

    let (_, rules) = ledger.list_rules().unwrap();
    let left = rules.iter().find(|stored| stored.id == id).unwrap();
    assert_eq!(left.rule.action, RuleAction::Transfer(None));
    assert_every_transfer_is_sound(&ledger);
}

#[test]
fn an_account_is_not_deleted_once_another_rule_names_it() {
    let ledger = Ledger::open_in_memory().unwrap();
    let savings = create_account(&ledger, "Savings", "GBP");
    let (_, shown) = ledger.account_details(savings).unwrap();
    ledger
        .make_rule(&into_transfer("savings", Some(savings)), true)
        .unwrap();
    let refused = ledger.delete_account(savings, &shown.contents);
    assert!(
        matches!(refused, Err(Error::AccountContentsChanged)),
        "{refused:?}"
    );
}

#[test]
fn a_side_a_rule_marked_can_be_linked_and_is_then_the_users() {
    let ledger = Ledger::open_in_memory().unwrap();
    let everyday = create_account(&ledger, "Everyday", "GBP");
    let savings = create_account(&ledger, "Savings", "GBP");
    import(&ledger, everyday, &["TO SAVINGS"]);
    let into = crate::transfers::tests::add(&ledger, savings, "2026-11-01", 100);
    let (rule, _) = ledger
        .make_rule(&into_transfer("to savings", Some(savings)), true)
        .unwrap();
    let out = paid(&ledger, "TO SAVINGS").id;
    let before = everything(&ledger);

    let change = ledger.accept_suggested_transfer(out, into).unwrap();
    assert_eq!(row(&ledger, out).set_by, Some(SetBy::Hand));
    ledger.undo_change(&change).unwrap();
    assert_eq!(everything(&ledger), before);

    ledger.accept_suggested_transfer(out, into).unwrap();
    ledger
        .edit_rule(rule, &into_category(&ledger, "to savings", "Other"), true)
        .unwrap();
    assert_eq!(row(&ledger, out).transfer.unwrap().other_side, Some(into));
    assert_every_transfer_is_sound(&ledger);
}

#[test]
fn a_rule_for_a_missing_category_or_account_changes_nothing() {
    let ledger = Ledger::open_in_memory().unwrap();
    let before = everything(&ledger);
    let missing = Rule {
        words: words("lantern"),
        action: RuleAction::Category(CategoryId(404)),
    };
    let refused = ledger.make_rule(&missing, true);
    assert!(
        matches!(refused, Err(Error::UnknownCategory(_))),
        "{refused:?}"
    );
    let refused = ledger.make_rule(&into_transfer("a", Some(AccountId(404))), true);
    assert!(
        matches!(refused, Err(Error::UnknownAccount(_))),
        "{refused:?}"
    );
    assert_eq!(everything(&ledger), before);
}

#[test]
fn what_changed_while_the_rows_were_looked_at_is_seen_before_the_write() {
    type Since = fn(&Ledger, AccountId);
    let cases: [(&str, Since, &[&str]); 4] = [
        ("nothing", |_, _| {}, &["LANTERN BAR", "LANTERN COFFEE"]),
        (
            "rows came in",
            |ledger, account| {
                import(ledger, account, &["RIVERSIDE", "LANTERN TEA"]);
            },
            &["LANTERN BAR", "LANTERN COFFEE", "LANTERN TEA"],
        ),
        (
            "a longer rule was made",
            |ledger, _| {
                let longer = into_category(ledger, "lantern coffee", "Bills");
                ledger.make_rule(&longer, false).unwrap();
            },
            &["LANTERN BAR"],
        ),
        (
            "a row was set by hand",
            |ledger, _| {
                let id = paid(ledger, "LANTERN BAR").id;
                let bills = named(ledger, "Bills");
                ledger.set_category(&[id], Some(bills)).unwrap();
            },
            &["LANTERN COFFEE"],
        ),
    ];
    for (what, since, expected) in cases {
        let ledger = Ledger::open_in_memory().unwrap();
        let everyday = create_account(&ledger, "Everyday", "GBP");
        import(&ledger, everyday, &["LANTERN COFFEE", "LANTERN BAR"]);
        let rule = into_category(&ledger, "lantern", "Eating out");
        let earlier = ledger
            .look_for_earlier(NOT_MADE_YET, &rule, true)
            .unwrap()
            .unwrap();
        since(&ledger, everyday);

        let open = ledger
            .write(|tx| earlier.open_rows(tx, Look::new(RuleSet::load(tx)?, NOT_MADE_YET, &rule)))
            .unwrap();

        let mut payees: Vec<_> = open
            .into_iter()
            .map(|id| row(&ledger, id).transaction.payee)
            .collect();
        payees.sort();
        assert_eq!(payees, expected, "{what}");
    }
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

    fn pick<T: Copy>(&mut self, from: &[T]) -> T {
        from[self.below(from.len())]
    }
}

fn plain_winner(rules: &[StoredRule], row: &StoredTransaction) -> Option<RuleId> {
    rules
        .iter()
        .filter(|stored| row.transaction.payee.contains(stored.rule.words.as_str()))
        .filter(|stored| stored.rule.action != RuleAction::Transfer(Some(row.account)))
        .max_by_key(|stored| (stored.rule.words.as_str().len(), stored.id))
        .map(|stored| stored.id)
}

fn assert_rows_agree_with_their_rules(ledger: &Ledger) {
    let (_, rules) = ledger.list_rules().unwrap();
    for row in rows(ledger) {
        let Some(SetBy::Rule(Some(id))) = row.set_by else {
            continue;
        };
        let stored = rules.iter().find(|stored| stored.id == id).unwrap();
        assert!(row.transaction.payee.contains(stored.rule.words.as_str()));
        match stored.rule.action {
            RuleAction::Category(category) => assert_eq!(row.category, Some(category)),
            RuleAction::Transfer(named) => {
                assert_eq!(row.transfer.unwrap().other_account, named);
            }
        }
    }
    for stored in rules {
        let set = rows(ledger)
            .iter()
            .filter(|row| row.set_by == Some(SetBy::Rule(Some(stored.id))))
            .count();
        assert_eq!(set, stored.transactions);
    }
    assert_every_transfer_is_sound(ledger);
}

#[test]
fn random_histories_keep_every_promise_and_every_undo_goes_back_exactly() {
    const PARTS: [&str; 5] = ["ab", "ba", "aab", "b", "abba"];
    for seed in 1..=60 {
        let mut random = Random(seed);
        let ledger = Ledger::open_in_memory().unwrap();
        let accounts = ["Everyday", "Savings"].map(|name| create_account(&ledger, name, "GBP"));
        let (_, categories) = ledger.list_categories().unwrap();
        let rule_like = |random: &mut Random| Rule {
            words: words(random.pick(&["a", "b", "ab", "ba", "bb", "aba", "abb"])),
            action: match random.below(4) {
                0 => RuleAction::Transfer(None),
                1 => RuleAction::Transfer(Some(random.pick(&accounts))),
                _ => RuleAction::Category(categories[random.below(3)].id),
            },
        };
        for _ in 0..25 {
            let before = everything(&ledger);
            let (_, rules) = ledger.list_rules().unwrap();
            let shown = rows(&ledger);
            let hand = |rows: &[StoredTransaction]| -> Vec<_> {
                rows.iter()
                    .filter(|row| row.set_by == Some(SetBy::Hand))
                    .cloned()
                    .collect()
            };
            let decided = hand(&shown);
            let change = match random.below(6) {
                0 => {
                    let payees: Vec<String> = (0..random.below(5) + 1)
                        .map(|_| format!("{}{}", random.pick(&PARTS), random.pick(&PARTS)))
                        .collect();
                    let payees: Vec<&str> = payees.iter().map(String::as_str).collect();
                    let outcome = import(&ledger, random.pick(&accounts), &payees);
                    let mut set = 0;
                    for row in rows(&ledger) {
                        if shown.iter().all(|old| old.id != row.id) {
                            let winner = plain_winner(&rules, &row);
                            assert_eq!(row.set_by, winner.map(|id| SetBy::Rule(Some(id))));
                            set += usize::from(winner.is_some());
                        }
                    }
                    assert_eq!(outcome.set_by_rules, set);
                    None
                }
                1 | 2 => {
                    let rule = rule_like(&mut random);
                    let (_, promised) = ledger.count_rule_matches(&rule, None).unwrap();
                    match ledger.make_rule(&rule, true) {
                        Ok((id, change)) => {
                            let (_, now) = ledger.list_rules().unwrap();
                            let should: Vec<_> = shown
                                .iter()
                                .filter(|row| row.set_by != Some(SetBy::Hand))
                                .filter(|row| plain_winner(&now, row) == Some(id))
                                .map(|row| row.id)
                                .collect();
                            assert_eq!(change.transactions().count(), should.len());
                            assert_eq!(promised.to_set, should.len());
                            for changed in change.transactions() {
                                assert!(should.contains(&changed));
                            }
                            Some(change)
                        }
                        Err(Error::DuplicateRule { .. }) => None,
                        Err(error) => panic!("{error}"),
                    }
                }
                3 if !rules.is_empty() => {
                    let id = rules[random.below(rules.len())].id;
                    let earlier = random.below(2) == 0;
                    match ledger.edit_rule(id, &rule_like(&mut random), earlier) {
                        Ok(change) => Some(change),
                        Err(Error::DuplicateRule { .. }) => None,
                        Err(error) => panic!("{error}"),
                    }
                }
                4 if !rules.is_empty() => {
                    let id = rules[random.below(rules.len())].id;
                    Some(ledger.delete_rule(id).unwrap())
                }
                _ if !shown.is_empty() => {
                    let id = shown[random.below(shown.len())].id;
                    let category = categories[random.below(3)].id;
                    let set = match random.below(3) {
                        0 => ledger.set_category(&[id], None),
                        1 => ledger.mark_transfers(&[id], None),
                        _ if row(&ledger, id).transfer.is_some() => ledger.unmark_transfers(&[id]),
                        _ => ledger.set_category(&[id], Some(category)),
                    };
                    let change = set.unwrap();
                    if random.below(2) == 0 {
                        ledger.undo_change(&change).unwrap();
                    }
                    assert_rows_agree_with_their_rules(&ledger);
                    continue;
                }
                _ => None,
            };
            assert_eq!(hand(&rows(&ledger))[..], decided[..]);
            assert_rows_agree_with_their_rules(&ledger);
            if let Some(change) = change
                && random.below(3) == 0
            {
                ledger.undo_change(&change).unwrap();
                let numbered = |ledger: &Ledger| -> Vec<_> {
                    rows(ledger)
                        .into_iter()
                        .map(|mut row| {
                            if let Some(side) = &mut row.transfer {
                                side.id = crate::TransferId(0);
                            }
                            row
                        })
                        .collect()
                };
                let undone = numbered(&ledger);
                assert_eq!(
                    undone.iter().map(|row| row.id).collect::<Vec<_>>(),
                    shown.iter().map(|row| row.id).collect::<Vec<_>>()
                );
                for (now, then) in undone.iter().zip(&shown) {
                    assert_eq!(now.category, then.category);
                    assert_eq!(now.set_by, then.set_by);
                    assert_eq!(
                        now.transfer
                            .map(|side| (side.other_account, side.other_side)),
                        then.transfer
                            .map(|side| (side.other_account, side.other_side))
                    );
                }
                assert_eq!(ledger.list_rules().unwrap().1, rules);
                assert_eq!(everything(&ledger).len(), before.len());
                assert_rows_agree_with_their_rules(&ledger);
            }
        }
    }
}
