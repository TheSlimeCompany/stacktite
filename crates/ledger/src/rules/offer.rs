use std::collections::BTreeSet;

use rusqlite::{Connection, OptionalExtension};

use super::{Look, NOT_MADE_YET, RuleSet, bank_text, set_by, words_are_taken};
use crate::{
    AccountId, CategoryId, Ledger, Result, Revision, Rule, RuleAction, RuleMatches, RuleWords,
    SetBy, TransactionId,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuleToOffer {
    pub words: RuleWords,
    pub category: CategoryId,
    pub others: usize,
    pub matches: RuleMatches,
}

impl RuleToOffer {
    pub fn rule(&self) -> Rule {
        Rule {
            words: self.words.clone(),
            action: RuleAction::Category(self.category),
        }
    }
}

struct SetRow {
    account: AccountId,
    payee: String,
    bank_text: String,
    category: CategoryId,
}

impl Ledger {
    pub fn rule_to_offer(
        &self,
        just_set: &[TransactionId],
    ) -> Result<(Revision, Option<RuleToOffer>)> {
        let just_set: BTreeSet<_> = just_set.iter().copied().collect();
        self.read_with_revision(|conn| {
            let mut rows = Vec::with_capacity(just_set.len());
            for &transaction in &just_set {
                match set_by_hand(conn, transaction)? {
                    Some(row) => rows.push(row),
                    None => return Ok(None),
                }
            }
            offer(conn, &rows)
        })
    }
}

fn offer(conn: &Connection, rows: &[SetRow]) -> Result<Option<RuleToOffer>> {
    let Some(first) = rows.first() else {
        return Ok(None);
    };
    let alike = |row: &SetRow| row.bank_text == first.bank_text && row.category == first.category;
    let Some(words) = RuleWords::new(&first.payee)
        .ok()
        .filter(|_| rows.iter().all(alike))
    else {
        return Ok(None);
    };
    let rules = RuleSet::load(conn)?;
    let covered = rows
        .iter()
        .any(|row| rules.winner(Some(row.account), &row.bank_text).is_some());
    if covered || words_are_taken(conn, &words, None)? {
        return Ok(None);
    }
    let rule = Rule {
        words,
        action: RuleAction::Category(first.category),
    };
    let found = Look::new(rules, NOT_MADE_YET, &rule).everywhere(conn)?;
    Ok((found.same_text > 1).then(|| RuleToOffer {
        words: rule.words,
        category: first.category,
        others: found.counts.matching - rows.len(),
        matches: found.counts,
    }))
}

fn set_by_hand(conn: &Connection, transaction: TransactionId) -> Result<Option<SetRow>> {
    let mut statement = conn.prepare_cached(
        "SELECT account_id, payee, category_id, set_by, rule_id FROM transactions WHERE id = ?1",
    )?;
    let row = statement
        .query_row([transaction.0], |row| {
            let category = row.get::<_, Option<i64>>(2)?.map(CategoryId);
            let by_hand = set_by(row, 3, 4)? == Some(SetBy::Hand);
            Ok(match category.filter(|_| by_hand) {
                Some(category) => Some(SetRow {
                    account: AccountId(row.get(0)?),
                    payee: row.get(1)?,
                    bank_text: bank_text(row, 1)?,
                    category,
                }),
                None => None,
            })
        })
        .optional()?;
    Ok(row.flatten())
}

#[cfg(test)]
mod tests {
    use super::super::tests::{MakeRule, import, into_category, into_transfer, named, paid, rows};
    use super::*;
    use crate::transfers::tests::create_account;

    fn offered(ledger: &Ledger, set: &[TransactionId]) -> Option<(String, usize, usize)> {
        let (_, offer) = ledger.rule_to_offer(set).unwrap();
        offer.map(|offer| {
            let words = offer.words.as_str().to_owned();
            (words, offer.others, offer.matches.to_set)
        })
    }

    fn imported(payees: &[&str]) -> (Ledger, AccountId) {
        let ledger = Ledger::open_in_memory().unwrap();
        let everyday = create_account(&ledger, "Everyday", "GBP");
        import(&ledger, everyday, payees);
        (ledger, everyday)
    }

    fn set(ledger: &Ledger, payee: &str, category: &str) -> TransactionId {
        let id = paid(ledger, payee).id;
        let category = named(ledger, category);
        ledger.set_category(&[id], Some(category)).unwrap();
        id
    }

    fn ids(ledger: &Ledger, payee: &str) -> Vec<TransactionId> {
        rows(ledger)
            .into_iter()
            .filter(|row| row.transaction.payee == payee)
            .map(|row| row.id)
            .collect()
    }

    #[test]
    fn a_rule_is_offered_for_the_whole_bank_text_when_another_row_has_it() {
        let (ledger, _) = imported(&[
            "LANTERN  COFFEE",
            "lantern coffee",
            "LANTERN COFFEE 0412",
            "LANTERN BAR",
        ]);
        let id = set(&ledger, "LANTERN  COFFEE", "Eating out");
        let (_, offer) = ledger.rule_to_offer(&[id]).unwrap();
        let offer = offer.unwrap();
        assert_eq!(
            offer.rule(),
            into_category(&ledger, "LANTERN COFFEE", "Eating out")
        );
        assert_eq!((offer.others, offer.matches.matching), (2, 3));

        let (_, change) = ledger
            .create_rule(&offer.rule(), Some(offer.matches))
            .unwrap();

        assert_eq!(change.transactions().count(), offer.matches.to_set);
        assert_eq!(offered(&ledger, &[id]), None);
        ledger.undo_change(&change).unwrap();
        assert_eq!(ledger.rule_to_offer(&[id]).unwrap().1, Some(offer));
    }

    #[test]
    fn nothing_is_offered_without_another_row_of_the_same_text() {
        let (ledger, _) = imported(&["LANTERN", "LANTERN COFFEE", "", " "]);
        let alone = set(&ledger, "LANTERN", "Eating out");
        assert_eq!(offered(&ledger, &[alone]), None);
        let blank = set(&ledger, "", "Eating out");
        assert_eq!(offered(&ledger, &[blank]), None);
        assert_eq!(offered(&ledger, &[]), None);
    }

    #[test]
    fn nothing_is_offered_for_a_row_the_user_did_not_put_in_a_category() {
        let (ledger, everyday) = imported(&["SAVINGS", "SAVINGS"]);
        let both = ids(&ledger, "SAVINGS");
        assert_eq!(offered(&ledger, &both[..1]), None);
        ledger.mark_transfers(&both[..1], None).unwrap();
        assert_eq!(offered(&ledger, &both[..1]), None);
        ledger.unmark_transfers(&both[..1]).unwrap();
        assert_eq!(offered(&ledger, &both[..1]), None);
        let id = set(&ledger, "SAVINGS", "Other");
        assert!(offered(&ledger, &[id]).is_some());
        ledger.set_category(&[id], None).unwrap();
        assert_eq!(offered(&ledger, &[id]), None);

        let id = set(&ledger, "SAVINGS", "Other");
        let (_, imports) = ledger.list_imports(everyday).unwrap();
        let import = &imports.imports[0];
        ledger.undo_import(import.id, &import.undo).unwrap();
        assert_eq!(offered(&ledger, &[id]), None);
    }

    #[test]
    fn nothing_is_offered_for_text_a_rule_already_covers() {
        let (ledger, everyday) = imported(&["TO SAVINGS", "TO SAVINGS"]);
        let id = set(&ledger, "TO SAVINGS", "Other");
        let (shorter, _) = ledger
            .make_rule(&into_category(&ledger, "savings", "Bills"), false)
            .unwrap();
        assert_eq!(offered(&ledger, &[id]), None);
        ledger.delete_rule(shorter).unwrap();
        assert!(offered(&ledger, &[id]).is_some());
        ledger
            .make_rule(&into_transfer("to savings", Some(everyday)), false)
            .unwrap();
        assert_eq!(offered(&ledger, &[id]), None);
    }

    #[test]
    fn rows_set_together_are_offered_one_rule_only_when_they_share_their_text() {
        let (ledger, _) = imported(&["LANTERN", "LANTERN", "LANTERN", "RIVERSIDE", "RIVERSIDE"]);
        let eating_out = Some(named(&ledger, "Eating out"));
        let lantern = ids(&ledger, "LANTERN");
        let mut mixed = lantern.clone();
        mixed.extend(ids(&ledger, "RIVERSIDE"));
        ledger.set_category(&mixed, eating_out).unwrap();
        assert_eq!(offered(&ledger, &mixed), None);
        let words = "LANTERN".to_owned();
        assert_eq!(offered(&ledger, &lantern[..2]), Some((words.clone(), 1, 0)));
        assert_eq!(offered(&ledger, &lantern), Some((words, 0, 0)));
    }

    #[test]
    fn rows_the_rule_would_not_set_are_counted_apart() {
        let (ledger, _) = imported(&["LANTERN", "LANTERN", "LANTERN", "LANTERN BAR"]);
        let lantern = ids(&ledger, "LANTERN");
        let (eating_out, bills) = (named(&ledger, "Eating out"), named(&ledger, "Bills"));
        ledger.set_category(&lantern[1..2], Some(bills)).unwrap();
        ledger
            .set_category(&lantern[..1], Some(eating_out))
            .unwrap();
        ledger
            .make_rule(&into_category(&ledger, "lantern bar", "Other"), true)
            .unwrap();
        let words = "LANTERN".to_owned();
        assert_eq!(offered(&ledger, &lantern[..1]), Some((words, 3, 1)));
    }
}
