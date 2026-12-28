use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use gpui::{AsyncApp, Focusable};
use stacktite_core::{CategoryKind, Currency, Money, MonthlyTarget};
use stacktite_ledger::{CategoryFilter, CategoryId, Flow, Ledger, Search};

use super::filtering::parts_set;
use super::*;
use crate::period::months::tests::range;
use crate::places::Place;
use crate::synthetic::{account, account_in, import_lines};
use crate::tests::{Open, in_a_window_over};

struct Shown {
    open: Open,
    view: Entity<LedgerView>,
}

impl Shown {
    fn draw(&self, cx: &mut AsyncApp) {
        self.open.draw(cx);
        self.open.draw(cx);
    }

    async fn until(&self, cx: &mut AsyncApp, reached: impl Fn(&LedgerView) -> bool) {
        for _ in 0..500 {
            self.draw(cx);
            if self.view.read_with(cx, |view, _| reached(view)) {
                return;
            }
            pause(cx, 10).await;
        }
        let last = self.view.read_with(cx, |view, _| line(view));
        panic!("the view never got there: {last:?}");
    }

    async fn until_line(&self, cx: &mut AsyncApp, expected: &str) {
        self.until(cx, |view| line(view).as_deref() == Some(expected))
            .await;
    }

    async fn settle(&self, cx: &mut AsyncApp) {
        for _ in 0..10 {
            pause(cx, 30).await;
            self.draw(cx);
        }
    }

    fn press(&self, keys: &'static str, cx: &mut AsyncApp) {
        for key in keys.split(' ') {
            self.open.press(key, cx);
            self.open.draw(cx);
        }
    }

    fn typed(&self, cx: &mut AsyncApp) -> String {
        self.view.read_with(cx, |view, cx| {
            view.header.search.read(cx).text(cx).to_owned()
        })
    }

    fn in_view<R>(
        &self,
        cx: &mut AsyncApp,
        act: impl FnOnce(&mut LedgerView, &mut Window, &mut Context<LedgerView>) -> R,
    ) -> R {
        self.open
            .window
            .update(cx, |_, window, cx| {
                self.view.update(cx, |view, cx| act(view, window, cx))
            })
            .unwrap()
    }

    fn is_searching(&self, cx: &mut AsyncApp) -> bool {
        self.in_view(cx, |view, window, cx| {
            view.header.search.focus_handle(cx).is_focused(window)
        })
    }

    fn press_on(
        &self,
        control: impl Fn(&LedgerView) -> FocusHandle,
        key: &'static str,
        cx: &mut AsyncApp,
    ) {
        self.in_view(cx, |view, window, cx| window.focus(&control(view), cx));
        self.draw(cx);
        self.press(key, cx);
    }

    fn is_in_the_rows(&self, cx: &mut AsyncApp) -> bool {
        self.in_view(cx, |view, window, _| view.rows_focus.is_focused(window))
    }

    fn missing(&self, cx: &mut AsyncApp) -> Missing {
        self.view
            .read_with(cx, |view, _| view.missing(loaded(view).unwrap()))
    }

    fn chosen(&self, cx: &mut AsyncApp) -> Option<ChosenPeriod> {
        let period = self
            .open
            .shell
            .read_with(cx, |shell, _| shell.period.clone());
        period.read_with(cx, |period, _| period.chosen())
    }

    fn drill(&self, drill: Drill, cx: &mut AsyncApp) -> Shown {
        let shell = self.open.shell.clone();
        self.open
            .window
            .update(cx, |_, window, cx| {
                shell.update(cx, |shell, cx| shell.drill(drill, window, cx))
            })
            .unwrap();
        let view = shell.read_with(cx, |shell, _| shell.drilled.clone().unwrap());
        Shown {
            open: Open {
                ledger: self.open.ledger.clone(),
                shell,
                window: self.open.window,
            },
            view,
        }
    }
}

async fn pause(cx: &mut AsyncApp, millis: u64) {
    let wait = Duration::from_millis(millis);
    cx.background_executor().timer(wait).await;
}

fn loaded(view: &LedgerView) -> Option<&Register> {
    match &view.load {
        Load::Loaded(register) => Some(register),
        _ => None,
    }
}

fn line(view: &LedgerView) -> Option<String> {
    let register = loaded(view)?;
    Some(if register.is_filtered() {
        register.matched.count_and_totals()
    } else {
        register.matched.count()
    })
}

fn category_figures(view: &LedgerView) -> Vec<(String, String)> {
    loaded(view).map_or(Vec::new(), |register| {
        register
            .category_figures
            .iter()
            .map(|shown| (shown.label.to_string(), shown.value.to_string()))
            .collect()
    })
}

fn pairs(figures: &[(&str, &str)]) -> Vec<(String, String)> {
    figures
        .iter()
        .map(|(label, value)| ((*label).to_owned(), (*value).to_owned()))
        .collect()
}

fn named(ledger: &Ledger, name: &str) -> CategoryId {
    let (_, categories) = ledger.list_categories().unwrap();
    categories
        .iter()
        .find(|stored| stored.category.name.as_str() == name)
        .unwrap()
        .id
}

fn put(ledger: &Ledger, words: &str, category: &str) {
    let filter = TransactionFilter {
        search: Search::new(words).unwrap(),
        ..TransactionFilter::everything()
    };
    let (_, page) = ledger
        .list_transactions(&filter, None, MAX_PAGE_SIZE)
        .unwrap();
    let ids: Vec<_> = page.transactions.iter().map(|stored| stored.id).collect();
    ledger
        .set_category(&ids, Some(named(ledger, category)))
        .unwrap();
}

fn two_accounts() -> Ledger {
    let ledger = Ledger::open_in_memory().unwrap();
    let card = account(&ledger, "Credit card");
    let current = account(&ledger, "Current");
    import_lines(
        &ledger,
        card,
        &[
            ("2026-11-02", -5_218, "GREENWAY SUPERMARKET"),
            ("2026-11-05", -340, "LANTERN COFFEE"),
            ("2026-11-09", -985, "GREENWAY SUPERMARKET"),
        ],
    );
    import_lines(
        &ledger,
        current,
        &[
            ("2026-10-20", -2_000, "GREENWAY SUPERMARKET"),
            ("2026-11-20", -1_460, "FARM SHOP"),
            ("2026-11-28", 284_000, "SALARY"),
        ],
    );
    put(&ledger, "greenway", "Groceries");
    put(&ledger, "farm", "Groceries");
    put(&ledger, "salary", "Income");
    ledger
}

fn into_groceries(ledger: &Ledger) -> Drill {
    let category = CategoryFilter::In(named(ledger, "Groceries"));
    Drill::into_category(category, "Groceries", Place::Accounts)
}

fn showing(ledger: Ledger, test: impl AsyncFnOnce(Shown, &mut AsyncApp) + 'static) {
    in_a_window_over(ledger, async move |open, cx| {
        open.press("ctrl-2", cx);
        let view = open.shell.read_with(cx, |shell, _| shell.ledger.clone());
        let shown = Shown { open, view };
        shown.until(cx, |view| loaded(view).is_some()).await;
        test(shown, cx).await;
    });
}

#[test]
fn typing_narrows_the_rows_and_escape_brings_them_back() {
    showing(two_accounts(), async |shown, cx| {
        shown.until_line(cx, "5 rows").await;
        shown.press("/", cx);
        assert!(shown.is_searching(cx));
        assert_eq!(shown.typed(cx), "");

        shown.press("g r e e n", cx);
        shown.until_line(cx, "2 rows · \u{2212}£62.03").await;
        assert_eq!(shown.typed(cx), "green");
        assert_eq!(
            shown.view.read_with(cx, |view, _| parts_set(&view.filter)),
            0
        );

        shown.press("escape", cx);
        assert!(!shown.is_searching(cx));
        assert_eq!(shown.typed(cx), "");
        shown.until_line(cx, "5 rows").await;
        assert!(shown.is_in_the_rows(cx));
    });
}

#[test]
fn enter_turns_the_words_into_a_chip_that_later_words_join() {
    showing(two_accounts(), async |shown, cx| {
        let words = |cx: &mut AsyncApp| {
            shown
                .view
                .read_with(cx, |view, _| view.filter.search.as_str().to_owned())
        };
        shown.press("/ g r e e n enter", cx);
        assert_eq!((words(cx), shown.typed(cx)), ("green".into(), "".into()));
        assert!(!shown.is_searching(cx));
        shown.until_line(cx, "2 rows · \u{2212}£62.03").await;

        shown.press("/ 9 . 8 5", cx);
        shown.until_line(cx, "1 row · \u{2212}£9.85").await;
        shown.press("enter", cx);
        assert_eq!(words(cx), "green 9.85");
        shown.settle(cx).await;
        shown.until_line(cx, "1 row · \u{2212}£9.85").await;

        shown.press_on(|view| view.header.clear_words.clone(), "enter", cx);
        shown.until_line(cx, "5 rows").await;
        assert!(shown.is_in_the_rows(cx));
    });
}

#[test]
fn an_account_and_a_category_are_chosen_changed_and_cleared_together() {
    showing(two_accounts(), async |shown, cx| {
        shown.until_line(cx, "5 rows").await;
        let focus = |of: fn(&LedgerView) -> &Entity<crate::select::Select>, cx: &mut AsyncApp| {
            shown.in_view(cx, |view, window, cx| {
                let handle = of(view).focus_handle(cx);
                window.focus(&handle, cx);
            });
        };
        focus(|view| view.header.accounts(), cx);
        shown.press("enter down enter", cx);
        shown.until_line(cx, "3 rows · \u{2212}£65.43").await;

        focus(|view| view.header.categories(), cx);
        shown.press("enter down enter", cx);
        shown.until_line(cx, "1 row · \u{2212}£3.40").await;
        assert_eq!(
            shown.view.read_with(cx, |view, _| parts_set(&view.filter)),
            2
        );

        shown.press_on(|view| view.header.clear_all.clone(), "enter", cx);
        shown.until_line(cx, "5 rows").await;
        let chosen = shown.view.read_with(cx, |view, cx| {
            (
                view.header.accounts().read(cx).chosen(),
                view.header.categories().read(cx).chosen(),
            )
        });
        assert_eq!(chosen, (Some(0), Some(0)));
    });
}

#[test]
fn a_category_opened_on_its_own_has_its_figures_until_something_is_added() {
    let ledger = two_accounts();
    let gbp = Currency::new("GBP").unwrap();
    let target = MonthlyTarget::new(Money::from_minor(5_000, gbp)).unwrap();
    ledger
        .set_category_target(named(&ledger, "Groceries"), Some(target))
        .unwrap();
    showing(ledger, async |shown, cx| {
        let shown = shown.drill(into_groceries(&shown.open.ledger), cx);
        let expected = pairs(&[
            ("Spent", "£76.63"),
            ("Target £50", "£27 over"),
            ("Rows", "3"),
        ]);
        shown
            .until(cx, |view| category_figures(view) == expected)
            .await;
        let about = |view: &LedgerView| view.is_about_its_thing();
        assert!(shown.view.read_with(cx, |view, _| about(view)));

        shown.press("/ f a r m", cx);
        shown.until_line(cx, "1 row · \u{2212}£14.60").await;
        assert!(!shown.view.read_with(cx, |view, _| about(view)));

        shown.press("z", cx);
        shown.until_line(cx, "0 rows").await;
        assert_eq!(shown.missing(cx), Missing::Matches);
        shown.press_on(|view| view.clear_focus.clone(), "enter", cx);
        shown
            .until(cx, |view| about(view) && category_figures(view) == expected)
            .await;
    });
}

#[test]
fn a_category_of_income_says_what_was_received() {
    let ledger = two_accounts();
    let income = named(&ledger, "Income");
    ledger
        .set_category_kind(income, CategoryKind::Income)
        .unwrap();
    showing(ledger, async move |shown, cx| {
        let drill = Drill::into_category(CategoryFilter::In(income), "Income", Place::Home);
        let shown = shown.drill(drill, cx);
        let expected = pairs(&[("Received", "£2,840.00"), ("Rows", "1")]);
        shown
            .until(cx, |view| category_figures(view) == expected)
            .await;
    });
}

#[test]
fn a_category_in_two_currencies_has_figures_for_each() {
    let ledger = two_accounts();
    let euros = account_in(&ledger, "Travel", "EUR");
    import_lines(&ledger, euros, &[("2026-11-11", -700, "GREENWAY LISBOA")]);
    put(&ledger, "lisboa", "Groceries");
    showing(ledger, async |shown, cx| {
        shown.press("/ g r e e n", cx);
        shown
            .until_line(cx, "3 rows · \u{2212}€7.00 · \u{2212}£62.03")
            .await;

        let shown = shown.drill(into_groceries(&shown.open.ledger), cx);
        let expected = pairs(&[("Spent", "€7.00"), ("Spent", "£76.63"), ("Rows", "4")]);
        shown
            .until(cx, |view| category_figures(view) == expected)
            .await;

        let mut only_euros = into_groceries(&shown.open.ledger);
        only_euros.filter.currency = Some(Currency::new("EUR").unwrap());
        let shown = shown.drill(only_euros, cx);
        let expected = pairs(&[("Spent", "€7.00"), ("Rows", "1")]);
        shown
            .until(cx, |view| category_figures(view) == expected)
            .await;
    });
}

#[test]
fn uncategorised_spending_opens_with_what_was_spent() {
    showing(two_accounts(), async |shown, cx| {
        let mut drill =
            Drill::into_category(CategoryFilter::Uncategorised, "Uncategorised", Place::Home);
        drill.filter.flow = Some(Flow::WentOut);
        let shown = shown.drill(drill, cx);
        let expected = pairs(&[("Spent", "£3.40"), ("Rows", "1")]);
        shown
            .until(cx, |view| category_figures(view) == expected)
            .await;
    });
}

#[test]
fn back_returns_to_the_place_and_the_period_it_was_opened_from() {
    let ledger = two_accounts();
    ledger
        .choose_period(ChosenPeriod::Months(range("2026-10", "2026-10")))
        .unwrap();
    showing(ledger, async |shown, cx| {
        shown.until_line(cx, "1 row").await;
        let drilled = shown.drill(into_groceries(&shown.open.ledger), cx);
        drilled
            .until(cx, |view| {
                line(view).is_some_and(|line| line.starts_with('1'))
            })
            .await;
        drilled.press("]", cx);
        drilled
            .until(cx, |view| {
                line(view).is_some_and(|line| line.starts_with('3'))
            })
            .await;
        drilled.press("ctrl-[", cx);
        let (current, back) = shown
            .open
            .shell
            .read_with(cx, |shell, _| (shell.current, shell.drilled.is_none()));
        assert_eq!((current, back), (Place::Accounts, true));
        shown.until_line(cx, "1 row").await;
    });
}

#[test]
fn back_leaves_a_period_nobody_chose_free_to_follow_new_months() {
    showing(two_accounts(), async |shown, cx| {
        let drilled = shown.drill(into_groceries(&shown.open.ledger), cx);
        drilled.until(cx, |view| loaded(view).is_some()).await;
        drilled.press("ctrl-[", cx);
        shown.settle(cx).await;
        assert_eq!(shown.open.ledger.period().unwrap().1.chosen, None);
    });
}

#[test]
fn back_forgets_a_period_chosen_only_inside() {
    showing(two_accounts(), async |shown, cx| {
        let drilled = shown.drill(into_groceries(&shown.open.ledger), cx);
        drilled.press("[", cx);
        assert!(shown.chosen(cx).is_some());
        drilled.press("ctrl-[", cx);
        assert_eq!(shown.chosen(cx), None);
        shown.settle(cx).await;
        assert_eq!(shown.open.ledger.period().unwrap().1.chosen, None);
        shown.until_line(cx, "5 rows").await;
    });
}

#[test]
fn back_shows_a_newer_month_imported_while_an_account_was_open() {
    let ledger = two_accounts();
    let spare = account(&ledger, "Spare");
    showing(ledger, async move |shown, cx| {
        let opened = crate::places::accounts::AccountOpened {
            account: spare,
            name: "Spare".into(),
        };
        let drilled = shown.drill(Drill::from_account(&opened, Place::Accounts), cx);
        import_lines(
            &shown.open.ledger,
            spare,
            &[("2026-12-03", -500, "CORNER SHOP")],
        );
        drilled.until_line(cx, "1 row · \u{2212}£5.00").await;
        drilled.press("ctrl-[", cx);
        shown.settle(cx).await;
        shown.until_line(cx, "1 row").await;
        assert_eq!(shown.open.ledger.period().unwrap().1.chosen, None);
    });
}

#[test]
fn escape_from_a_search_that_matches_nothing_still_reaches_the_rows() {
    showing(two_accounts(), async |shown, cx| {
        shown.press("/ z z", cx);
        shown.until_line(cx, "0 rows").await;
        shown.press("escape", cx);
        assert!(shown.is_in_the_rows(cx));
        shown.until_line(cx, "5 rows").await;
        assert!(shown.is_in_the_rows(cx));
        shown.press("down", cx);
        shown
            .until(cx, |view| view.selection.cursor().is_some())
            .await;
    });
}

#[test]
fn the_keys_of_a_place_wait_while_a_filters_menu_is_open() {
    showing(two_accounts(), async |shown, cx| {
        shown.until_line(cx, "5 rows").await;
        shown.in_view(cx, |view, window, cx| {
            let menu = view.header.categories().focus_handle(cx);
            window.focus(&menu, cx);
        });
        shown.press("enter", cx);
        shown.press("j [ /", cx);
        assert!(!shown.is_in_the_rows(cx) && !shown.is_searching(cx));
        assert_eq!(shown.chosen(cx), None);
        shown.press("down enter", cx);
        shown.until_line(cx, "1 row · \u{2212}£3.40").await;
    });
}

#[test]
fn only_one_account_or_category_takes_over_the_title() {
    let ledger = two_accounts();
    let groceries = into_groceries(&ledger);
    let with = |change: fn(&mut TransactionFilter)| {
        let mut drill = groceries.clone();
        change(&mut drill.filter);
        drill
    };
    let titled = [
        (with(|_| {}), true),
        (
            with(|filter| filter.currency = Some(Currency::new("GBP").unwrap())),
            true,
        ),
        (with(|filter| filter.flow = Some(Flow::WentOut)), false),
        (
            with(|filter| filter.search = Search::new("farm").unwrap()),
            false,
        ),
        (
            with(|filter| {
                filter.category = None;
                filter.flow = Some(Flow::CameIn);
            }),
            false,
        ),
        (
            with(|filter| {
                filter.category = Some(CategoryFilter::Uncategorised);
                filter.flow = Some(Flow::WentOut);
            }),
            true,
        ),
    ];
    showing(ledger, async move |shown, cx| {
        for (drill, titled) in titled {
            let shown = shown.drill(drill.clone(), cx);
            shown.until(cx, |view| loaded(view).is_some()).await;
            let about = shown
                .view
                .read_with(cx, |view, _| view.is_about_its_thing());
            assert_eq!(about, titled, "{:?}", drill.filter);
        }
    });
}

#[test]
fn an_old_search_never_replaces_a_newer_one() {
    let ledger = Ledger::open_in_memory().unwrap();
    let everyday = account(&ledger, "Everyday");
    let lines: Vec<_> = (0..900)
        .map(|index| {
            let payee = ["TEA", "TEAPOT", "TEAPOTS"][index % 3];
            ("2026-11-05", -100, payee)
        })
        .collect();
    import_lines(&ledger, everyday, &lines);
    showing(ledger, async |shown, cx| {
        shown.until_line(cx, "900 rows").await;
        let searched = Rc::new(RefCell::new(Vec::new()));
        let seen = searched.clone();
        cx.update(|cx| {
            cx.observe(&shown.view, move |view, cx| {
                let register = loaded(view.read(cx)).unwrap();
                let search = register.filter.search.as_str().to_owned();
                if seen.borrow().last() != Some(&search) {
                    seen.borrow_mut().push(search);
                }
            })
            .detach();
        });
        shown.press("/ t e a p o t s", cx);
        shown.until_line(cx, "300 rows · \u{2212}£300.00").await;
        shown.settle(cx).await;
        shown.until_line(cx, "300 rows · \u{2212}£300.00").await;
        let searched = searched.borrow();
        assert_eq!(searched.last().map(String::as_str), Some("teapots"));
        assert!(searched.iter().map(String::len).is_sorted(), "{searched:?}");
    });
}

#[test]
fn a_search_that_only_other_months_match_says_so() {
    showing(two_accounts(), async |shown, cx| {
        let elsewhere = |view: &LedgerView| loaded(view).map(|register| register.outside_period);
        shown.press("/ 2 0 . 0 0", cx);
        shown.until_line(cx, "0 rows").await;
        assert_eq!(
            shown.view.read_with(cx, |view, _| elsewhere(view)),
            Some(true)
        );
        shown.press("1 2", cx);
        shown.until(cx, |view| elsewhere(view) == Some(false)).await;
        shown.until_line(cx, "0 rows").await;
    });
}

#[test]
fn a_search_that_is_too_long_says_so_and_other_filters_still_apply() {
    let longest = "x".repeat(200);
    let ledger = Ledger::open_in_memory().unwrap();
    let [everyday, travel] = ["Everyday", "Travel"].map(|name| account(&ledger, name));
    for (account, minor) in [(everyday, -300), (travel, -700)] {
        import_lines(&ledger, account, &[("2026-11-02", minor, &longest)]);
    }
    showing(ledger, async move |shown, cx| {
        let filter = |account| TransactionFilter {
            account,
            search: Search::new(&longest).unwrap(),
            ..TransactionFilter::everything()
        };
        shown.in_view(cx, |view, _, cx| view.set_filter(filter(None), cx));
        shown.until_line(cx, "2 rows · \u{2212}£10.00").await;

        shown.press("/ b", cx);
        shown.view.read_with(cx, |view, _| {
            let problem = view.search_problem.as_deref().unwrap();
            assert!(problem.contains("202 characters"), "{problem}");
        });
        shown.in_view(cx, |view, _, cx| view.set_filter(filter(Some(travel)), cx));
        shown.until_line(cx, "1 row · \u{2212}£7.00").await;

        shown.press("enter", cx);
        assert_eq!(shown.typed(cx), "b");
        shown.press("escape", cx);
        let problem = shown
            .view
            .read_with(cx, |view, _| view.search_problem.clone());
        assert_eq!(problem, None);
    });
}

#[test]
fn a_filter_whose_account_or_category_is_deleted_elsewhere_lets_it_go() {
    let ledger = two_accounts();
    let spare = account(&ledger, "Spare");
    showing(ledger, async move |shown, cx| {
        let groceries = named(&shown.open.ledger, "Groceries");
        shown.in_view(cx, |view, _, cx| {
            view.set_filter(TransactionFilter::account(spare), cx);
        });
        shown.until_line(cx, "0 rows").await;
        let (_, details) = shown.open.ledger.account_details(spare).unwrap();
        shown
            .open
            .ledger
            .delete_account(spare, &details.contents)
            .unwrap();
        shown.until_line(cx, "5 rows").await;

        let filter = into_groceries(&shown.open.ledger).filter;
        shown.in_view(cx, |view, _, cx| view.set_filter(filter, cx));
        shown.until_line(cx, "3 rows · \u{2212}£76.63").await;
        let ledger = &shown.open.ledger;
        let (_, counted) = ledger.category_use(groceries).unwrap();
        ledger
            .delete_category_moving_rows(groceries, None, counted)
            .unwrap();
        shown.until_line(cx, "5 rows").await;
        assert_eq!(
            shown.view.read_with(cx, |view, _| parts_set(&view.filter)),
            0
        );
    });
}

#[test]
fn a_category_deleted_while_it_is_open_says_so() {
    showing(two_accounts(), async |shown, cx| {
        let groceries = named(&shown.open.ledger, "Groceries");
        let shown = shown.drill(into_groceries(&shown.open.ledger), cx);
        shown.until(cx, |view| loaded(view).is_some()).await;
        let ledger = &shown.open.ledger;
        let (_, counted) = ledger.category_use(groceries).unwrap();
        ledger
            .delete_category_moving_rows(groceries, None, counted)
            .unwrap();
        shown
            .until(cx, |view| matches!(view.load, Load::Gone(Gone::Category)))
            .await;
    });
}

#[test]
fn the_search_key_belongs_to_the_ledger_and_needs_something_to_search() {
    showing(two_accounts(), async |shown, cx| {
        shown.press("ctrl-1 /", cx);
        assert!(!shown.is_searching(cx));
        shown.press("ctrl-2 /", cx);
        assert!(shown.is_searching(cx));
        shown.press("/", cx);
        assert_eq!(shown.typed(cx), "/");
    });
    showing(Ledger::open_in_memory().unwrap(), async |shown, cx| {
        shown.press("/", cx);
        assert!(!shown.is_searching(cx));
    });
}

#[test]
fn filters_stay_while_another_place_is_shown() {
    showing(two_accounts(), async |shown, cx| {
        shown.press("/ g r e e n enter", cx);
        shown.until_line(cx, "2 rows · \u{2212}£62.03").await;
        shown.press("ctrl-4 ctrl-2", cx);
        shown.settle(cx).await;
        shown.until_line(cx, "2 rows · \u{2212}£62.03").await;
    });
}
