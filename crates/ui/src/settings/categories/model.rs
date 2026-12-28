use std::ops::Range;

use gpui::SharedString;
use stacktite_core::{CategoryKind, Currency, Date, MonthlyTarget};
use stacktite_ledger::{
    AccountId, CategoryId, CategoryRows, CategoryUse, Error, Ledger, Period, Result, Revision,
    RuleAction, RuleEdit, RuleId, StoredAccount, StoredRule, today,
};

use crate::dialog::Question;
use crate::money;
use crate::places::accounts::form;
use crate::places::ledger::date_label;
use crate::select::{Mark, SelectOption};
use crate::transfer_menu::{self, Direction};

pub(super) const NONE: &str = "\u{2014}";

const NEVER_THIS_YEAR: u16 = 0;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Shape {
    pub(super) categories: Vec<CategoryRows>,
    pub(super) rules: Vec<StoredRule>,
    pub(super) accounts: Vec<StoredAccount>,
    pub(super) today: Date,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Item {
    CategoriesHead,
    Category(CategoryId),
    NoCategories,
    RulesHead,
    Rule(RuleId),
    NoRules,
}

impl Shape {
    pub(super) fn read(ledger: &Ledger) -> Result<(Revision, Self)> {
        let today = today()?;
        let day = |month, day| Date::new(today.year(), month, day);
        let year = match (day(1, 1), day(12, 31)) {
            (Ok(first), Ok(last)) => Period::new(first, last).ok(),
            _ => None,
        };
        let year = year.expect("every year starts before it ends");
        let (revision, categories) = ledger.list_category_rows(year)?;
        let (_, rules) = ledger.list_rules()?;
        let (_, accounts) = ledger.list_accounts()?;
        let shape = Shape {
            categories,
            rules,
            accounts,
            today,
        };
        Ok((revision, shape))
    }

    pub(super) fn items(&self) -> Vec<Item> {
        let categories = self.categories.iter().map(|row| row.stored.id);
        let rules = self.rules.iter().map(|rule| rule.id);
        let mut items = vec![Item::CategoriesHead];
        items.extend(categories.map(Item::Category));
        if self.categories.is_empty() {
            items.push(Item::NoCategories);
        }
        items.push(Item::RulesHead);
        items.extend(rules.map(Item::Rule));
        if self.rules.is_empty() {
            items.push(Item::NoRules);
        }
        items
    }

    pub(super) fn category(&self, id: CategoryId) -> Option<&CategoryRows> {
        self.categories.iter().find(|row| row.stored.id == id)
    }

    pub(super) fn category_name(&self, id: CategoryId) -> SharedString {
        self.category(id)
            .map(|row| row.stored.category.name.as_str().to_owned().into())
            .unwrap_or_default()
    }

    pub(super) fn rule(&self, id: RuleId) -> Option<&StoredRule> {
        self.rules.iter().find(|rule| rule.id == id)
    }

    fn account_name(&self, id: AccountId) -> Option<&str> {
        let account = self.accounts.iter().find(|stored| stored.id == id)?;
        Some(account.account.name())
    }

    pub(super) fn transfer(&self, named: Option<AccountId>) -> SharedString {
        let account = named.and_then(|id| self.account_name(id));
        transfer_menu::label(Direction::Either, account)
    }

    pub(super) fn target_currency(&self, category: &CategoryRows) -> Currency {
        category.stored.target.map_or_else(
            || form::newest_currency(&self.accounts),
            |target| target.amount().currency(),
        )
    }

    pub(super) fn another_currency(&self, than: Currency) -> Option<Currency> {
        let mut currencies = self.accounts.iter().map(|stored| stored.account.currency());
        currencies.find(|&currency| currency != than)
    }

    pub(super) fn actions(&self) -> Vec<(RuleAction, SelectOption)> {
        let categories = self.categories.iter().map(|row| {
            let category = &row.stored.category;
            let option = SelectOption::new(category.name.as_str().to_owned())
                .mark(Mark::Category(category.swatch));
            (RuleAction::Category(row.stored.id), option)
        });
        let named = self.accounts.iter().map(|stored| Some(stored.id));
        let transfers = std::iter::once(None).chain(named).map(|named| {
            let option = SelectOption::new(self.transfer(named));
            (RuleAction::Transfer(named), option)
        });
        categories.chain(transfers).collect()
    }

    pub(super) fn places_to_move(
        &self,
        from: CategoryId,
    ) -> Vec<(Option<CategoryId>, SelectOption)> {
        let others = self.categories.iter().filter(|row| row.stored.id != from);
        let others = others.map(|row| {
            let category = &row.stored.category;
            let option = SelectOption::new(category.name.as_str().to_owned())
                .mark(Mark::Category(category.swatch));
            (Some(row.stored.id), option)
        });
        let nowhere = SelectOption::new("No category").mark(Mark::Uncategorised);
        std::iter::once((None, nowhere)).chain(others).collect()
    }

    pub(super) fn made(&self, on: Date) -> SharedString {
        if on == self.today {
            "Today".into()
        } else {
            date_label(on, NEVER_THIS_YEAR).into()
        }
    }
}

pub(super) fn takes_a_target(category: &CategoryRows) -> bool {
    category.stored.kind == CategoryKind::Spending || category.stored.target.is_some()
}

pub(super) fn what_a_kind_does(kind: CategoryKind, target: Option<MonthlyTarget>) -> SharedString {
    match (kind, target) {
        (CategoryKind::Spending, _) => {
            "Money out counts as spending. Money in is taken off it.".into()
        }
        (CategoryKind::Income, None) => {
            "Money in counts as what came in, and isn\u{2019}t taken off spending.".into()
        }
        (CategoryKind::Income, Some(target)) => format!(
            "Money in counts as what came in, and isn\u{2019}t taken off spending.\n\
             Its target of {} is kept, but only counts spending.",
            money::format(target.amount())
        )
        .into(),
    }
}

pub(super) fn changed(before: &[Item], after: &[Item]) -> Option<(Range<usize>, usize)> {
    let same = |pairs: &mut dyn Iterator<Item = (&Item, &Item)>| {
        pairs.take_while(|(before, after)| before == after).count()
    };
    let head = same(&mut before.iter().zip(after));
    let shorter = before.len().min(after.len());
    let tail = same(&mut before.iter().rev().zip(after.iter().rev())).min(shorter - head);
    let (old, new) = (head..before.len() - tail, after.len() - tail - head);
    (!old.is_empty() || new > 0).then_some((old, new))
}

pub(super) fn step<T: Copy + PartialEq>(rows: &[T], at: Option<T>, forward: bool) -> Option<T> {
    let index = at.and_then(|at| rows.iter().position(|row| *row == at));
    let next = match index {
        Some(index) if forward => (index + 1).min(rows.len() - 1),
        Some(index) => index.saturating_sub(1),
        None => 0,
    };
    rows.get(next).copied()
}

fn beside<T: Copy + PartialEq>(before: &[T], gone: T, after: &[T]) -> Option<T> {
    let index = before.iter().position(|row| *row == gone)?;
    after.get(index.min(after.len().checked_sub(1)?)).copied()
}

pub(super) fn number(count: usize) -> SharedString {
    if count == 0 {
        NONE.into()
    } else {
        grouped(count).into()
    }
}

fn grouped(count: usize) -> String {
    money::group(&count.to_string())
}

pub(super) fn counted(count: usize, one: &str) -> String {
    let plural = if count == 1 { "" } else { "s" };
    format!("{} {one}{plural}", grouped(count))
}

pub(super) fn currency_typed(text: &str) -> Option<(std::result::Result<Currency, String>, &str)> {
    let text = text.trim();
    for code in ["GBP", "EUR", "USD", "JPY"] {
        let currency = Currency::new(code).expect("an ISO 4217 currency");
        let sign = money::symbol(currency).unwrap_or(code);
        if let Some(rest) = text.strip_prefix(sign).or_else(|| text.strip_suffix(sign)) {
            return Some((Ok(currency), rest.trim()));
        }
    }
    let is_letter = |c: char| c.is_ascii_alphabetic();
    let after = text.trim_start_matches(is_letter);
    let before = text.trim_end_matches(is_letter);
    let (code, rest) = if after.len() < text.len() {
        (&text[..text.len() - after.len()], after)
    } else {
        (&text[before.len()..], before)
    };
    (!code.is_empty()).then(|| (form::read_currency(code), rest.trim()))
}

pub(super) fn read_target(
    text: &str,
    shown_in: Currency,
) -> std::result::Result<Option<MonthlyTarget>, SharedString> {
    if text.trim().is_empty() {
        return Ok(None);
    }
    let (currency, amount) = match currency_typed(text) {
        Some((currency, amount)) => (currency?, amount),
        None => (shown_in, text.trim()),
    };
    let amount = money::parse_amount(amount, currency).map_err(|error| error.to_string())?;
    MonthlyTarget::new(amount)
        .map(Some)
        .map_err(|_| "A target is more than zero. Clear the field to go without one.".into())
}

pub(super) fn what_deleting_does(
    counted_use: CategoryUse,
    has_target: bool,
    to: Option<&str>,
) -> SharedString {
    let CategoryUse {
        transactions,
        rules,
    } = counted_use;
    let listed = [(transactions, "transaction"), (rules, "rule")]
        .into_iter()
        .filter(|(count, _)| *count > 0)
        .map(|(count, one)| counted(count, one))
        .collect::<Vec<_>>()
        .join(" and ");
    let one = transactions + rules == 1;
    let said = match to {
        _ if listed.is_empty() && has_target => {
            "No transactions or rules use it. Its target is deleted.".to_owned()
        }
        _ if listed.is_empty() => "No transactions or rules use it.".to_owned(),
        Some(to) => {
            let target = if has_target {
                " Its target is deleted."
            } else {
                ""
            };
            let moves = if one { "moves" } else { "move" };
            format!("Its {listed} {moves} to {to}.{target}")
        }
        None => {
            let mut parts = Vec::new();
            if transactions > 0 {
                let become_ = if transactions == 1 {
                    "becomes"
                } else {
                    "become"
                };
                let transactions = counted(transactions, "transaction");
                parts.push(format!("Its {transactions} {become_} uncategorised"));
            }
            let mut goes = Vec::new();
            if rules > 0 {
                goes.push(counted(rules, "rule"));
            }
            if has_target {
                goes.push(if goes.is_empty() {
                    "target".to_owned()
                } else {
                    "its target".to_owned()
                });
            }
            if !goes.is_empty() {
                let are = if goes.len() == 1 && rules <= 1 {
                    "is"
                } else {
                    "are"
                };
                let its = if parts.is_empty() { "Its" } else { "its" };
                parts.push(format!("{its} {} {are} deleted", goes.join(" and ")));
            }
            format!("{}.", parts.join(", and "))
        }
    };
    format!("{said}\nIt can\u{2019}t be undone.").into()
}

fn what_deleting_a_rule_does(rule: &StoredRule, shape: &Shape) -> SharedString {
    let rows = match (rule.transactions, rule.rule.action) {
        (0, _) => "It has set no rows.".to_owned(),
        (1, RuleAction::Category(id)) => format!(
            "The row it set stays in {}, and another rule can still change it.",
            shape.category_name(id)
        ),
        (many, RuleAction::Category(id)) => format!(
            "The {} it set stay in {}, and other rules can still change them.",
            counted(many, "row"),
            shape.category_name(id)
        ),
        (1, RuleAction::Transfer(_)) => {
            "The row it marked stays a transfer, and another rule can still change it.".to_owned()
        }
        (many, RuleAction::Transfer(_)) => format!(
            "The {} it marked stay transfers, and other rules can still change them.",
            counted(many, "row")
        ),
    };
    format!(
        "{rows} New rows with this bank text won\u{2019}t be set by it.\n\
         You can undo this from Settings."
    )
    .into()
}

pub(super) fn what_editing_does(edit: &RuleEdit) -> SharedString {
    let matching = match edit.matching {
        0 => "No rows match.".to_owned(),
        1 => "1 row matches.".to_owned(),
        many => format!("{} match.", counted(many, "row")),
    };
    let moved = [
        (edit.to_other_rules, "to another rule"),
        (edit.to_uncategorised, "back to uncategorised"),
    ]
    .into_iter()
    .filter(|(count, _)| *count > 0)
    .collect::<Vec<_>>();
    let before = edit.set_before();
    let its = match (before, &moved[..]) {
        (0, _) => return matching.into(),
        (1, []) => "The row it set stays set by it.".to_owned(),
        (_, []) => format!("The {} it set stay set by it.", counted(before, "row")),
        (1, moved) => format!("The row it set goes {}.", moved[0].1),
        (_, moved) => {
            let moved = moved
                .iter()
                .map(|(count, to)| {
                    let go = if *count == 1 { "goes" } else { "go" };
                    format!("{} {go} {to}", grouped(*count))
                })
                .collect::<Vec<_>>()
                .join(" and ");
            format!("Of the {} it set, {moved}.", counted(before, "row"))
        }
    };
    format!("{matching} {its}").into()
}

pub(super) fn duplicate_name(error: &Error) -> Option<String> {
    match error {
        Error::DuplicateCategoryName { existing, .. } => Some(format!(
            "There\u{2019}s already a category called \u{201c}{existing}\u{201d}. \
                 Choose another name."
        )),
        _ => None,
    }
}

pub(super) fn stay_or_move<T: Copy + PartialEq>(
    at: Option<T>,
    before: &[T],
    after: &[T],
) -> Option<T> {
    let at = at?;
    if after.contains(&at) || !before.contains(&at) {
        Some(at)
    } else {
        beside(before, at, after)
    }
}

pub(super) fn delete_rule_question(rule: &StoredRule, shape: &Shape) -> Question {
    Question {
        title: format!(
            "Delete the rule for \u{201c}{}\u{201d}?",
            rule.rule.words.as_str()
        )
        .into(),
        body: what_deleting_a_rule_does(rule, shape),
    }
}

#[cfg(test)]
mod tests {
    use stacktite_core::Money;

    use super::*;

    fn currency(code: &str) -> Currency {
        Currency::new(code).unwrap()
    }

    fn target(minor: i64, code: &str) -> Option<MonthlyTarget> {
        Some(MonthlyTarget::new(Money::from_minor(minor, currency(code))).unwrap())
    }

    #[test]
    fn a_target_follows_its_currencys_decimal_places() {
        for (typed, shown_in, wanted) in [
            ("450", "GBP", target(45_000, "GBP")),
            (" 1,250.5 ", "GBP", target(125_050, "GBP")),
            ("30,000", "JPY", target(30_000, "JPY")),
            ("1.234", "KWD", target(1_234, "KWD")),
            ("", "GBP", None),
            ("  ", "KWD", None),
        ] {
            assert_eq!(
                read_target(typed, currency(shown_in)),
                Ok(wanted),
                "{typed}"
            );
        }
        for (typed, shown_in, said) in [
            ("30000.5", "JPY", "JPY has no decimal places"),
            ("1.2345", "KWD", "KWD has 3 decimal places"),
            ("4.505", "GBP", "GBP has 2 decimal places"),
            ("0", "GBP", "more than zero"),
            ("-5", "GBP", "more than zero"),
            ("lots", "GBP", "three-letter"),
            ("4 or 5", "GBP", "as a number"),
        ] {
            let refused = read_target(typed, currency(shown_in)).unwrap_err();
            assert!(refused.contains(said), "{typed}: {refused}");
        }
    }

    #[test]
    fn a_sign_or_a_code_changes_the_targets_currency() {
        for typed in ["JPY 30000", "jpy30,000", "30000 JPY", "\u{a5}30000"] {
            assert_eq!(
                read_target(typed, currency("GBP")),
                Ok(target(30_000, "JPY")),
                "{typed}"
            );
        }
        assert_eq!(
            read_target("KWD 1.5", currency("GBP")),
            Ok(target(1_500, "KWD"))
        );
        assert_eq!(
            read_target("\u{20ac}20", currency("GBP")),
            Ok(target(2_000, "EUR"))
        );
        let refused = read_target("XQZ 20", currency("GBP")).unwrap_err();
        assert!(refused.contains("XQZ"), "{refused}");
    }

    #[test]
    fn a_kind_says_what_it_does_to_the_figures_and_to_a_target() {
        let yen = target(30_000, "JPY");
        let spending = "Money out counts as spending. Money in is taken off it.";
        let income = "Money in counts as what came in, and isn\u{2019}t taken off spending.";
        assert_eq!(what_a_kind_does(CategoryKind::Spending, None), spending);
        assert_eq!(what_a_kind_does(CategoryKind::Spending, yen), spending);
        assert_eq!(what_a_kind_does(CategoryKind::Income, None), income);
        assert_eq!(
            what_a_kind_does(CategoryKind::Income, yen),
            format!("{income}\nIts target of \u{a5}30,000 is kept, but only counts spending.")
        );
    }

    #[test]
    fn deleting_a_category_says_what_becomes_of_what_uses_it() {
        let said = |transactions, rules, has_target, to| {
            let counted = CategoryUse {
                transactions,
                rules,
            };
            let said = what_deleting_does(counted, has_target, to);
            let (first, last) = said.split_once('\n').unwrap();
            assert_eq!(last, "It can\u{2019}t be undone.");
            first.to_owned()
        };
        for (use_and_target, nowhere, travel) in [
            (
                (1_214, 3, true),
                "Its 1,214 transactions become uncategorised, and its 3 rules and its target \
                 are deleted.",
                "Its 1,214 transactions and 3 rules move to Travel. Its target is deleted.",
            ),
            (
                (1, 1, false),
                "Its 1 transaction becomes uncategorised, and its 1 rule is deleted.",
                "Its 1 transaction and 1 rule move to Travel.",
            ),
            (
                (2, 0, false),
                "Its 2 transactions become uncategorised.",
                "Its 2 transactions move to Travel.",
            ),
            (
                (0, 1, false),
                "Its 1 rule is deleted.",
                "Its 1 rule moves to Travel.",
            ),
            (
                (2, 0, true),
                "Its 2 transactions become uncategorised, and its target is deleted.",
                "Its 2 transactions move to Travel. Its target is deleted.",
            ),
        ] {
            let (transactions, rules, has_target) = use_and_target;
            assert_eq!(said(transactions, rules, has_target, None), nowhere);
            assert_eq!(
                said(transactions, rules, has_target, Some("Travel")),
                travel
            );
        }
        assert_eq!(said(0, 0, false, None), "No transactions or rules use it.");
        assert_eq!(
            said(0, 0, true, None),
            "No transactions or rules use it. Its target is deleted."
        );
    }

    #[test]
    fn editing_a_rule_says_where_the_rows_it_set_go() {
        let said = |matching, kept, to_other_rules, to_uncategorised| {
            what_editing_does(&RuleEdit {
                matching,
                kept,
                to_other_rules,
                to_uncategorised,
                to_set: 0,
            })
            .to_string()
        };
        assert_eq!(said(0, 0, 0, 0), "No rows match.");
        assert_eq!(said(1, 0, 0, 0), "1 row matches.");
        assert_eq!(
            said(13, 8, 0, 0),
            "13 rows match. The 8 rows it set stay set by it."
        );
        assert_eq!(
            said(5, 5, 1, 2),
            "5 rows match. Of the 8 rows it set, 1 goes to another rule and 2 go back to \
             uncategorised."
        );
        assert_eq!(
            said(0, 0, 0, 1),
            "No rows match. The row it set goes back to uncategorised."
        );
    }

    #[test]
    fn only_the_rows_that_changed_are_replaced() {
        let rows = |ids: &[usize]| -> Vec<Item> {
            ids.iter()
                .map(|id| match id {
                    0 => Item::CategoriesHead,
                    1 => Item::NoCategories,
                    2 => Item::RulesHead,
                    _ => Item::NoRules,
                })
                .collect()
        };
        assert_eq!(changed(&rows(&[0, 1, 2]), &rows(&[0, 1, 2])), None);
        assert_eq!(changed(&rows(&[0, 1, 2]), &rows(&[0, 2])), Some((1..2, 0)));
        assert_eq!(changed(&rows(&[0, 2]), &rows(&[0, 1, 2])), Some((1..1, 1)));
        assert_eq!(
            changed(&rows(&[0, 1, 2]), &rows(&[0, 3, 2])),
            Some((1..2, 1))
        );
        assert_eq!(changed(&rows(&[]), &rows(&[0, 2])), Some((0..0, 2)));
        assert_eq!(changed(&rows(&[1, 1]), &rows(&[1])), Some((1..2, 0)));
    }

    #[test]
    fn the_focus_steps_within_the_rows_and_moves_beside_one_that_goes() {
        let rows = ['a', 'b', 'c'];
        assert_eq!(step(&rows, None, true), Some('a'));
        assert_eq!(step(&rows, Some('a'), true), Some('b'));
        assert_eq!(step(&rows, Some('c'), true), Some('c'));
        assert_eq!(step(&rows, Some('a'), false), Some('a'));
        assert_eq!(step::<char>(&[], None, true), None);

        assert_eq!(beside(&rows, 'b', &['a', 'c']), Some('c'));
        assert_eq!(beside(&rows, 'c', &['a', 'b']), Some('b'));
        assert_eq!(beside(&['a'], 'a', &[]), None);
    }
}
