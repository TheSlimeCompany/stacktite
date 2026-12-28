use super::{Look, Rule, RuleId, RuleSet, check_words_are_free, find_rule};
use crate::{Error, Ledger, Result, Revision};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RuleEdit {
    pub matching: usize,
    pub kept: usize,
    pub to_other_rules: usize,
    pub to_uncategorised: usize,
    pub to_set: usize,
}

impl RuleEdit {
    pub fn set_before(&self) -> usize {
        self.kept + self.to_other_rules + self.to_uncategorised
    }
}

impl Ledger {
    pub fn count_rule_edit(&self, id: RuleId, rule: &Rule) -> Result<(Revision, RuleEdit)> {
        self.read_with_revision(|conn| {
            find_rule(conn, id)?.ok_or(Error::UnknownRule(id))?;
            check_words_are_free(conn, &rule.words, Some(id))?;
            let look = Look::new(RuleSet::load(conn)?, id, rule);
            let mut edit = RuleEdit::default();
            for winner in look.rejudge(conn)?.into_values() {
                match winner {
                    Some((winner, _)) if winner == id => edit.kept += 1,
                    Some(_) => edit.to_other_rules += 1,
                    None => edit.to_uncategorised += 1,
                }
            }
            let everywhere = look.everywhere(conn)?.counts;
            edit.matching = everywhere.matching;
            edit.to_set = everywhere.to_set.saturating_sub(edit.kept);
            Ok(edit)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{MakeRule, import, into_category, into_transfer, named, paid};
    use super::*;
    use crate::SetBy;
    use crate::transfers::tests::create_account;

    fn counted(ledger: &Ledger, id: RuleId, rule: &Rule) -> RuleEdit {
        ledger.count_rule_edit(id, rule).unwrap().1
    }

    #[test]
    fn an_edit_is_counted_as_it_then_turns_out() {
        let ledger = Ledger::open_in_memory().unwrap();
        let everyday = create_account(&ledger, "Everyday", "GBP");
        import(
            &ledger,
            everyday,
            &["LANTERN COFFEE", "LANTERN BAR", "LANTERN", "RIVERSIDE BAR"],
        );
        let (id, _) = ledger
            .make_rule(&into_category(&ledger, "lantern", "Eating out"), true)
            .unwrap();
        let by_hand = paid(&ledger, "RIVERSIDE BAR").id;
        let other = Some(named(&ledger, "Other"));
        ledger.set_category(&[by_hand], other).unwrap();
        ledger
            .make_rule(&into_category(&ledger, "coffee", "Groceries"), false)
            .unwrap();
        import(&ledger, everyday, &["CROWN BAR"]);

        let same = into_category(&ledger, "LANTERN", "Bills");
        let expected = RuleEdit {
            matching: 3,
            kept: 3,
            ..RuleEdit::default()
        };
        assert_eq!(counted(&ledger, id, &same), expected);
        assert_eq!(expected.set_before(), 3);

        let bar = into_category(&ledger, "bar", "Eating out");
        let expected = RuleEdit {
            matching: 3,
            kept: 1,
            to_other_rules: 1,
            to_uncategorised: 1,
            to_set: 1,
        };
        assert_eq!(counted(&ledger, id, &bar), expected);

        ledger.edit_rule(id, &bar, true).unwrap();
        let ours = |payee: &str| paid(&ledger, payee).set_by == Some(SetBy::Rule(Some(id)));
        assert!(ours("LANTERN BAR") && ours("CROWN BAR"));
        assert!(!ours("RIVERSIDE BAR"));
        assert_eq!(paid(&ledger, "LANTERN").category, None);
        assert_eq!(
            paid(&ledger, "LANTERN COFFEE").category,
            Some(named(&ledger, "Groceries"))
        );
    }

    #[test]
    fn a_rule_that_is_gone_or_words_that_are_taken_are_refused_before_counting() {
        let ledger = Ledger::open_in_memory().unwrap();
        let (first, _) = ledger
            .make_rule(&into_category(&ledger, "lantern", "Bills"), false)
            .unwrap();
        ledger
            .make_rule(&into_transfer("savings", None), false)
            .unwrap();

        let err = ledger
            .count_rule_edit(first, &into_transfer("SAVINGS", None))
            .unwrap_err();
        assert!(matches!(err, Error::DuplicateRule { .. }), "{err:?}");

        ledger.delete_rule(first).unwrap();
        let err = ledger
            .count_rule_edit(first, &into_transfer("lantern", None))
            .unwrap_err();
        assert!(
            matches!(err, Error::UnknownRule(id) if id == first),
            "{err:?}"
        );
    }
}
