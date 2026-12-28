use std::time::Duration;

use gpui::{
    AsyncApp, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, Pixels, PlatformInput, Point,
    point,
};
use stacktite_ledger::{ChosenPeriod, StoredTransaction, TransactionFilter};

use super::*;
use crate::import_sheet::model::Committed;
use crate::import_sheet::{ImportSheet, ImportSheetEvent};
use crate::period::months::tests::range;
use crate::synthetic::{account, account_in, import_lines};
use crate::tests::{Open, in_a_window_over};

struct Shown {
    open: Open,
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

    fn sheet(&self, cx: &mut AsyncApp) -> Option<Entity<ReviewSheet>> {
        self.open
            .shell
            .read_with(cx, |shell, _| shell.review.clone())
    }

    fn read<R>(&self, cx: &mut AsyncApp, read: impl FnOnce(&ReviewSheet, &App) -> R) -> R {
        let sheet = self.sheet(cx).expect("the sheet is open");
        sheet.read_with(cx, read)
    }

    async fn until(&self, cx: &mut AsyncApp, reached: impl Fn(&ReviewSheet, &App) -> bool) {
        for _ in 0..500 {
            self.draw(cx);
            if self.read(cx, &reached) {
                return;
            }
            pause(cx, 10).await;
        }
        let state = self.read(cx, |sheet, _| described(sheet));
        panic!("the sheet never got there: {state:?}");
    }

    async fn until_listed(&self, cx: &mut AsyncApp, expected: &[&str]) {
        self.until(cx, |sheet, _| described(sheet) == expected)
            .await;
    }

    async fn until_counted(&self, cx: &mut AsyncApp, count: usize) {
        for _ in 0..500 {
            self.draw(cx);
            if self.counted(cx) == count {
                return;
            }
            pause(cx, 10).await;
        }
        panic!("the sidebar still counts {}", self.counted(cx));
    }

    async fn settle(&self, cx: &mut AsyncApp) {
        for _ in 0..5 {
            pause(cx, 30).await;
            self.draw(cx);
        }
    }

    async fn open_review(&self, cx: &mut AsyncApp) {
        self.press("r", cx);
        self.until(cx, |sheet, _| sheet.shape().is_some()).await;
    }

    fn counted(&self, cx: &mut AsyncApp) -> usize {
        self.open
            .shell
            .read_with(cx, |shell, cx| shell.review_count.read(cx).count())
    }

    fn cursor(&self, cx: &mut AsyncApp) -> Option<String> {
        self.read(cx, |sheet, _| sheet.list.at_cursor().map(name))
    }

    fn is_editing(&self, cx: &mut AsyncApp) -> bool {
        self.read(cx, |sheet, _| sheet.editing.is_some())
    }

    fn footer(&self, cx: &mut AsyncApp) -> Option<String> {
        self.read(cx, |sheet, cx| {
            let last = sheet.changes.read(cx).last();
            last.filter(|_| sheet.undoable(cx))
                .map(|done| format!("{} {}", done.rows, done.what))
        })
    }

    fn stored(&self) -> Vec<StoredTransaction> {
        let everything = TransactionFilter::everything();
        let (_, page) = self
            .open
            .ledger
            .list_transactions(&everything, None, 500)
            .unwrap();
        page.transactions
    }

    fn find(&self, payee: &str) -> StoredTransaction {
        self.stored()
            .into_iter()
            .find(|row| row.transaction.payee == payee)
            .unwrap()
    }

    fn named(&self, name: &str) -> CategoryId {
        let (_, categories) = self.open.ledger.list_categories().unwrap();
        categories
            .iter()
            .find(|stored| stored.category.name.as_str() == name)
            .unwrap()
            .id
    }

    fn field_of(&self, index: usize, cx: &mut AsyncApp) -> Point<Pixels> {
        let list = self.read(cx, |sheet, _| sheet.scroll.0.borrow().base_handle.bounds());
        point(
            list.right() - px(200.),
            list.top() + theme::SPACING_REVIEW_ROW * index as f32 + px(26.),
        )
    }

    fn click(&self, position: Point<Pixels>, click_count: usize, cx: &mut AsyncApp) {
        let (button, modifiers) = (MouseButton::Left, Modifiers::default());
        let down = MouseDownEvent {
            button,
            position,
            modifiers,
            click_count,
            first_mouse: false,
        };
        let up = MouseUpEvent {
            button,
            position,
            modifiers,
            click_count,
        };
        for input in [PlatformInput::MouseDown(down), PlatformInput::MouseUp(up)] {
            self.open
                .window
                .update(cx, |_, window, cx| {
                    window.dispatch_event(input, cx);
                })
                .unwrap();
            self.draw(cx);
        }
    }
}

async fn pause(cx: &mut AsyncApp, millis: u64) {
    let wait = Duration::from_millis(millis);
    cx.background_executor().timer(wait).await;
}

fn name(item: &Item) -> String {
    match item {
        Item::Row(row) => row.description.to_string(),
        Item::Pair(pair) => format!("{} as a pair", pair.description),
    }
}

fn described(sheet: &ReviewSheet) -> Vec<String> {
    sheet.list.rows().iter().map(name).collect()
}

fn showing(ledger: Ledger, test: impl AsyncFnOnce(Shown, &mut AsyncApp) + 'static) {
    in_a_window_over(ledger, async move |open, cx| {
        test(Shown { open }, cx).await;
    });
}

fn five_rows() -> Ledger {
    let ledger = Ledger::open_in_memory().unwrap();
    let current = account(&ledger, "Current");
    let card = account(&ledger, "Card");
    import_lines(
        &ledger,
        current,
        &[
            ("2026-10-05", -900, "OLD"),
            ("2026-11-02", -450, "PARKING"),
            ("2026-11-04", -22_138, "HARDWARE"),
            ("2026-11-14", -45_000, "CARD PAYMENT"),
            ("2026-11-18", -3_200, "GYM"),
        ],
    );
    import_lines(&ledger, card, &[("2026-11-16", 45_000, "THANK YOU")]);
    ledger
}

const ALL: [&str; 4] = ["PARKING", "HARDWARE", "CARD PAYMENT as a pair", "GYM"];

#[test]
fn sixty_rows_and_a_transfer_are_cleared_from_the_keyboard_alone() {
    let ledger = Ledger::open_in_memory().unwrap();
    let current = account(&ledger, "Current");
    let card = account(&ledger, "Card");
    let days: Vec<_> = (0..60)
        .map(|n| format!("2026-11-{:02}", n / 2 + 1))
        .collect();
    let lines: Vec<_> = days.iter().map(|day| (&**day, -100, "SHOP")).collect();
    import_lines(&ledger, current, &lines);
    import_lines(&ledger, current, &[("2026-11-10", -45_000, "PAYMENT")]);
    import_lines(&ledger, card, &[("2026-11-10", 45_000, "THANK YOU")]);
    showing(ledger, async |shown, cx| {
        shown.until_counted(cx, 61).await;
        shown.open_review(cx).await;
        assert_eq!(shown.read(cx, |sheet, _| sheet.count()), Some(61));

        shown.press("enter", cx);
        for left in (0..61).rev() {
            if shown.is_editing(cx) {
                shown.press("b i l enter", cx);
            } else {
                assert_eq!(shown.cursor(cx).as_deref(), Some("PAYMENT as a pair"));
                shown.press("enter", cx);
            }
            assert_eq!(shown.read(cx, |sheet, _| sheet.count()), Some(left));
        }
        shown.until_counted(cx, 0).await;
        let bills = shown.named("Bills");
        let stored = shown.stored();
        assert_eq!(
            stored
                .iter()
                .filter(|row| row.category == Some(bills))
                .count(),
            60
        );
        assert_eq!(
            stored.iter().filter(|row| row.transfer.is_some()).count(),
            2
        );
        assert_eq!(
            shown.read(cx, |sheet, _| sheet.shape().unwrap().scope.all_done()),
            "Every row in November has a category"
        );
        shown.press("enter", cx);
        assert!(shown.sheet(cx).is_none());
    });
}

#[test]
fn the_sidebar_counts_the_rows_the_sheet_shows_and_both_follow_the_period() {
    showing(five_rows(), async |shown, cx| {
        shown.until_counted(cx, 4).await;
        shown.open_review(cx).await;
        shown.until_listed(cx, &ALL).await;
        assert_eq!(
            shown.read(cx, |sheet, _| sheet.elsewhere()).as_deref(),
            Some("1 more in earlier months")
        );
        shown.press("escape [", cx);
        shown.until_counted(cx, 1).await;
        shown.open_review(cx).await;
        shown.until_listed(cx, &["OLD"]).await;
        assert_eq!(
            shown.read(cx, |sheet, _| sheet.elsewhere()).as_deref(),
            Some("4 more in later months")
        );
    });
}

#[test]
fn the_last_line_widens_the_sheet_and_narrows_it_again() {
    showing(five_rows(), async |shown, cx| {
        shown.open_review(cx).await;
        shown.press("j tab enter", cx);
        shown
            .until_listed(
                cx,
                &[
                    "OLD",
                    "PARKING",
                    "HARDWARE",
                    "CARD PAYMENT as a pair",
                    "GYM",
                ],
            )
            .await;
        assert_eq!(shown.cursor(cx).as_deref(), Some("OLD"));
        assert_eq!(shown.read(cx, |sheet, _| sheet.count()), Some(5));
        assert_eq!(shown.counted(cx), 4);
        shown.press("tab enter", cx);
        shown.until_listed(cx, &ALL).await;
        shown.press("escape", cx);
        assert!(shown.sheet(cx).is_none());
    });
}

#[test]
fn a_finished_row_leaves_and_the_next_field_opens_while_tab_skips_the_transfer() {
    showing(five_rows(), async |shown, cx| {
        shown.open_review(cx).await;
        assert!(!shown.is_editing(cx));
        shown.press("enter b i l enter", cx);
        assert_eq!(shown.cursor(cx).as_deref(), Some("HARDWARE"));
        assert!(shown.is_editing(cx));
        shown.press("tab", cx);
        assert_eq!(shown.cursor(cx).as_deref(), Some("GYM"));
        assert!(shown.is_editing(cx));
        shown.press("tab", cx);
        assert!(!shown.is_editing(cx));
        assert_eq!(shown.cursor(cx).as_deref(), Some("GYM"));
        shown.settle(cx).await;
        shown.until_listed(cx, &ALL[1..]).await;
        assert_eq!(shown.footer(cx).as_deref(), Some("PARKING set to Bills"));
    });
}

#[test]
fn undo_puts_the_row_and_the_cursor_back_even_from_an_open_field() {
    showing(five_rows(), async |shown, cx| {
        shown.open_review(cx).await;
        shown.press("j enter b i l enter", cx);
        assert_eq!(shown.cursor(cx).as_deref(), Some("CARD PAYMENT as a pair"));
        shown.press("j enter g y", cx);
        shown.until_listed(cx, &["PARKING", ALL[2], "GYM"]).await;

        shown.press("ctrl-z", cx);
        assert!(shown.is_editing(cx), "only the letters are cleared");
        shown.settle(cx).await;
        assert!(shown.find("HARDWARE").category.is_some());

        shown.press("ctrl-z", cx);
        assert!(!shown.is_editing(cx));
        shown.until_listed(cx, &ALL).await;
        assert_eq!(shown.cursor(cx).as_deref(), Some("HARDWARE"));
        assert_eq!(shown.find("HARDWARE").category, None);
        assert_eq!(shown.footer(cx), None);
        shown.press("ctrl-z", cx);
        shown.settle(cx).await;
        shown.until_listed(cx, &ALL).await;
    });
}

#[test]
fn undoing_the_last_row_takes_the_focus_from_the_empty_state_back_to_it() {
    showing(five_rows(), async |shown, cx| {
        shown.until_counted(cx, 4).await;
        shown.press("[", cx);
        shown.until_counted(cx, 1).await;
        shown.open_review(cx).await;
        shown.press("enter b i l enter", cx);
        shown.until_listed(cx, &[]).await;
        shown.until_counted(cx, 0).await;
        shown.press("ctrl-z", cx);
        shown.until_listed(cx, &["OLD"]).await;
        shown.press("enter g r o enter", cx);
        shown.until_listed(cx, &[]).await;
        shown.settle(cx).await;
        assert_eq!(shown.find("OLD").category, Some(shown.named("Groceries")));
    });
}

#[test]
fn accepting_a_transfer_takes_both_its_rows_off_and_undo_brings_it_back() {
    showing(five_rows(), async |shown, cx| {
        shown.open_review(cx).await;
        shown.press("j j enter", cx);
        assert_eq!(shown.cursor(cx).as_deref(), Some("GYM"));
        assert!(shown.is_editing(cx));
        shown
            .until_listed(cx, &["PARKING", "HARDWARE", "GYM"])
            .await;
        shown.until_counted(cx, 3).await;
        assert_eq!(
            shown.footer(cx).as_deref(),
            Some("CARD PAYMENT marked as a transfer")
        );
        assert!(shown.find("THANK YOU").transfer.is_some());
        shown.press("ctrl-z", cx);
        shown.until_listed(cx, &ALL).await;
        assert_eq!(shown.cursor(cx).as_deref(), Some("CARD PAYMENT as a pair"));
        assert!(shown.find("THANK YOU").transfer.is_none());
    });
}

#[test]
fn a_dismissed_transfer_becomes_two_rows_and_is_not_suggested_again() {
    showing(five_rows(), async |shown, cx| {
        let apart = ["PARKING", "HARDWARE", "CARD PAYMENT", "THANK YOU", "GYM"];
        shown.open_review(cx).await;
        shown.press("j j backspace", cx);
        assert_eq!(shown.read(cx, |sheet, _| described(sheet)), apart);
        assert_eq!(shown.cursor(cx).as_deref(), Some("CARD PAYMENT"));
        assert!(shown.is_editing(cx));
        shown.settle(cx).await;
        shown.until_listed(cx, &apart).await;
        assert!(shown.is_editing(cx));
        shown.until_counted(cx, 5).await;
        assert_eq!(
            shown.footer(cx).as_deref(),
            Some("CARD PAYMENT is not a transfer")
        );

        shown.press("escape escape", cx);
        assert!(shown.sheet(cx).is_none());
        shown.open_review(cx).await;
        shown.until_listed(cx, &apart).await;
        shown.press("ctrl-z", cx);
        shown.until_listed(cx, &ALL).await;
        assert_eq!(shown.cursor(cx).as_deref(), Some("CARD PAYMENT as a pair"));
    });
}

#[test]
fn a_row_categorised_elsewhere_leaves_without_moving_the_focus() {
    showing(five_rows(), async |shown, cx| {
        let bills = Some(shown.named("Bills"));
        shown.open_review(cx).await;
        shown.press("j", cx);
        let parking = shown.find("PARKING").id;
        shown.open.ledger.set_category(&[parking], bills).unwrap();
        shown.until_listed(cx, &ALL[1..]).await;
        assert_eq!(shown.cursor(cx).as_deref(), Some("HARDWARE"));

        shown.press("enter i n", cx);
        let gym = shown.find("GYM").id;
        shown.open.ledger.set_category(&[gym], bills).unwrap();
        shown.until_listed(cx, &ALL[1..3]).await;
        assert!(shown.is_editing(cx));
        shown.press("c enter", cx);
        shown.until_listed(cx, &ALL[2..3]).await;
        shown.settle(cx).await;
        let income = Some(shown.named("Income"));
        assert_eq!(shown.find("HARDWARE").category, income);
    });
}

#[test]
fn a_row_done_elsewhere_while_its_field_is_open_waits_for_the_field_to_close() {
    showing(five_rows(), async |shown, cx| {
        let bills = Some(shown.named("Bills"));
        shown.open_review(cx).await;
        shown.press("enter t r", cx);
        let parking = shown.find("PARKING").id;
        shown.open.ledger.set_category(&[parking], bills).unwrap();
        shown.until(cx, |sheet, _| sheet.count() == Some(3)).await;
        assert_eq!(shown.read(cx, |sheet, _| described(sheet)), ALL);
        assert!(shown.is_editing(cx));
        shown.press("escape", cx);
        assert_eq!(shown.read(cx, |sheet, _| described(sheet)), ALL[1..]);
        assert_eq!(shown.cursor(cx).as_deref(), Some("HARDWARE"));
        assert_eq!(shown.find("PARKING").category, bills);
    });
}

#[test]
fn a_change_that_fails_puts_the_row_back_and_says_why() {
    showing(five_rows(), async |shown, cx| {
        shown.open_review(cx).await;
        shown.press("j enter", cx);
        let hardware = shown.find("HARDWARE").id;
        shown.open.ledger.mark_transfers(&[hardware], None).unwrap();
        shown.until(cx, |sheet, _| sheet.count() == Some(3)).await;
        shown.press("b i l enter", cx);
        shown
            .until(cx, |sheet, cx| sheet.changes.read(cx).problem().is_some())
            .await;
        shown.until_listed(cx, &["PARKING", ALL[2], "GYM"]).await;
        assert_eq!(shown.find("HARDWARE").category, None);

        let parking = shown.find("PARKING").id;
        let sheet = shown.sheet(cx).unwrap();
        shown
            .open
            .window
            .update(cx, |_, window, cx| {
                sheet.update(cx, |sheet, cx| {
                    let fails = |_: &Ledger, _: &[TransactionId]| {
                        Err(stacktite_ledger::Error::NotATransfer)
                    };
                    sheet.set(parking, What::NotTransfer, fails, window, cx);
                });
            })
            .unwrap();
        assert_eq!(shown.read(cx, |sheet, _| described(sheet)), [ALL[2], "GYM"]);
        shown.until_listed(cx, &["PARKING", ALL[2], "GYM"]).await;
    });
}

#[test]
fn a_change_made_before_the_sheet_opened_is_named_where_it_can_be_undone() {
    showing(five_rows(), async |shown, cx| {
        shown.press("ctrl-2", cx);
        shown.settle(cx).await;
        shown.press("j enter b i l enter", cx);
        shown.until_counted(cx, 3).await;
        shown.open_review(cx).await;
        assert_eq!(shown.footer(cx).as_deref(), Some("GYM set to Bills"));
        shown.press("ctrl-z", cx);
        shown.until_listed(cx, &ALL).await;
        assert_eq!(shown.cursor(cx).as_deref(), Some("GYM"));
    });
}

fn finish_an_import(shown: &Shown, first: &str, last: &str, cx: &mut AsyncApp) {
    shown.open.open_sheet(cx);
    let import: Entity<ImportSheet> = shown
        .open
        .shell
        .read_with(cx, |shell, _| shell.import.clone())
        .unwrap();
    let (_, accounts) = shown.open.ledger.list_accounts().unwrap();
    let committed = Committed {
        account: accounts[0].id,
        added: 6,
        months: Some(range(first, last)),
    };
    import.update(cx, |_, cx| cx.emit(ImportSheetEvent::Imported(committed)));
    shown.draw(cx);
}

#[test]
fn an_import_ends_in_review_where_undo_does_not_reach_what_came_before_it() {
    showing(five_rows(), async |shown, cx| {
        shown.press("ctrl-2", cx);
        shown.settle(cx).await;
        shown.press("j enter b i l enter", cx);
        shown.until_counted(cx, 3).await;

        finish_an_import(&shown, "2026-11", "2026-11", cx);
        assert!(
            shown
                .open
                .shell
                .read_with(cx, |shell, _| shell.import.is_none())
        );
        shown.until_listed(cx, &ALL[..3]).await;
        assert_eq!(shown.read(cx, |sheet, _| sheet.added), Some(6));
        assert_eq!(shown.footer(cx), None);
        shown.press("ctrl-z", cx);
        shown.settle(cx).await;
        assert!(shown.find("GYM").category.is_some());

        shown.press("enter i n c enter escape", cx);
        shown.settle(cx).await;
        assert_eq!(shown.footer(cx).as_deref(), Some("PARKING set to Income"));
        shown.press("ctrl-z", cx);
        shown.until_listed(cx, &ALL[..3]).await;
    });
}

#[test]
fn an_import_outside_the_period_opens_review_on_every_month() {
    showing(five_rows(), async |shown, cx| {
        let everything = ["OLD", ALL[0], ALL[1], ALL[2], ALL[3]];
        shown.until_counted(cx, 4).await;
        for (first, last) in [("2026-10", "2026-10"), ("2026-10", "2026-11")] {
            finish_an_import(&shown, first, last, cx);
            shown.until_listed(cx, &everything).await;
            shown.press("tab enter", cx);
            shown.until_listed(cx, &ALL).await;
            shown.press("tab enter", cx);
            shown.until_listed(cx, &everything).await;
            shown.press("escape", cx);
        }
        shown.open_review(cx).await;
        shown.until_listed(cx, &ALL).await;
    });
}

#[test]
fn a_sheet_widened_by_an_import_narrows_once_the_period_reaches_the_new_rows() {
    showing(five_rows(), async |shown, cx| {
        shown.until_counted(cx, 4).await;
        finish_an_import(&shown, "2026-12", "2026-12", cx);
        shown
            .until(cx, |sheet, _| {
                sheet.shape().is_some_and(|shape| shape.scope.widened)
            })
            .await;
        let (_, accounts) = shown.open.ledger.list_accounts().unwrap();
        import_lines(
            &shown.open.ledger,
            accounts[0].id,
            &[("2026-12-01", -100, "NEW")],
        );
        shown.until_listed(cx, &["NEW"]).await;
    });
}

#[test]
fn r_is_only_a_letter_while_typing_and_nothing_opens_over_a_sheet_or_dialog() {
    showing(five_rows(), async |shown, cx| {
        shown.press("ctrl-2", cx);
        shown.settle(cx).await;
        for keys in ["j enter r escape", "t r escape"] {
            shown.press(keys, cx);
            assert!(shown.sheet(cx).is_none(), "{keys}");
        }
        shown.press("ctrl-, r", cx);
        assert!(shown.sheet(cx).is_none());
        shown.press("escape", cx);

        shown.open_review(cx).await;
        let sheet = shown.sheet(cx);
        shown.press("r ctrl-, ctrl-1 ctrl-i [", cx);
        assert_eq!(shown.sheet(cx), sheet);
        assert!(shown.open.settings(cx).is_none());
        shown.open.shell.read_with(cx, |shell, _| {
            assert_eq!(shell.current, Place::Ledger);
            assert!(!shell.choosing_file);
        });
        shown.press("escape", cx);
        assert!(shown.sheet(cx).is_none());
    });
}

#[test]
fn a_row_is_marked_as_a_transfer_to_an_account() {
    showing(five_rows(), async |shown, cx| {
        shown.open_review(cx).await;
        shown.press("t down enter", cx);
        assert_eq!(shown.cursor(cx).as_deref(), Some("HARDWARE"));
        shown.until_listed(cx, &ALL[1..]).await;
        shown.settle(cx).await;
        let (_, accounts) = shown.open.ledger.list_accounts().unwrap();
        let card = accounts
            .iter()
            .find(|stored| stored.account.name() == "Card")
            .unwrap();
        let side = shown.find("PARKING").transfer.unwrap();
        assert_eq!(side.other_account, Some(card.id));
        assert_eq!(
            shown.footer(cx).as_deref(),
            Some("PARKING marked as a transfer")
        );
    });
}

#[test]
fn the_footer_names_only_the_keys_that_work() {
    showing(five_rows(), async |shown, cx| {
        let keys = |cx: &mut AsyncApp| -> Vec<&str> {
            let sheet = shown.sheet(cx).unwrap();
            shown
                .open
                .window
                .update(cx, |_, window, cx| {
                    let hints = sheet.read(cx).hints(window, cx);
                    hints.iter().map(|(key, _)| *key).collect()
                })
                .unwrap()
        };
        shown.open_review(cx).await;
        assert_eq!(keys(cx), ["J K", "\u{21b5}", "T"]);
        shown.press("enter", cx);
        assert_eq!(keys(cx), [""; 0]);
        shown.press("escape j j", cx);
        assert_eq!(keys(cx), ["J K", "\u{21b5}", "\u{232b}"]);
        shown.press("t", cx);
        assert!(!shown.is_editing(cx));
        shown.press("tab", cx);
        assert_eq!(keys(cx), ["J K"]);
        shown.press("k backspace", cx);
        shown.settle(cx).await;
        shown.until_listed(cx, &ALL).await;
    });
}

#[test]
fn a_click_accepts_one_transfer_and_a_second_click_not_the_next() {
    let ledger = Ledger::open_in_memory().unwrap();
    let current = account(&ledger, "Current");
    let card = account(&ledger, "Card");
    let out = [
        ("2026-11-02", -100, "ONE"),
        ("2026-11-10", -200, "TWO"),
        ("2026-11-20", -300, "THREE"),
    ];
    let into = out.map(|(day, minor, _)| (day, -minor, "IN"));
    import_lines(&ledger, current, &out);
    import_lines(&ledger, card, &into);
    showing(ledger, async |shown, cx| {
        shown.open_review(cx).await;
        let field = shown.field_of(0, cx);
        shown.click(field, 1, cx);
        shown.click(field, 2, cx);
        let left = ["TWO as a pair", "THREE as a pair"];
        shown.until_listed(cx, &left).await;
        shown.settle(cx).await;
        shown.until_listed(cx, &left).await;

        let cross = field + point(px(200. - 32. - 14.), px(0.));
        shown.click(cross, 1, cx);
        shown
            .until_listed(cx, &["TWO", "IN", "THREE as a pair"])
            .await;
        assert!(!shown.is_editing(cx));
        shown.click(shown.field_of(1, cx), 1, cx);
        assert!(shown.is_editing(cx));
        assert_eq!(shown.cursor(cx).as_deref(), Some("IN"));
    });
}

#[test]
fn a_category_picked_with_the_mouse_does_not_open_the_next_field() {
    showing(five_rows(), async |shown, cx| {
        shown.open_review(cx).await;
        let field = shown.field_of(0, cx);
        shown.click(field, 1, cx);
        shown.click(field + point(px(0.), px(38.)), 1, cx);
        shown.until_listed(cx, &ALL[1..]).await;
        assert!(!shown.is_editing(cx));
        shown.press("j", cx);
        assert_eq!(shown.cursor(cx).as_deref(), Some("CARD PAYMENT as a pair"));
    });
}

impl Shown {
    fn scroll_to(&self, y: Pixels, cx: &mut AsyncApp) {
        let sheet = self.sheet(cx).unwrap();
        sheet.update(cx, |sheet, cx| {
            let handle = sheet.scroll.0.borrow().base_handle.clone();
            handle.set_offset(point(px(0.), -y));
            cx.notify();
        });
        self.draw(cx);
        self.draw(cx);
    }

    fn is_on(&self, focus: impl Fn(&ReviewSheet) -> &FocusHandle, cx: &mut AsyncApp) -> bool {
        let handle = self.read(cx, |sheet, _| focus(sheet).clone());
        self.open
            .window
            .update(cx, |_, window, _| handle.is_focused(window))
            .unwrap()
    }
}

fn sixty_rows() -> Ledger {
    let ledger = Ledger::open_in_memory().unwrap();
    let current = account(&ledger, "Current");
    import_lines(&ledger, current, &[("2026-10-01", -100, "OLD")]);
    import_lines(&ledger, current, &[("2026-11-01", -100, "SHOP"); 60]);
    ledger
}

#[test]
fn a_field_scrolled_out_of_view_closes_and_leaves_the_keys_working() {
    showing(sixty_rows(), async |shown, cx| {
        shown.open_review(cx).await;
        shown.press("enter g", cx);
        assert!(shown.is_editing(cx));
        shown.scroll_to(px(1_500.), cx);
        assert!(!shown.is_editing(cx));
        assert!(shown.is_on(|sheet| &sheet.rows_focus, cx));
        shown.press("j", cx);
        assert_eq!(
            shown.read(cx, |sheet, _| sheet.list.cursor_index()),
            Some(1)
        );
        shown.press("escape", cx);
        assert!(shown.sheet(cx).is_none());
    });
}

#[test]
fn the_last_line_scrolled_out_of_view_gives_the_focus_to_the_rows() {
    showing(sixty_rows(), async |shown, cx| {
        shown.open_review(cx).await;
        shown.press("tab", cx);
        assert!(shown.is_on(|sheet| &sheet.widen_focus, cx));
        shown.scroll_to(px(0.), cx);
        assert!(shown.is_on(|sheet| &sheet.rows_focus, cx));
        shown.press("escape", cx);
        assert!(shown.sheet(cx).is_none());
    });
}

#[test]
fn a_row_done_elsewhere_can_still_become_a_transfer_from_its_open_list() {
    showing(five_rows(), async |shown, cx| {
        let bills = Some(shown.named("Bills"));
        shown.open_review(cx).await;
        shown.press("enter", cx);
        let parking = shown.find("PARKING").id;
        shown.open.ledger.set_category(&[parking], bills).unwrap();
        shown.until(cx, |sheet, _| sheet.count() == Some(3)).await;
        shown.press("up enter", cx);
        assert!(shown.is_editing(cx));
        assert_eq!(shown.cursor(cx).as_deref(), Some("PARKING"));
        shown.press("enter", cx);
        shown.until_listed(cx, &ALL[1..]).await;
        shown.settle(cx).await;
        assert!(shown.find("PARKING").transfer.is_some());
    });
}

#[test]
fn a_failed_read_leaves_the_sheet_with_keys_that_work() {
    showing(five_rows(), async |shown, cx| {
        shown.open_review(cx).await;
        shown.press("enter g", cx);
        let sheet = shown.sheet(cx).unwrap();
        shown
            .open
            .window
            .update(cx, |_, window, cx| {
                sheet.update(cx, |sheet, cx| {
                    sheet.show_failure("the disk is gone".into());
                    sheet.settle_focus(window, cx);
                    cx.notify();
                });
            })
            .unwrap();
        shown.draw(cx);
        assert!(shown.is_on(|sheet| &sheet.close_focus, cx));
        shown.press("j enter", cx);
        assert!(shown.sheet(cx).is_some());
        let bills = Some(shown.named("Bills"));
        let gym = shown.find("GYM").id;
        shown.open.ledger.set_category(&[gym], bills).unwrap();
        shown.until_listed(cx, &ALL[..3]).await;
        shown.press("escape", cx);
        assert!(shown.sheet(cx).is_none());
    });
}

#[test]
fn a_row_that_failed_does_not_call_the_cursor_back_later() {
    showing(five_rows(), async |shown, cx| {
        shown.open_review(cx).await;
        shown.press("enter", cx);
        let parking = shown.find("PARKING").id;
        shown.open.ledger.mark_transfers(&[parking], None).unwrap();
        shown.until(cx, |sheet, _| sheet.count() == Some(3)).await;
        shown.press("b i l enter", cx);
        assert_eq!(shown.cursor(cx).as_deref(), Some("HARDWARE"));
        shown
            .until(cx, |sheet, cx| sheet.changes.read(cx).problem().is_some())
            .await;
        shown.press("escape j j", cx);
        assert_eq!(shown.cursor(cx).as_deref(), Some("GYM"));
        shown.open.ledger.unmark_transfers(&[parking]).unwrap();
        shown.until_listed(cx, &ALL).await;
        assert_eq!(shown.cursor(cx).as_deref(), Some("GYM"));
    });
}

#[test]
fn a_long_list_is_read_as_it_is_scrolled() {
    let ledger = Ledger::open_in_memory().unwrap();
    let tokyo = account_in(&ledger, "Tokyo", "JPY");
    let days: Vec<_> = (0..1_200)
        .map(|n| format!("2026-{:02}-{:02}", n / 28 % 12 + 1, n % 28 + 1))
        .collect();
    let lines: Vec<_> = days.iter().map(|day| (&**day, -100, "SHOP")).collect();
    import_lines(&ledger, tokyo, &lines);
    ledger.choose_period(ChosenPeriod::AllTime).unwrap();
    showing(ledger, async |shown, cx| {
        shown.open_review(cx).await;
        assert_eq!(
            shown.read(cx, |sheet, _| (sheet.list.rows().len(), sheet.count())),
            (FIRST_READ, Some(1_200))
        );
        for _ in 0..500 {
            let sheet = shown.sheet(cx).unwrap();
            let read = sheet.update(cx, |sheet, cx| {
                let last = sheet.list.rows().len() - 1;
                sheet.scroll.scroll_to_item(last, ScrollStrategy::Nearest);
                cx.notify();
                last + 1
            });
            if read == 1_200 {
                break;
            }
            shown.draw(cx);
            pause(cx, 5).await;
        }
        assert_eq!(
            shown.read(cx, |sheet, _| (sheet.list.rows().len(), sheet.count())),
            (1_200, Some(1_200))
        );
        assert_eq!(
            shown.read(cx, |sheet, _| sheet.shape().unwrap().scope.title()),
            "Review every month"
        );
    });
}

#[test]
fn with_no_transactions_the_sheet_offers_an_import() {
    let ledger = Ledger::open_in_memory().unwrap();
    showing(ledger, async |shown, cx| {
        shown.press("r", cx);
        shown
            .until(cx, |sheet, _| matches!(sheet.load, Load::NoTransactions))
            .await;
        assert_eq!(shown.counted(cx), 0);
        shown.press("escape", cx);
        assert!(shown.sheet(cx).is_none());
    });
}

#[test]
fn the_period_moving_behind_the_sheet_moves_the_sheet_and_drops_an_open_field() {
    showing(five_rows(), async |shown, cx| {
        shown.open_review(cx).await;
        shown.press("j enter g", cx);
        shown.open.shell.update(cx, |shell, cx| {
            shell.period.update(cx, |period, cx| {
                period.choose(ChosenPeriod::Months(range("2026-10", "2026-10")), cx);
            });
        });
        shown.until_listed(cx, &["OLD"]).await;
        assert!(!shown.is_editing(cx));
        shown.press("enter b i l enter", cx);
        shown.until_listed(cx, &[]).await;
    });
}

#[test]
fn an_outdated_ledger_covers_review() {
    showing(five_rows(), async |shown, cx| {
        shown.open_review(cx).await;
        let takes_close = |cx: &mut AsyncApp| {
            shown
                .open
                .window
                .update(cx, |_, window, cx| window.is_action_available(&Close, cx))
                .unwrap()
        };
        assert!(takes_close(cx));
        shown.open.upgrade_and_refuse_one_read();
        shown.draw(cx);
        assert!(!takes_close(cx));
        shown.press("tab", cx);
        let quit = shown
            .open
            .shell
            .read_with(cx, |shell, _| shell.quit_focus.clone());
        let on_quit = shown
            .open
            .window
            .update(cx, |_, window, _| quit.is_focused(window))
            .unwrap();
        assert!(on_quit);
    });
}

#[test]
fn closing_gives_the_focus_back_to_where_it_was() {
    showing(five_rows(), async |shown, cx| {
        let review = shown
            .open
            .shell
            .read_with(cx, |shell, _| shell.review_focus.clone());
        shown
            .open
            .window
            .update(cx, |_, window, cx| window.focus(&review, cx))
            .unwrap();
        shown.draw(cx);
        shown.press("enter", cx);
        shown.until_listed(cx, &ALL).await;
        shown.press("escape", cx);
        let focused = shown
            .open
            .window
            .update(cx, |_, window, _| review.is_focused(window))
            .unwrap();
        assert!(focused);
    });
}

#[test]
fn undo_uses_the_platform_modifier_and_every_key_parses() {
    for (macos, key) in [(true, "cmd-z"), (false, "ctrl-z")] {
        let bindings = key_bindings(macos);
        let expected = KeyBinding::new(key, UndoLastChange, None);
        assert!(bindings.iter().any(|binding| {
            binding.action().partial_eq(&UndoLastChange)
                && binding.keystrokes()[0].inner().modifiers
                    == expected.keystrokes()[0].inner().modifiers
        }));
    }
    let (typing, menu) = (crate::input::KEY_CONTEXT, crate::transfer_menu::KEY_CONTEXT);
    assert_eq!(IN_SHEET, format!("{KEY_CONTEXT} && !{typing} && !{menu}"));
    assert_eq!(IN_ROWS, format!("{ROWS_CONTEXT} && !{typing} && !{menu}"));
}
