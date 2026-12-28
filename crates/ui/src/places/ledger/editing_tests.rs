use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use gpui::{
    AsyncApp, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, PlatformInput, Point, point,
};
use stacktite_ledger::{CategoryId, Ledger, StoredTransaction};

use super::register::Category;
use super::register::tests::{account, date, import, ledger_with};
use super::*;
use crate::places::Place;
use crate::tests::{Open, in_a_window_over};

const DAY: (u16, u8) = (2026, 11);

struct Shown {
    open: Open,
    view: Entity<LedgerView>,
}

impl Shown {
    async fn until(&self, cx: &mut AsyncApp, reached: impl Fn(&LedgerView) -> bool) {
        for _ in 0..500 {
            self.draw(cx);
            if self.view.read_with(cx, |view, _| reached(view)) {
                return;
            }
            pause(cx, 10).await;
        }
        panic!("the view never got there");
    }

    async fn until_stored(
        &self,
        cx: &mut AsyncApp,
        reached: impl Fn(&[StoredTransaction]) -> bool,
    ) {
        for _ in 0..500 {
            self.draw(cx);
            if reached(&stored(&self.open.ledger)) {
                return;
            }
            pause(cx, 10).await;
        }
        panic!("the ledger never got there");
    }

    async fn settle(&self, cx: &mut AsyncApp) {
        for _ in 0..5 {
            pause(cx, 30).await;
            self.draw(cx);
        }
    }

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

    fn click(&self, position: Point<Pixels>, modifiers: Modifiers, cx: &mut AsyncApp) {
        let button = MouseButton::Left;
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
            self.draw(cx);
        }
    }

    fn at(&self, row: usize, column: Column, cx: &mut AsyncApp) -> Point<Pixels> {
        let list = self
            .view
            .read_with(cx, |view, _| view.scroll.0.borrow().base_handle.bounds());
        let x = match column {
            Column::Box => list.left() + px(40.),
            Column::Date => list.left() + px(90.),
            Column::Category => list.right() - px(32. + 110. + 16. + 140. + 16. + 100.),
        };
        let scrolled = self
            .view
            .read_with(cx, |view, _| view.scroll.0.borrow().base_handle.offset().y);
        point(x, list.top() + scrolled + px(32. * row as f32 + 16.))
    }

    fn is_editing(&self, cx: &mut AsyncApp) -> bool {
        self.view.read_with(cx, |view, _| view.editing.is_some())
    }

    fn cursor(&self, cx: &mut AsyncApp) -> Option<usize> {
        self.view
            .read_with(cx, |view, _| view.selection.index(rows(view)))
    }

    fn selected(&self, cx: &mut AsyncApp) -> Vec<usize> {
        self.view.read_with(cx, |view, _| {
            (0..rows(view).len())
                .filter(|&index| view.selection.contains(rows(view)[index].id))
                .collect()
        })
    }

    fn problem(&self, cx: &mut AsyncApp) -> Option<String> {
        self.view.read_with(cx, |view, cx| {
            view.changes.read(cx).problem().map(ToString::to_string)
        })
    }
}

#[derive(Clone, Copy)]
enum Column {
    Box,
    Date,
    Category,
}

async fn pause(cx: &mut AsyncApp, millis: u64) {
    let wait = Duration::from_millis(millis);
    cx.background_executor().timer(wait).await;
}

fn rows(view: &LedgerView) -> &[Row] {
    match &view.load {
        Load::Loaded(register) => &register.rows,
        _ => &[],
    }
}

fn stored(ledger: &Ledger) -> Vec<StoredTransaction> {
    let mut all = Vec::new();
    let mut after = None;
    loop {
        let (_, page) = ledger
            .list_transactions(&TransactionFilter::everything(), after, MAX_PAGE_SIZE)
            .unwrap();
        all.extend(page.transactions);
        after = page.next;
        if after.is_none() {
            return all;
        }
    }
}

fn categories(rows: &[StoredTransaction]) -> Vec<Option<CategoryId>> {
    rows.iter().map(|row| row.category).collect()
}

fn named(ledger: &Ledger, name: &str) -> Option<CategoryId> {
    let (_, categories) = ledger.list_categories().unwrap();
    categories
        .iter()
        .find(|stored| stored.category.name.as_str() == name)
        .map(|stored| stored.id)
}

fn two_accounts() -> Ledger {
    let ledger = Ledger::open_in_memory().unwrap();
    let current = account(&ledger, "Current", "GBP");
    account(&ledger, "Savings", "GBP");
    let lines: Vec<_> = (1..=6)
        .map(|n| (date(DAY.0, DAY.1, n), -100 * i64::from(n), "Corner Shop"))
        .collect();
    import(&ledger, current, "GBP", &lines);
    ledger
}

fn showing(ledger: Ledger, test: impl AsyncFnOnce(Shown, &mut AsyncApp) + 'static) {
    ledger.choose_period(ChosenPeriod::AllTime).unwrap();
    in_a_window_over(ledger, async move |open, cx| {
        open.press("ctrl-2", cx);
        let view = open.shell.read_with(cx, |shell, _| shell.ledger.clone());
        let shown = Shown { open, view };
        shown.until(cx, |view| !rows(view).is_empty()).await;
        test(shown, cx).await;
    });
}

#[test]
fn a_row_is_categorised_and_undone_from_the_keyboard_alone() {
    showing(two_accounts(), async |shown, cx| {
        let bills = named(&shown.open.ledger, "Bills");
        shown.press("j j enter", cx);
        assert_eq!(shown.cursor(cx), Some(1));
        assert!(shown.is_editing(cx));
        shown.press("b i l enter", cx);
        assert!(!shown.is_editing(cx));
        shown
            .until_stored(cx, |rows| {
                categories(rows) == [None, bills, None, None, None, None]
            })
            .await;
        shown
            .until(cx, |view| rows(view)[1].category_id() == bills)
            .await;

        shown.press("k", cx);
        assert_eq!(shown.cursor(cx), Some(0));
        shown.press("ctrl-z", cx);
        shown
            .until_stored(cx, |rows| categories(rows) == [None; 6])
            .await;
        shown
            .until(cx, |view| view.selection.index(rows(view)) == Some(1))
            .await;
        assert_eq!(shown.problem(cx), None);
    });
}

#[test]
fn a_row_is_categorised_with_the_mouse_alone() {
    showing(two_accounts(), async |shown, cx| {
        let cell = shown.at(2, Column::Category, cx);
        shown.click(cell, Modifiers::default(), cx);
        assert!(shown.is_editing(cx));
        assert_eq!(shown.cursor(cx), Some(2));
        shown.click(cell + point(px(0.), px(36.)), Modifiers::default(), cx);
        assert!(!shown.is_editing(cx));
        let bills = named(&shown.open.ledger, "Bills");
        shown
            .until_stored(cx, |rows| categories(rows)[2] == bills)
            .await;
    });
}

#[test]
fn clicking_another_cell_moves_the_editor_and_the_text_field_keeps_it() {
    showing(two_accounts(), async |shown, cx| {
        let cell = shown.at(4, Column::Category, cx);
        shown.click(cell, Modifiers::default(), cx);
        shown.press("g r o", cx);
        shown.click(cell, Modifiers::default(), cx);
        assert!(shown.is_editing(cx));

        let other = shown.at(0, Column::Category, cx);
        shown.click(other, Modifiers::default(), cx);
        assert!(shown.is_editing(cx));
        assert_eq!(shown.cursor(cx), Some(0));
        shown.press("escape", cx);
        assert!(!shown.is_editing(cx));
        shown.press("j", cx);
        assert_eq!(shown.cursor(cx), Some(1));
        shown.settle(cx).await;
        assert_eq!(categories(&stored(&shown.open.ledger)), [None; 6]);
    });
}

#[test]
fn several_rows_are_set_together_and_the_selection_goes_with_them() {
    showing(two_accounts(), async |shown, cx| {
        let groceries = named(&shown.open.ledger, "Groceries");
        shown.press("j x j j x j enter", cx);
        assert_eq!(shown.selected(cx), [0, 2]);
        assert_eq!(shown.cursor(cx), Some(2));
        shown.press("g r o enter", cx);
        shown
            .until_stored(cx, |rows| {
                categories(rows) == [groceries, None, groceries, None, None, None]
            })
            .await;
        shown.until(cx, |view| view.selection.len() == 0).await;
        shown.press("ctrl-z", cx);
        shown
            .until_stored(cx, |rows| categories(rows) == [None; 6])
            .await;
    });
}

#[test]
fn boxes_and_shift_select_rows_and_escape_lets_them_go() {
    showing(two_accounts(), async |shown, cx| {
        let shift = Modifiers::shift();
        let first = shown.at(1, Column::Box, cx);
        shown.click(first, Modifiers::default(), cx);
        assert_eq!(shown.selected(cx), [1]);
        let last = shown.at(4, Column::Box, cx);
        shown.click(last, shift, cx);
        assert_eq!(shown.selected(cx), [1, 2, 3, 4]);
        shown.press("shift-k", cx);
        assert_eq!(shown.selected(cx), [1, 2, 3]);
        let plain = shown.at(5, Column::Date, cx);
        shown.click(plain, Modifiers::default(), cx);
        assert_eq!(shown.cursor(cx), Some(5));
        assert_eq!(shown.selected(cx), [1, 2, 3]);
        shown.press("escape", cx);
        assert_eq!(shown.selected(cx), [0; 0]);
        assert_eq!(shown.cursor(cx), Some(5));
    });
}

#[test]
fn a_cell_outside_the_selection_is_edited_on_its_own() {
    showing(two_accounts(), async |shown, cx| {
        let bills = named(&shown.open.ledger, "Bills");
        shown.press("j x j x", cx);
        let cell = shown.at(4, Column::Category, cx);
        shown.click(cell, Modifiers::default(), cx);
        shown.press("b i l enter", cx);
        shown
            .until_stored(cx, |rows| {
                categories(rows) == [None, None, None, None, bills, None]
            })
            .await;
        assert_eq!(shown.selected(cx), [0, 1]);
    });
}

#[test]
fn a_new_category_is_made_from_the_row() {
    showing(two_accounts(), async |shown, cx| {
        shown.press("j enter p e t s enter", cx);
        shown
            .until_stored(cx, |rows| categories(rows)[0].is_some())
            .await;
        let pets = named(&shown.open.ledger, "pets");
        assert_eq!(categories(&stored(&shown.open.ledger))[0], pets);
        shown.press("ctrl-z", cx);
        shown
            .until_stored(cx, |rows| categories(rows) == [None; 6])
            .await;
        assert_eq!(named(&shown.open.ledger, "pets"), None);
    });
}

#[test]
fn a_row_is_marked_named_and_unmarked_as_a_transfer() {
    showing(two_accounts(), async |shown, cx| {
        let label = |view: &LedgerView| match &rows(view)[0].category {
            Category::Transfer { label, .. } => Some(label.to_string()),
            _ => None,
        };
        let labelled =
            |text: &'static str| move |view: &LedgerView| label(view).as_deref() == Some(text);
        shown.press("j t enter", cx);
        shown.until(cx, labelled("Transfer")).await;
        shown.press("enter down enter", cx);
        shown.until(cx, labelled("Transfer to Savings")).await;

        shown.press("ctrl-z", cx);
        shown.until(cx, labelled("Transfer")).await;

        shown.press("t up enter", cx);
        shown.until(cx, |view| label(view).is_none()).await;
        shown.press("ctrl-z", cx);
        shown.until(cx, labelled("Transfer")).await;
    });
}

#[test]
fn the_comboboxs_transfer_row_opens_the_transfer_menu_in_its_place() {
    showing(two_accounts(), async |shown, cx| {
        shown.press("j enter up enter", cx);
        assert!(shown.is_editing(cx));
        shown.press("x j escape", cx);
        assert!(!shown.is_editing(cx));
        assert_eq!(shown.cursor(cx), Some(0));
        assert_eq!(shown.selected(cx), [0; 0]);
        shown.press("j enter up enter enter", cx);
        shown
            .until_stored(cx, |rows| rows[1].transfer.is_some())
            .await;
    });
}

#[test]
fn a_transfer_among_the_selected_rows_is_left_alone_and_stays_selected() {
    let ledger = two_accounts();
    let transfer = stored(&ledger)[1].id;
    ledger.mark_transfers(&[transfer], None).unwrap();
    showing(ledger, async |shown, cx| {
        let bills = named(&shown.open.ledger, "Bills");
        shown.press("j x shift-j shift-j enter b i l enter", cx);
        shown
            .until_stored(cx, |rows| {
                categories(rows) == [bills, None, bills, None, None, None]
            })
            .await;
        shown.until(cx, |view| view.selection.len() == 1).await;
        assert_eq!(shown.selected(cx), [1]);
        assert!(stored(&shown.open.ledger)[1].transfer.is_some());
    });
}

#[test]
fn backspace_clears_a_category() {
    showing(two_accounts(), async |shown, cx| {
        shown.press("j enter b i l enter", cx);
        shown
            .until(cx, |view| rows(view)[0].category_id().is_some())
            .await;
        shown.press("backspace", cx);
        shown
            .until_stored(cx, |rows| categories(rows) == [None; 6])
            .await;
    });
}

#[test]
fn undo_is_refused_and_says_so_when_the_row_has_changed_since() {
    showing(two_accounts(), async |shown, cx| {
        let income = named(&shown.open.ledger, "Income");
        shown.press("j enter b i l enter", cx);
        shown
            .until(cx, |view| rows(view)[0].category_id().is_some())
            .await;
        let id = stored(&shown.open.ledger)[0].id;
        shown.open.ledger.set_category(&[id], income).unwrap();

        shown.press("ctrl-z", cx);
        shown.settle(cx).await;
        let problem = shown.problem(cx).unwrap();
        assert!(problem.contains("can\u{2019}t be undone"), "{problem}");
        assert_eq!(categories(&stored(&shown.open.ledger))[0], income);
        shown.press("escape", cx);
        assert_eq!(shown.problem(cx), None);
    });
}

#[test]
fn focus_and_selection_stay_on_their_rows_when_new_ones_arrive() {
    let ledger = ledger_with(200);
    showing(ledger, async |shown, cx| {
        for _ in 0..40 {
            shown.press("j", cx);
        }
        shown.press("x j j x", cx);
        let ids = |view: &LedgerView, indexes: &[usize]| {
            indexes
                .iter()
                .map(|&index| rows(view)[index].id)
                .collect::<Vec<_>>()
        };
        let before = shown.view.read_with(cx, |view, _| ids(view, &[39, 41]));
        let place = shown.at(41, Column::Date, cx);

        let saver = account(&shown.open.ledger, "Saver", "GBP");
        let newer = [(date(2027, 1, 1), -100, "Bakery"); 30];
        import(&shown.open.ledger, saver, "GBP", &newer);
        shown.until(cx, |view| rows(view).len() == 230).await;

        assert_eq!(shown.cursor(cx), Some(71));
        assert_eq!(shown.selected(cx), [69, 71]);
        let after = shown.view.read_with(cx, |view, _| ids(view, &[69, 71]));
        assert_eq!(after, before);
        assert_eq!(shown.at(71, Column::Date, cx), place);
        shown.press("j", cx);
        assert_eq!(shown.cursor(cx), Some(72));
    });
}

#[test]
fn an_open_editor_and_its_text_survive_a_reload() {
    showing(two_accounts(), async |shown, cx| {
        shown.press("j enter p e t", cx);
        let name = stacktite_core::CategoryName::new("Petrol").unwrap();
        let petrol = shown
            .open
            .ledger
            .create_category(&name, stacktite_core::CategoryKind::Spending)
            .unwrap();
        let generation = shown.view.read_with(cx, |view, _| view.generation);
        shown.until(cx, |view| view.generation > generation).await;
        assert!(shown.is_editing(cx));
        shown.press("up enter", cx);
        shown
            .until_stored(cx, |rows| categories(rows)[0] == Some(petrol.id))
            .await;
    });
}

#[test]
fn tab_goes_to_the_next_uncategorised_row_even_past_what_is_loaded() {
    let ledger = ledger_with(MAX_PAGE_SIZE * 2 + 20);
    let all = stored(&ledger);
    let target = MAX_PAGE_SIZE + 300;
    let done: Vec<_> = all
        .iter()
        .enumerate()
        .filter(|(index, _)| ![0, 3, target].contains(index))
        .map(|(_, row)| row.id)
        .collect();
    ledger.set_category(&done, named(&ledger, "Bills")).unwrap();
    showing(ledger, async move |shown, cx| {
        shown.press("j enter", cx);
        assert!(shown.is_editing(cx));
        shown.press("tab", cx);
        assert_eq!(shown.cursor(cx), Some(3));
        assert!(shown.is_editing(cx));
        shown.press("tab", cx);
        shown
            .until(cx, |view| {
                view.selection.index(rows(view)) == Some(target) && view.editing.is_some()
            })
            .await;
        shown.press("tab", cx);
        shown.settle(cx).await;
        assert!(!shown.is_editing(cx));
        assert_eq!(shown.cursor(cx), Some(target));
    });
}

#[test]
fn the_rows_keys_do_nothing_in_other_places_or_under_a_dialog() {
    showing(two_accounts(), async |shown, cx| {
        let bills = named(&shown.open.ledger, "Bills");
        shown.press("j enter b i l enter", cx);
        shown
            .until_stored(cx, |rows| categories(rows)[0] == bills)
            .await;
        for elsewhere in ["ctrl-1", "ctrl-,"] {
            shown.press("ctrl-2", cx);
            shown.open.press(elsewhere, cx);
            shown.press("ctrl-z j", cx);
            shown.settle(cx).await;
            assert_eq!(categories(&stored(&shown.open.ledger))[0], bills);
            assert_eq!(shown.cursor(cx), Some(0));
        }
    });
}

#[test]
fn quick_changes_are_made_in_order_and_undo_takes_back_only_the_last() {
    showing(two_accounts(), async |shown, cx| {
        let bills = named(&shown.open.ledger, "Bills");
        for keys in ["b i l enter", "g r o enter", "i n c enter"] {
            shown.open.press("j", cx);
            shown.open.press("k", cx);
            shown.open.press("enter", cx);
            for key in keys.split(' ') {
                shown.open.press(key, cx);
            }
        }
        shown.press("j enter b i l enter", cx);
        shown
            .until_stored(cx, |rows| categories(rows)[1] == bills)
            .await;
        let income = named(&shown.open.ledger, "Income");
        assert_eq!(categories(&stored(&shown.open.ledger))[0], income);
        shown.press("ctrl-z ctrl-z", cx);
        shown
            .until_stored(cx, |rows| categories(rows)[1].is_none())
            .await;
        shown.settle(cx).await;
        assert_eq!(categories(&stored(&shown.open.ledger))[0], income);
    });
}

#[test]
fn a_change_made_in_one_account_is_undone_from_the_whole_ledger() {
    showing(two_accounts(), async |shown, cx| {
        let bills = named(&shown.open.ledger, "Bills");
        let (_, accounts) = shown.open.ledger.list_accounts().unwrap();
        let drill = Drill {
            filter: TransactionFilter::account(accounts[0].id),
            name: "Current".into(),
            from: Place::Accounts,
        };
        let shell = shown.open.shell.clone();
        shown
            .open
            .window
            .update(cx, |_, window, cx| {
                shell.update(cx, |shell, cx| shell.drill(drill, window, cx))
            })
            .unwrap();
        let drilled = shell.read_with(cx, |shell, _| shell.drilled.clone().unwrap());
        for _ in 0..500 {
            shown.draw(cx);
            if drilled.read_with(cx, |view, _| !rows(view).is_empty()) {
                break;
            }
            pause(cx, 10).await;
        }
        shown.press("j enter b i l enter", cx);
        shown
            .until_stored(cx, |rows| categories(rows)[0] == bills)
            .await;

        shown.press("ctrl-1 ctrl-2 ctrl-z", cx);
        shown
            .until_stored(cx, |rows| categories(rows) == [None; 6])
            .await;
    });
}

#[test]
fn a_reload_overtaken_by_another_write_does_not_cut_the_list_short() {
    let ledger = ledger_with(MAX_PAGE_SIZE * 2 + 20);
    showing(ledger, async |shown, cx| {
        let target = MAX_PAGE_SIZE + 300;
        let scroll = |view: &mut LedgerView| {
            let last = rows(view).len().min(target);
            view.scroll.scroll_to_item(last, ScrollStrategy::Bottom);
        };
        for _ in 0..500 {
            shown.view.update(cx, |view, cx| {
                scroll(view);
                cx.notify();
            });
            shown.draw(cx);
            if shown
                .view
                .read_with(cx, |view, _| rows(view).len() > target)
            {
                break;
            }
            pause(cx, 5).await;
        }
        let chosen = shown.at(target - 3, Column::Box, cx);
        shown.click(chosen, Modifiers::default(), cx);
        assert_eq!(shown.selected(cx), [target - 3]);

        shown.view.read_with(cx, |view, _| {
            let Load::Loaded(register) = &view.load else {
                panic!("nothing is loaded");
            };
            let ledger = &shown.open.ledger;
            for whole in [true, false] {
                let filter = register.filter.clone();
                let mut read = Register::read(ledger, filter, None, 2026).unwrap();
                read.reads_as_far = whole;
                assert_eq!(view.should_show(&Load::Loaded(Box::new(read))), whole);
            }
        });

        let elsewhere = shown.open.ledger.clone();
        let other = stored(&elsewhere)[0].id;
        let bills = named(&elsewhere, "Bills");
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let writes = cx.background_spawn(async move {
            while !stopped.load(Ordering::Relaxed) {
                for category in [bills, None] {
                    elsewhere.set_category(&[other], category).unwrap();
                }
            }
        });
        for round in 0..80 {
            shown.draw(cx);
            pause(cx, 10).await;
            assert_eq!(shown.selected(cx), [target - 3], "round {round}");
            assert_eq!(shown.cursor(cx), Some(target - 3), "round {round}");
        }
        stop.store(true, Ordering::Relaxed);
        writes.await;
        shown.settle(cx).await;
        assert_eq!(shown.selected(cx), [target - 3]);
    });
}

#[test]
fn an_editor_closed_by_a_reload_gives_the_focus_back_to_the_rows() {
    showing(ledger_with(60), async |shown, cx| {
        let on_rows = |cx: &mut AsyncApp| {
            let rows = shown.view.read_with(cx, |view, _| view.rows_focus.clone());
            shown
                .open
                .window
                .update(cx, |_, window, _| rows.is_focused(window))
                .unwrap()
        };
        shown.press("j j t [", cx);
        shown.settle(cx).await;
        assert!(shown.is_editing(cx), "the menu keeps the period keys out");
        assert!(!on_rows(cx));

        shown.open.shell.update(cx, |shell, cx| {
            let february = crate::period::months::tests::range("2026-02", "2026-02");
            shell.period.update(cx, |period, cx| {
                period.choose(ChosenPeriod::Months(february), cx);
            });
        });
        shown.until(cx, |view| view.editing.is_none()).await;
        assert!(on_rows(cx));
        shown.press("j enter b i l enter", cx);
        let bills = named(&shown.open.ledger, "Bills");
        shown
            .until_stored(cx, |rows| categories(rows).contains(&bills))
            .await;
    });
}
