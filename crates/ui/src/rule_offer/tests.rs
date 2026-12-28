use std::time::Duration;

use gpui::AsyncApp;
use stacktite_ledger::{
    CategoryId, ChosenPeriod, Ledger, RuleAction, RuleWords, SetBy, StoredTransaction,
    TransactionFilter,
};

use super::*;
use crate::synthetic::{account, import_lines};
use crate::tests::{Open, in_a_window_over};

struct Shown {
    open: Open,
    offer: Entity<RuleOffer>,
}

impl Shown {
    fn draw(&self, cx: &mut AsyncApp) {
        self.open.draw(cx);
        self.open.draw(cx);
    }

    fn press(&self, keys: &'static str, cx: &mut AsyncApp) {
        for key in keys.split(' ') {
            self.open.press(key, cx);
            self.open.draw(cx);
        }
    }

    async fn until(
        &self,
        cx: &mut AsyncApp,
        what: &str,
        reached: impl Fn(&RuleOffer, &App) -> bool,
    ) {
        for _ in 0..500 {
            self.draw(cx);
            if self.offer.read_with(cx, &reached) {
                return;
            }
            pause(cx).await;
        }
        panic!("never got there: {what}");
    }

    async fn settle(&self, cx: &mut AsyncApp) {
        for _ in 0..12 {
            pause(cx).await;
            self.draw(cx);
        }
    }

    async fn until_offered(&self, cx: &mut AsyncApp, expected: (&str, usize, usize)) {
        self.until(cx, "the offer", |offer, _| {
            offered(offer)
                .as_ref()
                .map(|(words, others, set)| (&**words, *others, *set))
                == Some(expected)
        })
        .await;
    }

    fn is_offering(&self, cx: &mut AsyncApp) -> bool {
        self.offer.read_with(cx, |offer, _| offer.shown().is_some())
    }

    fn is_editing(&self, cx: &mut AsyncApp) -> bool {
        self.offer.read_with(cx, |offer, _| offer.form().is_some())
    }

    fn done(&self, cx: &mut AsyncApp) -> Option<String> {
        self.offer.read_with(cx, |offer, cx| {
            let last = offer.changes.read(cx).last();
            last.map(|done| format!("{} {}", done.rows, done.what))
        })
    }

    fn problem(&self, cx: &mut AsyncApp) -> Option<String> {
        self.offer.read_with(cx, |offer, cx| {
            let problem = offer.changes.read(cx).problem();
            problem.map(ToString::to_string)
        })
    }

    fn stored(&self) -> Vec<StoredTransaction> {
        let everything = TransactionFilter::everything();
        let (_, page) = self
            .open
            .ledger
            .list_transactions(&everything, None, 100)
            .unwrap();
        page.transactions
    }

    fn set_by_rules(&self) -> usize {
        let by_rule = |row: &&StoredTransaction| matches!(row.set_by, Some(SetBy::Rule(_)));
        self.stored().iter().filter(by_rule).count()
    }

    fn rules(&self) -> Vec<(String, CategoryId)> {
        let (_, rules) = self.open.ledger.list_rules().unwrap();
        let into = |action| match action {
            RuleAction::Category(category) => category,
            RuleAction::Transfer(_) => panic!("a transfer rule"),
        };
        rules
            .into_iter()
            .map(|stored| {
                let words = stored.rule.words.as_str().to_owned();
                (words, into(stored.rule.action))
            })
            .collect()
    }

    fn named(&self, name: &str) -> CategoryId {
        let (_, categories) = self.open.ledger.list_categories().unwrap();
        let found = categories
            .iter()
            .find(|stored| stored.category.name.as_str() == name);
        found.unwrap().id
    }

    fn review_is_open(&self, cx: &mut AsyncApp) -> bool {
        self.open
            .shell
            .read_with(cx, |shell, _| shell.review.is_some())
    }

    fn focused(&self, cx: &mut AsyncApp, handle: impl Fn(&RuleOffer, &App) -> FocusHandle) -> bool {
        let handle = self.offer.read_with(cx, |offer, cx| handle(offer, cx));
        self.open
            .window
            .update(cx, |_, window, _| handle.is_focused(window))
            .unwrap()
    }
}

async fn pause(cx: &mut AsyncApp) {
    let wait = Duration::from_millis(10);
    cx.background_executor().timer(wait).await;
}

fn offered(offer: &RuleOffer) -> Option<(String, usize, usize)> {
    let rule = &offer.shown()?.offer.rule;
    let words = rule.words.as_str().to_owned();
    Some((words, rule.others, rule.matches.to_set))
}

fn matching(offer: &RuleOffer) -> Option<(usize, usize)> {
    offer.form()?.counted()
}

fn a_month_of(payees: &[&str]) -> Ledger {
    let ledger = Ledger::open_in_memory().unwrap();
    let current = account(&ledger, "Current");
    import_rows(&ledger, current, "2026-11", payees);
    ledger.choose_period(ChosenPeriod::AllTime).unwrap();
    ledger
}

fn import_rows(ledger: &Ledger, into: stacktite_ledger::AccountId, month: &str, payees: &[&str]) {
    let days: Vec<_> = (1..=payees.len())
        .map(|day| format!("{month}-{day:02}"))
        .collect();
    let lines: Vec<_> = days
        .iter()
        .zip(payees)
        .map(|(day, payee)| (&**day, -340, *payee))
        .collect();
    import_lines(ledger, into, &lines);
}

const MONTH: [&str; 6] = [
    "LANTERN COFFEE",
    "RIVERSIDE",
    "LANTERN COFFEE",
    "LANTERN BAR",
    "LANTERN COFFEE",
    "GYM",
];

fn showing(ledger: Ledger, test: impl AsyncFnOnce(Shown, &mut AsyncApp) + 'static) {
    in_a_window_over(ledger, async move |open, cx| {
        let offer = open
            .shell
            .read_with(cx, |shell, _| shell.rule_offer.clone());
        test(Shown { open, offer }, cx).await;
    });
}

fn in_review(payees: &[&str], test: impl AsyncFnOnce(Shown, &mut AsyncApp) + 'static) {
    showing(a_month_of(payees), async |shown, cx| {
        shown.settle(cx).await;
        shown.press("r", cx);
        shown.settle(cx).await;
        assert!(shown.review_is_open(cx));
        test(shown, cx).await;
    });
}

fn in_the_ledger(payees: &[&str], test: impl AsyncFnOnce(Shown, &mut AsyncApp) + 'static) {
    showing(a_month_of(payees), async |shown, cx| {
        shown.press("ctrl-2", cx);
        shown.settle(cx).await;
        test(shown, cx).await;
    });
}

#[test]
fn a_category_set_by_hand_offers_a_rule_that_sets_as_many_rows_as_it_says() {
    in_review(&MONTH, async |shown, cx| {
        shown.press("enter e a t enter", cx);
        shown.until_offered(cx, ("LANTERN COFFEE", 2, 2)).await;
        shown.press("escape m", cx);
        shown
            .until(cx, "the rule", |offer, _| offer.shown().is_none())
            .await;
        shown.settle(cx).await;
        let eating_out = shown.named("Eating out");
        assert_eq!(shown.rules(), [("LANTERN COFFEE".to_owned(), eating_out)]);
        assert_eq!(shown.set_by_rules(), 2);
        assert_eq!(
            shown.done(cx).as_deref(),
            Some("Rule made \u{b7} 2 rows set to Eating out")
        );

        shown.press("ctrl-z", cx);
        shown.settle(cx).await;
        assert!(shown.rules().is_empty());
        let set: Vec<_> = shown
            .stored()
            .into_iter()
            .filter_map(|row| row.category)
            .collect();
        assert_eq!(set, [eating_out]);
        assert!(shown.review_is_open(cx));
        assert!(!shown.is_offering(cx));
    });
}

#[test]
fn the_offer_stays_while_the_next_rows_are_done_and_its_keys_are_typed_as_letters() {
    in_review(&MONTH, async |shown, cx| {
        shown.press("enter e a t enter", cx);
        shown.until_offered(cx, ("LANTERN COFFEE", 2, 2)).await;
        shown.press("m e enter", cx);
        shown.settle(cx).await;
        assert!(shown.rules().is_empty());
        shown.until_offered(cx, ("LANTERN COFFEE", 2, 2)).await;
        assert!(!shown.is_editing(cx));

        shown.press("escape j k j", cx);
        shown.settle(cx).await;
        assert!(shown.is_offering(cx));
    });
}

#[test]
fn a_newer_offer_replaces_an_older_one_and_the_counts_follow_the_ledger() {
    in_review(&MONTH, async |shown, cx| {
        shown.press("enter e a t enter escape", cx);
        shown.until_offered(cx, ("LANTERN COFFEE", 2, 2)).await;
        shown.press("j enter b i l enter escape", cx);
        shown.until_offered(cx, ("LANTERN COFFEE", 2, 1)).await;
        let bills = shown.named("Bills");
        shown.press("m", cx);
        shown.settle(cx).await;
        assert_eq!(shown.rules(), [("LANTERN COFFEE".to_owned(), bills)]);
        assert_eq!(shown.set_by_rules(), 1);
    });
}

#[test]
fn escape_waves_the_offer_away_before_it_closes_the_sheet() {
    in_review(&MONTH, async |shown, cx| {
        shown.press("enter e a t enter escape", cx);
        shown.until_offered(cx, ("LANTERN COFFEE", 2, 2)).await;
        shown.press("escape", cx);
        assert!(!shown.is_offering(cx));
        assert!(shown.review_is_open(cx));
        shown.settle(cx).await;
        assert!(!shown.is_offering(cx));

        shown.press("j enter e a t enter escape", cx);
        shown.until_offered(cx, ("LANTERN COFFEE", 2, 1)).await;
        shown.press("escape escape", cx);
        assert!(!shown.review_is_open(cx));
    });
}

#[test]
fn nothing_is_offered_after_a_transfer_or_for_text_no_other_row_has() {
    in_review(&MONTH, async |shown, cx| {
        shown.press("t enter escape", cx);
        shown.settle(cx).await;
        assert!(shown.stored().iter().any(|row| row.transfer.is_some()));
        assert!(!shown.is_offering(cx));
        shown.press("enter e a t enter escape", cx);
        shown.settle(cx).await;
        assert!(shown.stored().iter().any(|row| row.category.is_some()));
        assert!(!shown.is_offering(cx));
    });
}

#[test]
fn the_form_counts_as_the_user_types_and_makes_the_rule_it_shows() {
    in_review(&MONTH, async |shown, cx| {
        shown.press("enter e a t enter escape", cx);
        shown.until_offered(cx, ("LANTERN COFFEE", 2, 2)).await;
        shown.press("e", cx);
        assert!(shown.is_editing(cx));
        assert_eq!(
            shown.offer.read_with(cx, |offer, _| matching(offer)),
            Some((3, 2))
        );
        shown.press("ctrl-backspace backspace", cx);
        shown
            .until(cx, "the shorter count", |offer, _| {
                matching(offer) == Some((4, 3))
            })
            .await;

        shown.press("tab enter b i l enter", cx);
        assert!(shown.is_editing(cx));
        shown.press("ctrl-enter", cx);
        shown.settle(cx).await;
        let bills = shown.named("Bills");
        assert_eq!(shown.rules(), [("LANTERN".to_owned(), bills)]);
        assert_eq!(shown.set_by_rules(), 3);
        assert_eq!(
            shown.done(cx).as_deref(),
            Some("Rule made \u{b7} 3 rows set to Bills")
        );
        assert!(!shown.is_offering(cx));
        shown.press("escape", cx);
        assert!(!shown.review_is_open(cx));
    });
}

#[test]
fn the_form_can_leave_the_earlier_rows_alone_and_escape_goes_back_to_the_strip() {
    in_review(&MONTH, async |shown, cx| {
        shown.press("enter e a t enter escape", cx);
        shown.until_offered(cx, ("LANTERN COFFEE", 2, 2)).await;
        shown.press("e escape", cx);
        assert!(!shown.is_editing(cx));
        assert!(shown.is_offering(cx));

        shown.press("e tab tab space ctrl-enter", cx);
        shown.settle(cx).await;
        assert_eq!(shown.rules().len(), 1);
        assert_eq!(shown.set_by_rules(), 0);
        assert_eq!(shown.done(cx).as_deref(), Some("Rule made for Eating out"));
    });
}

#[test]
fn undo_in_the_words_puts_them_back_before_it_undoes_the_row() {
    in_review(&MONTH, async |shown, cx| {
        shown.press("enter e a t enter escape", cx);
        shown.until_offered(cx, ("LANTERN COFFEE", 2, 2)).await;
        shown.press("e x x ctrl-z", cx);
        assert!(shown.is_editing(cx));
        let words = shown
            .offer
            .read_with(cx, |offer, cx| offer.form().unwrap().words_typed(cx));
        assert_eq!(words, "LANTERN COFFEE");
        shown.press("ctrl-z", cx);
        shown.settle(cx).await;
        assert!(!shown.is_offering(cx));
        assert!(shown.stored().iter().all(|row| row.category.is_none()));
        assert!(shown.review_is_open(cx));
    });
}

#[test]
fn undo_in_the_open_category_list_clears_its_letters_and_keeps_the_form() {
    in_review(&MONTH, async |shown, cx| {
        shown.press("enter e a t enter escape", cx);
        shown.until_offered(cx, ("LANTERN COFFEE", 2, 2)).await;
        shown.press("e tab enter b i l ctrl-z", cx);
        shown.settle(cx).await;
        assert!(shown.is_editing(cx));
        assert!(shown.stored().iter().any(|row| row.category.is_some()));
    });
}

#[test]
fn undo_puts_the_words_back_in_the_ledger_too() {
    in_the_ledger(&MONTH, async |shown, cx| {
        shown.press("j j enter e a t enter", cx);
        shown.until_offered(cx, ("LANTERN COFFEE", 2, 2)).await;
        shown.press("e x x ctrl-z", cx);
        shown.settle(cx).await;
        let words = shown
            .offer
            .read_with(cx, |offer, cx| offer.form().unwrap().words_typed(cx));
        assert_eq!(words, "LANTERN COFFEE");
        assert!(shown.stored().iter().any(|row| row.category.is_some()));
    });
}

#[test]
fn no_rule_is_made_while_its_category_is_still_being_chosen() {
    in_review(&MONTH, async |shown, cx| {
        shown.press("enter e a t enter escape", cx);
        shown.until_offered(cx, ("LANTERN COFFEE", 2, 2)).await;
        shown.press("e tab enter b i l ctrl-enter", cx);
        shown.settle(cx).await;
        assert!(shown.rules().is_empty());
        shown.press("enter ctrl-enter", cx);
        shown.settle(cx).await;
        let bills = shown.named("Bills");
        assert_eq!(shown.rules(), [("LANTERN COFFEE".to_owned(), bills)]);
    });
}

#[test]
fn new_words_are_never_sent_with_the_count_of_the_old_ones() {
    in_review(&MONTH, async |shown, cx| {
        shown.press("enter e a t enter escape", cx);
        shown.until_offered(cx, ("LANTERN COFFEE", 2, 2)).await;
        shown.press("e ctrl-a g y m ctrl-enter", cx);
        shown.settle(cx).await;
        assert_eq!(shown.problem(cx), None);
        if shown.is_editing(cx) {
            shown.press("ctrl-enter", cx);
            shown.settle(cx).await;
        }
        assert_eq!(shown.rules()[0].0, "gym");
        assert_eq!(shown.set_by_rules(), 1);
    });
}

#[test]
fn undoing_the_choice_takes_its_offer_away_even_when_the_row_had_another_category() {
    in_the_ledger(&MONTH, async |shown, cx| {
        shown.press("j j enter b i l enter", cx);
        shown.until_offered(cx, ("LANTERN COFFEE", 2, 2)).await;
        shown.press("escape enter e a t enter", cx);
        shown.until_offered(cx, ("LANTERN COFFEE", 2, 2)).await;
        shown.press("ctrl-z", cx);
        shown.settle(cx).await;
        assert!(!shown.is_offering(cx));
        let bills = Some(shown.named("Bills"));
        assert!(shown.stored().iter().any(|row| row.category == bills));
    });
}

#[test]
fn words_that_cannot_make_a_rule_make_none() {
    in_review(&MONTH, async |shown, cx| {
        shown.press("enter e a t enter escape", cx);
        shown.until_offered(cx, ("LANTERN COFFEE", 2, 2)).await;
        shown.press("e ctrl-a backspace ctrl-enter", cx);
        shown.settle(cx).await;
        assert!(shown.is_editing(cx));
        assert!(shown.rules().is_empty());
        shown.press("g y m", cx);
        shown
            .until(cx, "the count", |offer, _| matching(offer) == Some((1, 1)))
            .await;
        shown.press("ctrl-enter", cx);
        shown.settle(cx).await;
        assert_eq!(shown.rules()[0].0, "gym");
        assert_eq!(shown.set_by_rules(), 1);
    });
}

#[test]
fn a_rule_is_refused_when_its_rows_changed_and_the_offer_then_shows_the_new_count() {
    in_review(&MONTH, async |shown, cx| {
        shown.press("enter e a t enter escape", cx);
        shown.until_offered(cx, ("LANTERN COFFEE", 2, 2)).await;
        let current = shown.stored()[0].account;
        import_rows(&shown.open.ledger, current, "2026-10", &["LANTERN COFFEE"]);
        shown.press("m", cx);
        shown.until_offered(cx, ("LANTERN COFFEE", 3, 3)).await;
        shown.settle(cx).await;
        assert!(shown.rules().is_empty());
        let problem = shown.problem(cx).unwrap();
        assert!(
            problem.contains("changed after they were counted"),
            "{problem}"
        );

        shown.press("m", cx);
        shown.settle(cx).await;
        assert_eq!(shown.set_by_rules(), 3);
        assert_eq!(shown.problem(cx), None);
    });
}

#[test]
fn a_rule_made_somewhere_else_takes_the_offer_away() {
    in_review(&MONTH, async |shown, cx| {
        shown.press("enter e a t enter escape", cx);
        shown.until_offered(cx, ("LANTERN COFFEE", 2, 2)).await;
        shown.press("e", cx);
        assert!(shown.is_editing(cx));
        let rule = Rule {
            words: RuleWords::new("coffee").unwrap(),
            action: RuleAction::Category(shown.named("Bills")),
        };
        shown.open.ledger.create_rule(&rule, None).unwrap();
        for _ in 0..200 {
            if !shown.is_offering(cx) {
                break;
            }
            pause(cx).await;
            shown.draw(cx);
        }
        assert!(!shown.is_offering(cx));
        shown.press("j enter", cx);
        assert!(shown.review_is_open(cx));
    });
}

#[test]
fn the_ledger_offers_at_its_foot_and_says_what_the_rule_set() {
    in_the_ledger(&MONTH, async |shown, cx| {
        shown.press("j j enter e a t enter", cx);
        shown.until_offered(cx, ("LANTERN COFFEE", 2, 2)).await;
        shown.press("j", cx);
        assert!(shown.is_offering(cx));
        shown.press("m", cx);
        shown
            .until(cx, "the rule", |offer, _| {
                matches!(offer.phase, Phase::Made)
            })
            .await;
        assert_eq!(shown.set_by_rules(), 2);
        let foot = |cx: &mut AsyncApp| {
            let offer = shown.offer.clone();
            cx.update(|cx| made(&offer, cx).is_some())
        };
        assert!(foot(cx));
        shown.press("ctrl-z", cx);
        shown.settle(cx).await;
        assert!(shown.rules().is_empty());
        assert!(!foot(cx));
    });
}

#[test]
fn several_rows_set_together_in_the_ledger_offer_one_rule() {
    in_the_ledger(&["GYM", "GYM", "GYM", "RIVERSIDE"], async |shown, cx| {
        shown.press("j j shift-j enter b i l enter", cx);
        shown.until_offered(cx, ("GYM", 1, 1)).await;
        shown.press("escape", cx);
        assert!(!shown.is_offering(cx));
    });
}

#[test]
fn the_offer_follows_from_the_ledger_into_review_and_only_shows_in_those_two() {
    in_the_ledger(&MONTH, async |shown, cx| {
        shown.press("j j enter e a t enter", cx);
        shown.until_offered(cx, ("LANTERN COFFEE", 2, 2)).await;
        shown.press("ctrl-4 m", cx);
        shown.settle(cx).await;
        assert!(shown.rules().is_empty());
        shown.press("r", cx);
        shown.settle(cx).await;
        shown.press("e", cx);
        assert!(shown.is_editing(cx));
        assert!(shown.focused(cx, |offer, cx| offer.focus_order(cx)[0].clone()));
        shown.press("escape escape escape", cx);
        assert!(!shown.review_is_open(cx));
        assert!(!shown.is_offering(cx));
    });
}
