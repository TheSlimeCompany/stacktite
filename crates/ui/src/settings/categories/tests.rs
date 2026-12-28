use std::time::Duration;

use gpui::{
    AsyncApp, Modifiers, MouseDownEvent, MouseUpEvent, Pixels, PlatformInput, Point, point,
};
use stacktite_core::{CategoryKind, Money, MonthlyTarget};
use stacktite_ledger::{
    Ledger, RuleAction, RuleWords, SetBy, StoredTransaction, TransactionFilter,
};

use super::rule_dialog::Count;
use super::*;
use crate::synthetic::{account, account_in, import_lines};
use crate::tests::{Open, in_a_window_over};
use crate::theme;

struct Shown {
    open: Open,
    page: Entity<CategoriesPage>,
}

impl Shown {
    fn press(&self, keys: &'static str, cx: &mut AsyncApp) {
        for key in keys.split(' ') {
            self.open.press(key, cx);
        }
    }

    fn read<T>(&self, cx: &mut AsyncApp, read: impl FnOnce(&CategoriesPage, &App) -> T) -> T {
        self.page.read_with(cx, read)
    }

    fn in_window<T>(
        &self,
        cx: &mut AsyncApp,
        act: impl FnOnce(&mut CategoriesPage, &mut Window, &mut Context<CategoriesPage>) -> T,
    ) -> T {
        self.open
            .window
            .update(cx, |_, window, cx| {
                self.page.update(cx, |page, cx| act(page, window, cx))
            })
            .unwrap()
    }

    async fn until(
        &self,
        cx: &mut AsyncApp,
        what: &str,
        reached: impl Fn(&CategoriesPage, &App) -> bool,
    ) {
        for _ in 0..500 {
            self.open.draw(cx);
            if self.page.read_with(cx, &reached) {
                return;
            }
            let wait = Duration::from_millis(5);
            cx.background_executor().timer(wait).await;
        }
        panic!("never got there: {what}");
    }

    fn at(&self, cx: &mut AsyncApp) -> Option<String> {
        self.in_window(cx, |page, window, _| {
            let shape = page.shape()?;
            Some(match page.at(window)? {
                At::Category(id) => shape.category_name(id).to_string(),
                At::Rule(id) => shape.rule(id)?.rule.words.as_str().to_owned(),
            })
        })
    }

    fn type_over(&self, text: &str, cx: &mut AsyncApp) {
        self.in_window(cx, |page, window, cx| {
            let input = match (&page.edit, &page.target) {
                (Some(Edit::Name(dialog)), _) => dialog.read(cx).name.clone(),
                (Some(Edit::Rule(dialog)), _) => dialog.read(cx).words.clone(),
                (None, Some(target)) => target.input.clone(),
                (None, None) => panic!("nothing to type in"),
            };
            input.update(cx, |input, cx| input.set_text(text, window, cx));
        });
        self.open.draw(cx);
    }

    fn click_row(&self, at: At, from_right: Pixels, cx: &mut AsyncApp) {
        let position = self.read(cx, |page, _| {
            let row = page.list.bounds_for_item(page.index_of(at).unwrap());
            let row = row.expect("the row is on screen");
            point(
                row.right() - theme::SPACING_12 - from_right,
                row.top() + px(18.),
            )
        });
        self.click(position, cx);
    }

    fn click(&self, position: Point<Pixels>, cx: &mut AsyncApp) {
        let (button, modifiers) = (gpui::MouseButton::Left, Modifiers::default());
        let down = MouseDownEvent {
            button,
            position,
            modifiers,
            click_count: 1,
            first_mouse: false,
        };
        let up = MouseUpEvent {
            button,
            position,
            modifiers,
            click_count: 1,
        };
        for input in [PlatformInput::MouseDown(down), PlatformInput::MouseUp(up)] {
            self.open
                .window
                .update(cx, |_, window, cx| {
                    window.dispatch_event(input, cx);
                })
                .unwrap();
            self.open.draw(cx);
        }
    }

    fn question(&self, cx: &mut AsyncApp) -> Option<String> {
        self.read(cx, |page, cx| {
            let question = match page.delete.as_ref()? {
                Delete::Category(dialog) => dialog.read(cx).question(cx),
                Delete::Rule(_, confirm) => confirm.read(cx).question().clone(),
            };
            Some(question.body.to_string())
        })
    }

    fn done(&self, cx: &mut AsyncApp) -> Option<String> {
        self.read(cx, |page, cx| {
            let done = page.changes.read(cx).last_rule_change()?;
            Some(format!("{} {}", done.rows, done.what))
        })
    }
}

fn named(ledger: &Ledger, name: &str) -> CategoryId {
    let (_, categories) = ledger.list_categories().unwrap();
    let mut categories = categories.iter();
    categories
        .find(|stored| stored.category.name.as_str() == name)
        .unwrap_or_else(|| panic!("no category called {name}"))
        .id
}

fn names(ledger: &Ledger) -> Vec<String> {
    let (_, categories) = ledger.list_categories().unwrap();
    let names = categories.iter();
    names
        .map(|stored| stored.category.name.as_str().to_owned())
        .collect()
}

fn target(ledger: &Ledger, name: &str) -> Option<String> {
    let id = named(ledger, name);
    let (_, categories) = ledger.list_categories().unwrap();
    let stored = categories.into_iter().find(|stored| stored.id == id)?;
    Some(money::format(stored.target?.amount()))
}

fn paid(ledger: &Ledger, payee: &str) -> StoredTransaction {
    let everything = TransactionFilter::everything();
    let (_, page) = ledger.list_transactions(&everything, None, 100).unwrap();
    let mut rows = page.transactions.into_iter();
    rows.find(|row| row.transaction.payee == payee).unwrap()
}

fn rule(words: &str, category: CategoryId) -> Rule {
    Rule {
        words: RuleWords::new(words).unwrap(),
        action: RuleAction::Category(category),
    }
}

fn synthetic() -> Ledger {
    let ledger = Ledger::open_in_memory().unwrap();
    let everyday = account(&ledger, "Everyday");
    import_lines(
        &ledger,
        everyday,
        &[
            ("2026-12-01", -340, "LANTERN COFFEE"),
            ("2026-12-02", -340, "LANTERN COFFEE 2"),
            ("2026-12-03", -900, "LANTERN BAR"),
            ("2026-12-04", -2_000, "GREENWAY"),
        ],
    );
    let make = |rule: Rule| {
        let (_, counted) = ledger.count_rule_matches(&rule, None).unwrap();
        ledger.create_rule(&rule, Some(counted)).unwrap();
    };
    make(rule("LANTERN COFFEE", named(&ledger, "Eating out")));
    make(rule("GREENWAY", named(&ledger, "Groceries")));
    ledger
}

fn showing(ledger: Ledger, test: impl AsyncFnOnce(Shown, &mut AsyncApp) + 'static) {
    in_a_window_over(ledger, async move |open, cx| {
        let settings = open.open_settings(cx);
        let page = settings.read_with(cx, |settings, _| settings.categories.clone());
        let shown = Shown { open, page };
        shown
            .until(cx, "the page", |page, _| page.shape().is_some())
            .await;
        test(shown, cx).await;
    });
}

#[test]
fn the_keys_move_through_each_table_and_tab_goes_between_them() {
    showing(synthetic(), async |shown, cx| {
        assert_eq!(shown.at(cx).as_deref(), Some("Bills"));
        shown.press("j down", cx);
        assert_eq!(shown.at(cx).as_deref(), Some("Entertainment"));
        shown.press("k up up", cx);
        assert_eq!(shown.at(cx).as_deref(), Some("Bills"));

        shown.press("tab", cx);
        assert_eq!(shown.at(cx).as_deref(), Some("GREENWAY"));
        shown.press("j j", cx);
        assert_eq!(shown.at(cx).as_deref(), Some("LANTERN COFFEE"));
        shown.press("shift-tab", cx);
        assert_eq!(shown.at(cx).as_deref(), Some("Bills"));
        shown.press("escape", cx);
        assert!(shown.open.settings(cx).is_none());
    });
}

#[test]
fn a_category_is_made_and_the_focus_goes_to_it() {
    showing(synthetic(), async |shown, cx| {
        shown.press("shift-tab enter", cx);
        shown.type_over("  groceries ", cx);
        shown.press("enter", cx);
        shown
            .until(cx, "the refusal", |page, cx| {
                matches!(&page.edit, Some(Edit::Name(dialog)) if dialog.read(cx).error.is_some())
            })
            .await;
        let error = shown.read(cx, |page, cx| match &page.edit {
            Some(Edit::Name(dialog)) => dialog.read(cx).error.clone(),
            _ => None,
        });
        assert_eq!(
            error.as_deref(),
            Some(
                "There\u{2019}s already a category called \u{201c}Groceries\u{201d}. Choose \
                 another name."
            )
        );

        shown.type_over("Travel", cx);
        shown.press("enter", cx);
        shown
            .until(cx, "the new row", |page, _| {
                page.edit.is_none() && page.category_ids().len() == 10
            })
            .await;
        assert_eq!(shown.at(cx).as_deref(), Some("Travel"));
        assert!(names(&shown.open.ledger).contains(&"Travel".to_owned()));
    });
}

#[test]
fn a_category_is_renamed_and_a_blank_name_is_refused() {
    showing(synthetic(), async |shown, cx| {
        shown.press("enter", cx);
        shown.type_over(" ", cx);
        shown.press("enter", cx);
        assert!(shown.read(cx, |page, cx| match &page.edit {
            Some(Edit::Name(dialog)) => dialog.read(cx).error.is_some(),
            _ => false,
        }));
        shown.type_over("Utilities", cx);
        shown.press("enter", cx);
        shown
            .until(cx, "the new name", |page, _| {
                let shape = page.shape().unwrap();
                let bills = page.category_at.unwrap();
                page.edit.is_none() && shape.category_name(bills) == "Utilities"
            })
            .await;
        assert_eq!(shown.at(cx).as_deref(), Some("Utilities"));
        assert!(!names(&shown.open.ledger).contains(&"Bills".to_owned()));
    });
}

#[test]
fn a_name_not_being_edited_follows_the_ledger_and_a_deleted_category_closes_its_dialog() {
    showing(synthetic(), async |shown, cx| {
        let ledger = shown.open.ledger.clone();
        let bills = named(&ledger, "Bills");
        shown.press("enter", cx);
        let renamed = stacktite_core::CategoryName::new("Utilities").unwrap();
        ledger.rename_category(bills, &renamed).unwrap();
        shown
            .until(cx, "the name", |page, cx| match &page.edit {
                Some(Edit::Name(dialog)) => dialog.read(cx).name.read(cx).text() == "Utilities",
                _ => false,
            })
            .await;
        ledger.delete_category(bills).unwrap();
        shown
            .until(cx, "the dialog to close", |page, _| page.edit.is_none())
            .await;
        assert_eq!(shown.at(cx).as_deref(), Some("Transport"));
    });
}

fn kind(ledger: &Ledger, name: &str) -> CategoryKind {
    let id = named(ledger, name);
    let (_, categories) = ledger.list_categories().unwrap();
    let mut categories = categories.into_iter();
    categories.find(|stored| stored.id == id).unwrap().kind
}

fn kind_shown(page: &CategoriesPage, cx: &App) -> Option<(CategoryKind, String)> {
    match &page.edit {
        Some(Edit::Name(dialog)) => {
            let dialog = dialog.read(cx);
            Some((dialog.kind, dialog.about_kind().to_string()))
        }
        _ => None,
    }
}

#[test]
fn a_category_with_a_target_goes_to_income_and_back_from_the_keyboard() {
    let ledger = synthetic();
    let gbp = Currency::new("GBP").unwrap();
    ledger
        .set_category_target(
            named(&ledger, "Bills"),
            Some(MonthlyTarget::new(Money::from_minor(9_000, gbp)).unwrap()),
        )
        .unwrap();
    showing(ledger, async |shown, cx| {
        let ledger = shown.open.ledger.clone();
        shown.press("enter", cx);
        let (before, about) = shown.read(cx, kind_shown).unwrap();
        assert_eq!(before, CategoryKind::Spending);
        assert!(!about.contains("target"));

        shown.press("tab right", cx);
        let (chosen, about) = shown.read(cx, kind_shown).unwrap();
        assert_eq!(chosen, CategoryKind::Income);
        assert!(about.contains("Its target of £90.00 is kept"), "{about}");
        assert_eq!(kind(&ledger, "Bills"), CategoryKind::Spending);

        shown.press("enter", cx);
        until_kind(&shown, cx, "Bills", CategoryKind::Income).await;
        assert_eq!(shown.at(cx).as_deref(), Some("Bills"));
        assert_eq!(target(&ledger, "Bills").as_deref(), Some("£90.00"));

        shown.press("enter tab left enter", cx);
        until_kind(&shown, cx, "Bills", CategoryKind::Spending).await;
        assert_eq!(target(&ledger, "Bills").as_deref(), Some("£90.00"));
    });
}

async fn until_kind(shown: &Shown, cx: &mut AsyncApp, name: &str, wanted: CategoryKind) {
    let id = named(&shown.open.ledger, name);
    shown
        .until(cx, "the stored kind", |page, _| {
            let row = page.shape().unwrap().category(id).unwrap();
            page.edit.is_none() && row.stored.kind == wanted
        })
        .await;
    assert_eq!(kind(&shown.open.ledger, name), wanted);
}

#[test]
fn a_new_category_starts_as_spending_and_can_be_made_as_income() {
    showing(synthetic(), async |shown, cx| {
        shown.press("shift-tab enter", cx);
        let (before, _) = shown.read(cx, kind_shown).unwrap();
        assert_eq!(before, CategoryKind::Spending);
        shown.type_over("Salary", cx);
        shown.press("tab right enter", cx);
        shown
            .until(cx, "the new row", |page, _| {
                page.edit.is_none() && page.category_ids().len() == 10
            })
            .await;
        assert_eq!(shown.at(cx).as_deref(), Some("Salary"));
        assert_eq!(kind(&shown.open.ledger, "Salary"), CategoryKind::Income);
        let hints = shown.in_window(cx, |page, window, _| page.hints(window));
        assert!(!hints.iter().any(|(key, _)| *key == "T"));
    });
}

#[test]
fn a_kind_follows_the_ledger_until_it_is_changed_and_a_half_typed_name_stays() {
    showing(synthetic(), async |shown, cx| {
        let ledger = shown.open.ledger.clone();
        let bills = named(&ledger, "Bills");
        shown.press("enter", cx);
        shown.type_over("Half typed", cx);
        ledger
            .set_category_kind(bills, CategoryKind::Income)
            .unwrap();
        shown
            .until(cx, "the kind", |page, cx| {
                kind_shown(page, cx).unwrap().0 == CategoryKind::Income
            })
            .await;

        shown.press("tab left", cx);
        let renamed = stacktite_core::CategoryName::new("Utilities").unwrap();
        ledger.rename_category(bills, &renamed).unwrap();
        shown
            .until(cx, "the new name", |page, _| {
                page.shape().unwrap().category_name(bills) == "Utilities"
            })
            .await;
        shown.read(cx, |page, cx| {
            assert_eq!(kind_shown(page, cx).unwrap().0, CategoryKind::Spending);
            let Some(Edit::Name(dialog)) = &page.edit else {
                panic!("the dialog closed");
            };
            assert_eq!(dialog.read(cx).name.read(cx).text(), "Half typed");
        });
    });
}

#[test]
fn a_target_is_set_changed_and_removed_in_its_row() {
    showing(synthetic(), async |shown, cx| {
        let ledger = shown.open.ledger.clone();
        shown.press("t", cx);
        shown.type_over("90", cx);
        shown.press("enter", cx);
        assert!(shown.read(cx, |page, _| page.target.is_none()));
        assert_eq!(shown.at(cx).as_deref(), Some("Bills"));
        let stored = |page: &CategoriesPage, wanted: Option<&str>| {
            let shape = page.shape().unwrap();
            let bills = shape.category(page.category_at.unwrap()).unwrap();
            let shown = bills.stored.target.map(|t| money::format(t.amount()));
            shown.as_deref() == wanted
        };
        shown
            .until(cx, "£90", |page, _| stored(page, Some("£90.00")))
            .await;
        until_target(&shown, cx, &ledger, Some("£90.00")).await;

        shown.press("t", cx);
        shown.type_over("JPY 30000.5", cx);
        shown.press("enter", cx);
        let error = shown.read(cx, |page, _| page.target.as_ref()?.error.clone());
        assert!(error.unwrap().contains("no decimal places"));
        shown.type_over("JPY 30000", cx);
        shown.press("tab", cx);
        assert_eq!(shown.at(cx).as_deref(), Some("GREENWAY"));
        until_target(&shown, cx, &ledger, Some("¥30,000")).await;

        shown.press("shift-tab t", cx);
        shown.type_over("1", cx);
        shown.press("escape", cx);
        assert!(shown.open.settings(cx).is_some());
        assert_eq!(target(&ledger, "Bills").as_deref(), Some("¥30,000"));

        shown.press("t", cx);
        shown.type_over("", cx);
        shown.press("enter", cx);
        until_target(&shown, cx, &ledger, None).await;
    });
}

async fn until_target(shown: &Shown, cx: &mut AsyncApp, ledger: &Ledger, wanted: Option<&str>) {
    let ledger = ledger.clone();
    let wanted = wanted.map(str::to_owned);
    shown
        .until(cx, "the stored target", move |_, _| {
            target(&ledger, "Bills") == wanted
        })
        .await;
}

#[test]
fn a_target_is_offered_in_the_newest_accounts_currency_and_never_for_income() {
    let ledger = synthetic();
    account_in(&ledger, "Kuwait", "KWD");
    let interest = ledger
        .create_category(
            &stacktite_core::CategoryName::new("Interest").unwrap(),
            CategoryKind::Income,
        )
        .unwrap();
    showing(ledger, async move |shown, cx| {
        let ledger = shown.open.ledger.clone();
        shown.press("t", cx);
        shown.type_over("1.234", cx);
        shown.press("enter", cx);
        until_target(&shown, cx, &ledger, Some("KWD 1.234")).await;

        shown.in_window(cx, |page, window, cx| {
            page.point_to(At::Category(interest.id), window, cx);
        });
        shown.press("t", cx);
        assert!(shown.read(cx, |page, _| page.target.is_none()));
        let hints = shown.in_window(cx, |page, window, _| page.hints(window));
        assert!(!hints.iter().any(|(key, _)| *key == "T"));
    });
}

#[test]
fn a_click_on_a_target_edits_it_and_a_click_elsewhere_saves_it() {
    showing(synthetic(), async |shown, cx| {
        let ledger = shown.open.ledger.clone();
        let bills = At::Category(named(&ledger, "Bills"));
        let eating_out = At::Category(named(&ledger, "Eating out"));
        shown.click_row(bills, px(330.), cx);
        assert!(shown.read(cx, |page, _| page.target.is_some() && page.edit.is_none()));
        shown.type_over("12", cx);
        shown.click_row(eating_out, px(330.), cx);
        until_target(&shown, cx, &ledger, Some("£12.00")).await;
        assert!(shown.read(cx, |page, _| page.edit.is_none()));
        shown.press("escape", cx);

        shown.click_row(eating_out, px(600.), cx);
        assert!(shown.read(cx, |page, _| matches!(page.edit, Some(Edit::Name(_)))));
    });
}

#[test]
fn a_category_in_use_says_what_happens_then_moves_its_rows() {
    let ledger = synthetic();
    let eating_out = named(&ledger, "Eating out");
    let gbp = Currency::new("GBP").unwrap();
    ledger
        .set_category_target(
            eating_out,
            Some(MonthlyTarget::new(Money::from_minor(100, gbp)).unwrap()),
        )
        .unwrap();
    showing(ledger, async move |shown, cx| {
        let ledger = shown.open.ledger.clone();
        shown.press("j backspace", cx);
        shown
            .until(cx, "the question", |page, _| page.delete.is_some())
            .await;
        assert_eq!(
            shown.question(cx).as_deref(),
            Some(
                "Its 2 transactions become uncategorised, and its 1 rule and its target are \
                 deleted.\nIt can\u{2019}t be undone."
            )
        );
        assert_eq!(ledger.list_rules().unwrap().1.len(), 2);

        shown.press("shift-tab enter down enter", cx);
        assert_eq!(
            shown.question(cx).as_deref(),
            Some(
                "Its 2 transactions and 1 rule move to Bills. Its target is deleted.\nIt \
                 can\u{2019}t be undone."
            )
        );

        let bar = paid(&ledger, "LANTERN BAR").id;
        ledger.set_category(&[bar], Some(eating_out)).unwrap();
        shown
            .until(cx, "the new count", |page, cx| match &page.delete {
                Some(Delete::Category(dialog)) => dialog.read(cx).counted.transactions == 3,
                _ => false,
            })
            .await;
        assert!(
            shown
                .question(cx)
                .unwrap()
                .starts_with("Its 3 transactions")
        );

        shown.press("tab enter", cx);
        shown
            .until(cx, "the category to go", |page, _| {
                page.delete.is_none() && !page.category_ids().contains(&eating_out)
            })
            .await;
        let bills = Some(named(&ledger, "Bills"));
        assert_eq!(paid(&ledger, "LANTERN COFFEE").category, bills);
        assert_eq!(paid(&ledger, "LANTERN BAR").category, bills);
        assert_eq!(shown.at(cx).as_deref(), Some("Entertainment"));
    });
}

#[test]
fn escape_from_the_question_goes_back_to_the_dialog_it_came_from() {
    showing(synthetic(), async |shown, cx| {
        shown.press("enter", cx);
        shown.type_over("Half typed", cx);
        shown.press("tab tab enter", cx);
        shown
            .until(cx, "the question", |page, _| page.delete.is_some())
            .await;
        assert_eq!(
            shown.question(cx).as_deref(),
            Some("No transactions or rules use it.\nIt can\u{2019}t be undone.")
        );
        shown.press("enter", cx);
        let kept = shown.read(cx, |page, cx| match (&page.delete, &page.edit) {
            (None, Some(Edit::Name(dialog))) => dialog.read(cx).name.read(cx).text().to_owned(),
            _ => panic!("the edit is gone"),
        });
        assert_eq!(kept, "Half typed");
        shown.press("escape", cx);
        assert_eq!(shown.at(cx).as_deref(), Some("Bills"));
        assert!(names(&shown.open.ledger).contains(&"Bills".to_owned()));
    });
}

#[test]
fn a_rule_is_deleted_after_a_yes_and_undone_from_the_footer() {
    showing(synthetic(), async |shown, cx| {
        let ledger = shown.open.ledger.clone();
        shown.press("tab j delete", cx);
        assert_eq!(
            shown.question(cx).as_deref(),
            Some(
                "The 2 rows it set stay in Eating out, and other rules can still change them. New \
                 rows with this bank text won\u{2019}t be set by it.\nYou can undo this from \
                 Settings."
            )
        );
        assert_eq!(ledger.list_rules().unwrap().1.len(), 2);

        shown.press("tab enter", cx);
        shown
            .until(cx, "the rule to go", |page, _| {
                page.delete.is_none() && page.rule_ids().len() == 1
            })
            .await;
        assert_eq!(
            shown.done(cx).as_deref(),
            Some("LANTERN COFFEE rule deleted")
        );
        assert_eq!(shown.at(cx).as_deref(), Some("GREENWAY"));
        assert_eq!(
            paid(&ledger, "LANTERN COFFEE").set_by,
            Some(SetBy::Rule(None))
        );

        shown.press("ctrl-z", cx);
        shown
            .until(cx, "the rule to come back", |page, _| {
                page.rule_ids().len() == 2
            })
            .await;
        assert_eq!(shown.done(cx), None);
    });
}

#[test]
fn editing_a_rule_counts_as_it_is_typed_and_sets_the_earlier_rows() {
    showing(synthetic(), async |shown, cx| {
        let ledger = shown.open.ledger.clone();
        shown.press("tab j enter", cx);
        let refused = |page: &CategoriesPage, cx: &App| match &page.edit {
            Some(Edit::Rule(dialog)) => dialog.read(cx).refused(),
            _ => None,
        };
        shown.type_over("greenway", cx);
        shown
            .until(cx, "the refusal", |page, cx| refused(page, cx).is_some())
            .await;
        shown.press("enter", cx);
        assert!(shown.read(cx, |page, _| page.edit.is_some()));

        shown.type_over("lantern", cx);
        shown
            .until(cx, "the count", |page, cx| match &page.edit {
                Some(Edit::Rule(dialog)) => matches!(
                    &dialog.read(cx).count,
                    Count::Known(_, edit) if (edit.matching, edit.kept, edit.to_set) == (3, 2, 1)
                ),
                _ => false,
            })
            .await;
        shown.press("enter", cx);
        shown
            .until(cx, "the rule to change", |page, _| {
                let rules = &page.shape().unwrap().rules;
                page.edit.is_none() && rules.iter().any(|rule| rule.transactions == 3)
            })
            .await;
        assert_eq!(shown.done(cx).as_deref(), Some("lantern rule changed"));
        let eating_out = Some(named(&ledger, "Eating out"));
        assert_eq!(paid(&ledger, "LANTERN BAR").category, eating_out);
        assert_eq!(shown.at(cx).as_deref(), Some("lantern"));

        shown.press("ctrl-z", cx);
        shown
            .until(cx, "the undo", |page, _| {
                let rules = &page.shape().unwrap().rules;
                rules
                    .iter()
                    .any(|rule| rule.rule.words.as_str() == "LANTERN COFFEE")
            })
            .await;
        assert_eq!(paid(&ledger, "LANTERN BAR").category, None);
    });
}

#[test]
fn a_rule_can_go_from_a_category_to_a_transfer() {
    showing(synthetic(), async |shown, cx| {
        let ledger = shown.open.ledger.clone();
        shown.press("tab enter tab enter", cx);
        shown.press("down down down down down down enter", cx);
        shown
            .until(cx, "the transfer", |page, cx| match &page.edit {
                Some(Edit::Rule(dialog)) => matches!(
                    &dialog.read(cx).count,
                    Count::Known(rule, _) if matches!(rule.action, RuleAction::Transfer(_))
                ),
                _ => false,
            })
            .await;
        shown.press("shift-tab enter", cx);
        shown
            .until(cx, "the edit", |page, _| page.edit.is_none())
            .await;
        assert!(paid(&ledger, "GREENWAY").transfer.is_some());
    });
}

#[test]
fn a_rule_deleted_somewhere_else_closes_its_dialog() {
    showing(synthetic(), async |shown, cx| {
        let ledger = shown.open.ledger.clone();
        shown.press("tab enter", cx);
        let id = shown.read(cx, |page, _| page.rule_at().unwrap());
        ledger.delete_rule(id).unwrap();
        shown
            .until(cx, "the dialog to close", |page, _| {
                page.edit.is_none() && page.rule_ids().len() == 1
            })
            .await;
        assert_eq!(shown.at(cx).as_deref(), Some("LANTERN COFFEE"));
    });
}

#[test]
fn a_long_list_of_rules_draws_only_those_on_screen_and_follows_the_focus() {
    let ledger = Ledger::open_in_memory().unwrap();
    let bills = named(&ledger, "Bills");
    for number in 0..300 {
        let rule = rule(&format!("SHOP {number:03}"), bills);
        ledger.create_rule(&rule, None).unwrap();
    }
    showing(ledger, async |shown, cx| {
        shown.press("tab", cx);
        for _ in 0..60 {
            shown.press("j", cx);
        }
        assert_eq!(shown.at(cx).as_deref(), Some("SHOP 060"));
        let (list, row, first) = shown.read(cx, |page, _| {
            let at = At::Rule(page.rule_at.unwrap());
            let bounds = |at| page.list.bounds_for_item(page.index_of(at).unwrap());
            let first = At::Rule(page.rule_ids()[0]);
            (page.list.viewport_bounds(), bounds(at), bounds(first))
        });
        let row = row.expect("the row in focus is drawn");
        assert!(row.top() >= list.top() && row.bottom() <= list.bottom());
        assert!(first.is_none());
    });
}

#[test]
fn a_ledger_without_categories_or_rules_says_how_they_are_made() {
    let ledger = Ledger::open_in_memory().unwrap();
    for name in names(&ledger) {
        ledger.delete_category(named(&ledger, &name)).unwrap();
    }
    showing(ledger, async |shown, cx| {
        assert_eq!(
            shown.read(cx, |page, _| page.items.clone()),
            [
                Item::CategoriesHead,
                Item::NoCategories,
                Item::RulesHead,
                Item::NoRules
            ]
        );
        shown.press("j enter t delete ctrl-z", cx);
        assert!(shown.read(cx, |page, _| page.dialog().is_none()));
        shown.press("tab tab tab tab enter", cx);
        assert!(shown.read(cx, |page, _| page.edit.is_some()));
    });
}

#[test]
fn a_click_beside_the_rows_leaves_the_focus_where_it_was() {
    showing(synthetic(), async |shown, cx| {
        shown.press("j", cx);
        let heading = shown.read(cx, |page, _| {
            let head = page.list.bounds_for_item(0).unwrap();
            point(head.left() + theme::SPACING_16, head.top() + px(40.))
        });
        shown.click(heading, cx);
        assert_eq!(shown.at(cx).as_deref(), Some("Eating out"));
        let greenway = shown.read(cx, |page, _| At::Rule(page.rule_ids()[0]));
        shown.in_window(cx, |page, window, cx| page.point_to(greenway, window, cx));
        shown.click(heading, cx);
        assert_eq!(shown.at(cx).as_deref(), Some("GREENWAY"));
    });
}

#[test]
fn deleting_the_last_rule_gives_the_focus_to_the_categories() {
    let ledger = synthetic();
    let (_, rules) = ledger.list_rules().unwrap();
    ledger.delete_rule(rules[0].id).unwrap();
    showing(ledger, async |shown, cx| {
        shown.press("tab backspace tab enter", cx);
        shown
            .until(cx, "no rules", |page, _| page.rule_ids().is_empty())
            .await;
        assert_eq!(shown.at(cx).as_deref(), Some("Bills"));
    });
}

#[test]
fn leaving_the_dialog_takes_back_a_question_still_being_counted() {
    showing(synthetic(), async |shown, cx| {
        shown.press("enter tab tab enter escape", cx);
        for _ in 0..20 {
            let wait = Duration::from_millis(5);
            cx.background_executor().timer(wait).await;
            shown.open.draw(cx);
        }
        assert!(shown.read(cx, |page, _| page.dialog().is_none()));
    });
}
