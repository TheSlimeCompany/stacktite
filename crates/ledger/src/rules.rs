mod edit;
mod offer;

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

use rusqlite::types::Type;
use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};
use stacktite_core::{Date, Statement};

use crate::accounts::find_account;
use crate::categories::category_name;
use crate::changes::{Besides, Marks, changing, find_marks, set_marks};
use crate::filter::fold;
use crate::transfers::{delete_transfer, insert_transfer, name_account};
use crate::{AccountId, CategoryId, Change, Error, Ledger, Result, Revision, TransactionId};

pub use edit::RuleEdit;
pub use offer::RuleToOffer;

pub const MAX_RULE_LENGTH: usize = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RuleId(pub(crate) i64);

impl std::fmt::Display for RuleId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

#[derive(Clone, Copy, Debug, thiserror::Error, PartialEq, Eq)]
pub enum RuleWordsError {
    #[error("a rule needs words to look for")]
    Empty,
    #[error(
        "the words are {length} characters long, and a rule can look for at most {}",
        MAX_RULE_LENGTH
    )]
    TooLong { length: usize },
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct RuleWords(String);

impl RuleWords {
    pub fn new(text: &str) -> std::result::Result<Self, RuleWordsError> {
        let words = single_spaced(text);
        if comparable(&words).is_empty() {
            return Err(RuleWordsError::Empty);
        }
        let length = words.chars().count();
        if length > MAX_RULE_LENGTH {
            return Err(RuleWordsError::TooLong { length });
        }
        Ok(RuleWords(words))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RuleAction {
    Category(CategoryId),
    Transfer(Option<AccountId>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rule {
    pub words: RuleWords,
    pub action: RuleAction,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredRule {
    pub id: RuleId,
    pub rule: Rule,
    pub made_on: Date,
    pub transactions: usize,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RuleMatches {
    pub matching: usize,
    pub to_set: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SetBy {
    Hand,
    Rule(Option<RuleId>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RuleRow {
    pub(crate) rule: Rule,
    made_at: String,
}

const NOT_MADE_YET: RuleId = RuleId(i64::MAX);

impl Ledger {
    pub fn list_rules(&self) -> Result<(Revision, Vec<StoredRule>)> {
        self.read_with_revision(|conn| {
            let mut statement = conn.prepare(
                "SELECT r.words, r.category_id, r.other_account_id, r.id,
                        date(r.made_at, 'localtime'),
                        (SELECT count(*) FROM transactions AS t WHERE t.rule_id = r.id)
                 FROM rules AS r
                 ORDER BY r.words_key",
            )?;
            let rows = statement.query_map([], |row| {
                let made_on: String = row.get(4)?;
                let transactions: i64 = row.get(5)?;
                Ok(StoredRule {
                    id: RuleId(row.get(3)?),
                    rule: rule(row)?,
                    made_on: Date::from_iso(&made_on).map_err(|e| {
                        rusqlite::Error::FromSqlConversionFailure(4, Type::Text, e.into())
                    })?,
                    transactions: usize::try_from(transactions).unwrap_or(usize::MAX),
                })
            })?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }

    pub fn count_rule_matches(
        &self,
        rule: &Rule,
        editing: Option<RuleId>,
    ) -> Result<(Revision, RuleMatches)> {
        self.read_with_revision(|conn| {
            let id = editing.unwrap_or(NOT_MADE_YET);
            let look = Look::new(RuleSet::load(conn)?, id, rule);
            Ok(look.everywhere(conn)?.counts)
        })
    }

    pub fn create_rule(
        &self,
        rule: &Rule,
        set_earlier: Option<RuleMatches>,
    ) -> Result<(RuleId, Change)> {
        let earlier = self.look_for_earlier(NOT_MADE_YET, rule, set_earlier.is_some())?;
        self.write(|tx| {
            check_action(tx, rule.action)?;
            check_words_are_free(tx, &rule.words, None)?;
            let others = RuleSet::load(tx)?;
            tx.execute(
                "INSERT INTO rules (words, words_key, category_id, other_account_id, made_at)
                 VALUES (?1, ?2, ?3, ?4, strftime('%Y-%m-%dT%H:%M:%SZ', 'now'))",
                params![
                    rule.words.as_str(),
                    comparable(rule.words.as_str()),
                    rule.action.category(),
                    rule.action.other_account()
                ],
            )?;
            let id = RuleId(tx.last_insert_rowid());
            let targets = match earlier {
                Some(earlier) => earlier.open_rows(tx, Look::new(others, id, rule))?,
                None => BTreeSet::new(),
            };
            if set_earlier.is_some_and(|promised| promised.to_set != targets.len()) {
                return Err(Error::RuleMatchesChanged);
            }
            let change = changing(tx, &targets, || {
                for &transaction in &targets {
                    apply(tx, transaction, Some((id, rule.action)))?;
                }
                Ok(Besides {
                    rule: Some((id, None)),
                    ..Besides::default()
                })
            })?;
            Ok((id, change))
        })
    }

    pub fn edit_rule(&self, id: RuleId, rule: &Rule, set_earlier: bool) -> Result<Change> {
        let earlier = self.look_for_earlier(id, rule, set_earlier)?;
        self.write(|tx| {
            let before = find_rule(tx, id)?.ok_or(Error::UnknownRule(id))?;
            check_action(tx, rule.action)?;
            check_words_are_free(tx, &rule.words, Some(id))?;
            let look = Look::new(RuleSet::load(tx)?, id, rule);
            update_rule(tx, id, rule)?;
            let mut targets = look.rejudge(tx)?;
            if let Some(earlier) = earlier {
                let open = earlier.open_rows(tx, look)?;
                targets.extend(open.into_iter().map(|row| (row, Some((id, rule.action)))));
            }
            changing(tx, &targets.keys().copied().collect(), || {
                for (&transaction, &target) in &targets {
                    apply(tx, transaction, target)?;
                }
                Ok(Besides {
                    rule: Some((id, Some(before))),
                    ..Besides::default()
                })
            })
        })
    }

    pub fn delete_rule(&self, id: RuleId) -> Result<Change> {
        self.write(|tx| {
            let before = find_rule(tx, id)?.ok_or(Error::UnknownRule(id))?;
            changing(tx, &transactions_set_by(tx, id)?, || {
                forget_rule(tx, id)?;
                Ok(Besides {
                    rule: Some((id, Some(before))),
                    ..Besides::default()
                })
            })
        })
    }

    fn look_for_earlier(
        &self,
        id: RuleId,
        rule: &Rule,
        set_earlier: bool,
    ) -> Result<Option<Earlier>> {
        if !set_earlier {
            return Ok(None);
        }
        self.read(|conn| {
            let look = Look::new(RuleSet::load(conn)?, id, rule);
            let found = look.everywhere(conn)?;
            Ok(Some(Earlier {
                others: look.others,
                won: found.won,
                last: found.last,
            }))
        })
    }
}

impl RuleAction {
    fn category(self) -> Option<i64> {
        match self {
            RuleAction::Category(category) => Some(category.0),
            RuleAction::Transfer(_) => None,
        }
    }

    fn other_account(self) -> Option<i64> {
        match self {
            RuleAction::Transfer(Some(account)) => Some(account.0),
            RuleAction::Transfer(None) | RuleAction::Category(_) => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Ranked {
    id: RuleId,
    key: String,
    length: usize,
    action: RuleAction,
}

impl Ranked {
    fn new(id: RuleId, rule: &Rule) -> Self {
        let key = comparable(rule.words.as_str());
        Ranked {
            id,
            length: key.chars().count(),
            key,
            action: rule.action,
        }
    }

    fn matches(&self, account: Option<AccountId>, bank_text: &str) -> bool {
        let names_its_own_account =
            account.is_some() && self.action == RuleAction::Transfer(account);
        !names_its_own_account && bank_text.contains(&self.key)
    }

    fn beats(&self, other: &Ranked) -> bool {
        (self.length, self.id) > (other.length, other.id)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RuleSet(Vec<Ranked>);

pub(crate) type Winner = Option<(RuleId, RuleAction)>;

impl RuleSet {
    pub(crate) fn load(conn: &Connection) -> Result<Self> {
        let mut statement =
            conn.prepare_cached("SELECT words, category_id, other_account_id, id FROM rules")?;
        let rows =
            statement.query_map([], |row| Ok(Ranked::new(RuleId(row.get(3)?), &rule(row)?)))?;
        let mut rules = rows.collect::<rusqlite::Result<Vec<_>>>()?;
        rules.sort_by_key(|rule| Reverse((rule.length, rule.id)));
        Ok(RuleSet(rules))
    }

    pub(crate) fn winners(&self, account: Option<AccountId>, statement: &Statement) -> Vec<Winner> {
        if self.0.is_empty() {
            return vec![None; statement.lines().len()];
        }
        statement
            .lines()
            .iter()
            .map(|line| self.winner(account, &comparable(&line.payee)))
            .collect()
    }

    pub(crate) fn still_sets(
        &self,
        conn: &Connection,
        id: RuleId,
        transaction: TransactionId,
        action: Option<RuleAction>,
    ) -> Result<bool> {
        let Some(rule) = self.0.iter().find(|rule| rule.id == id) else {
            return Ok(false);
        };
        if action != Some(rule.action) {
            return Ok(false);
        }
        let mut statement =
            conn.prepare_cached("SELECT account_id, payee FROM transactions WHERE id = ?1")?;
        Ok(statement.query_row([transaction.0], |row| {
            Ok(rule.matches(Some(AccountId(row.get(0)?)), &bank_text(row, 1)?))
        })?)
    }

    fn winner(&self, account: Option<AccountId>, bank_text: &str) -> Winner {
        self.0
            .iter()
            .find(|rule| rule.matches(account, bank_text))
            .map(|rule| (rule.id, rule.action))
    }
}

struct Look {
    others: RuleSet,
    rule: Ranked,
}

struct Found {
    counts: RuleMatches,
    same_text: usize,
    won: Vec<TransactionId>,
    last: i64,
}

impl Look {
    fn new(mut others: RuleSet, id: RuleId, rule: &Rule) -> Self {
        others.0.retain(|other| other.id != id);
        Look {
            others,
            rule: Ranked::new(id, rule),
        }
    }

    fn wins(&self, account: AccountId, bank_text: &str) -> bool {
        self.rule.matches(Some(account), bank_text)
            && !self
                .others
                .0
                .iter()
                .take_while(|other| other.beats(&self.rule))
                .any(|other| other.matches(Some(account), bank_text))
    }

    fn everywhere(&self, conn: &Connection) -> Result<Found> {
        self.after(conn, 0)
    }

    fn after(&self, conn: &Connection, id: i64) -> Result<Found> {
        let mut statement = conn.prepare_cached(
            "SELECT id, account_id, payee, set_by IS 'hand' FROM transactions
             WHERE id > ?1
             ORDER BY id",
        )?;
        let mut rows = statement.query([id])?;
        let mut found = Found {
            counts: RuleMatches::default(),
            same_text: 0,
            won: Vec::new(),
            last: id,
        };
        while let Some(row) = rows.next()? {
            found.last = row.get(0)?;
            let account = AccountId(row.get(1)?);
            let bank_text = bank_text(row, 2)?;
            if !self.rule.matches(Some(account), &bank_text) {
                continue;
            }
            found.counts.matching += 1;
            found.same_text += usize::from(bank_text == self.rule.key);
            if self.wins(account, &bank_text) {
                found.won.push(TransactionId(found.last));
                let by_hand: bool = row.get(3)?;
                found.counts.to_set += usize::from(!by_hand);
            }
        }
        Ok(found)
    }

    fn rejudge(&self, conn: &Connection) -> Result<BTreeMap<TransactionId, Winner>> {
        let mut statement =
            conn.prepare("SELECT id, account_id, payee FROM transactions WHERE rule_id = ?1")?;
        let mut rows = statement.query([self.rule.id.0])?;
        let mut judged = BTreeMap::new();
        while let Some(row) = rows.next()? {
            let account = AccountId(row.get(1)?);
            let bank_text = bank_text(row, 2)?;
            let winner = if self.wins(account, &bank_text) {
                Some((self.rule.id, self.rule.action))
            } else {
                self.others.winner(Some(account), &bank_text)
            };
            judged.insert(TransactionId(row.get(0)?), winner);
        }
        Ok(judged)
    }
}

struct Earlier {
    others: RuleSet,
    won: Vec<TransactionId>,
    last: i64,
}

impl Earlier {
    fn open_rows(self, tx: &Transaction<'_>, now: Look) -> Result<BTreeSet<TransactionId>> {
        let won = if now.others == self.others {
            let mut won = self.won;
            won.extend(now.after(tx, self.last)?.won);
            won
        } else {
            now.everywhere(tx)?.won
        };
        let mut open = BTreeSet::new();
        for transaction in won {
            if let Some(marks) = find_marks(tx, transaction)?
                && marks.by != Some(SetBy::Hand)
            {
                open.insert(transaction);
            }
        }
        Ok(open)
    }
}

pub(crate) fn apply(
    tx: &Transaction<'_>,
    transaction: TransactionId,
    winner: Winner,
) -> Result<()> {
    let now = find_marks(tx, transaction)?.ok_or(Error::UnknownTransaction(transaction))?;
    let by = winner.map(|(rule, _)| SetBy::Rule(Some(rule)));
    let action = winner.map(|(_, action)| action);
    if let Some(RuleAction::Transfer(named)) = action {
        let transfer = match now.transfer {
            Some(transfer) => {
                name_account(tx, transfer, named)?;
                transfer
            }
            None => insert_transfer(tx, named)?,
        };
        let marks = Marks {
            category: None,
            transfer: Some(transfer),
            by,
        };
        return set_marks(tx, transaction, marks);
    }
    let category = match action {
        Some(RuleAction::Category(category)) => Some(category),
        _ => None,
    };
    let marks = Marks {
        category,
        transfer: None,
        by,
    };
    set_marks(tx, transaction, marks)?;
    match now.transfer {
        Some(transfer) => delete_transfer(tx, transfer),
        None => Ok(()),
    }
}

fn check_action(conn: &Connection, action: RuleAction) -> Result<()> {
    match action {
        RuleAction::Category(category) => category_name(conn, category).map(drop),
        RuleAction::Transfer(Some(account)) => find_account(conn, account).map(drop),
        RuleAction::Transfer(None) => Ok(()),
    }
}

fn check_words_are_free(
    conn: &Connection,
    words: &RuleWords,
    editing: Option<RuleId>,
) -> Result<()> {
    if words_are_taken(conn, words, editing)? {
        return Err(Error::DuplicateRule {
            words: words.as_str().to_owned(),
        });
    }
    Ok(())
}

fn words_are_taken(conn: &Connection, words: &RuleWords, besides: Option<RuleId>) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM rules WHERE words_key = ?1 AND id IS NOT ?2)",
        params![comparable(words.as_str()), besides.map(|id| id.0)],
        |row| row.get(0),
    )?)
}

pub(crate) fn find_rule(conn: &Connection, id: RuleId) -> Result<Option<RuleRow>> {
    Ok(conn
        .query_row(
            "SELECT words, category_id, other_account_id, made_at FROM rules WHERE id = ?1",
            [id.0],
            |row| {
                Ok(RuleRow {
                    rule: rule(row)?,
                    made_at: row.get(3)?,
                })
            },
        )
        .optional()?)
}

pub(crate) fn can_come_back(conn: &Connection, id: RuleId, row: &RuleRow) -> Result<bool> {
    match check_action(conn, row.rule.action) {
        Ok(()) => Ok(!words_are_taken(conn, &row.rule.words, Some(id))?),
        Err(Error::UnknownCategory(_) | Error::UnknownAccount(_)) => Ok(false),
        Err(error) => Err(error),
    }
}

pub(crate) fn bring_back(tx: &Transaction<'_>, id: RuleId, row: &RuleRow) -> Result<()> {
    tx.execute(
        "INSERT INTO rules (id, words, words_key, category_id, other_account_id, made_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            id.0,
            row.rule.words.as_str(),
            comparable(row.rule.words.as_str()),
            row.rule.action.category(),
            row.rule.action.other_account(),
            row.made_at
        ],
    )?;
    Ok(())
}

pub(crate) fn update_rule(tx: &Transaction<'_>, id: RuleId, rule: &Rule) -> Result<()> {
    tx.execute(
        "UPDATE rules SET words = ?2, words_key = ?3, category_id = ?4, other_account_id = ?5
         WHERE id = ?1",
        params![
            id.0,
            rule.words.as_str(),
            comparable(rule.words.as_str()),
            rule.action.category(),
            rule.action.other_account()
        ],
    )?;
    Ok(())
}

pub(crate) fn forget_rule(tx: &Transaction<'_>, id: RuleId) -> Result<()> {
    tx.execute(
        "UPDATE transactions SET rule_id = NULL WHERE rule_id = ?1",
        [id.0],
    )?;
    tx.execute("DELETE FROM rules WHERE id = ?1", [id.0])?;
    Ok(())
}

pub(crate) fn transactions_set_by(
    conn: &Connection,
    rule: RuleId,
) -> Result<BTreeSet<TransactionId>> {
    let mut statement = conn.prepare("SELECT id FROM transactions WHERE rule_id = ?1")?;
    let rows = statement.query_map([rule.0], |row| Ok(TransactionId(row.get(0)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub(crate) fn set_by(row: &Row<'_>, by: usize, rule: usize) -> rusqlite::Result<Option<SetBy>> {
    let by_text: Option<String> = row.get(by)?;
    match by_text.as_deref() {
        None => Ok(None),
        Some("hand") => Ok(Some(SetBy::Hand)),
        Some("rule") => {
            let rule: Option<i64> = row.get(rule)?;
            Ok(Some(SetBy::Rule(rule.map(RuleId))))
        }
        Some(other) => Err(rusqlite::Error::FromSqlConversionFailure(
            by,
            Type::Text,
            format!("{other:?} doesn't say who set a transaction").into(),
        )),
    }
}

impl SetBy {
    pub(crate) fn code(self) -> &'static str {
        match self {
            SetBy::Hand => "hand",
            SetBy::Rule(_) => "rule",
        }
    }

    pub(crate) fn rule(self) -> Option<RuleId> {
        match self {
            SetBy::Rule(rule) => rule,
            SetBy::Hand => None,
        }
    }
}

fn rule(row: &Row<'_>) -> rusqlite::Result<Rule> {
    let words: String = row.get(0)?;
    let words = RuleWords::new(&words)
        .map_err(|e| rusqlite::Error::FromSqlConversionFailure(0, Type::Text, e.into()))?;
    let action = match row.get(1)? {
        Some(category) => RuleAction::Category(CategoryId(category)),
        None => RuleAction::Transfer(row.get::<_, Option<i64>>(2)?.map(AccountId)),
    };
    Ok(Rule { words, action })
}

fn bank_text(row: &Row<'_>, column: usize) -> rusqlite::Result<String> {
    let payee = row
        .get_ref(column)?
        .as_str()
        .map_err(|e| rusqlite::Error::FromSqlConversionFailure(column, Type::Text, e.into()))?;
    Ok(comparable(payee))
}

pub(crate) fn comparable(text: &str) -> String {
    single_spaced(&fold(text))
}

fn single_spaced(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
pub(crate) mod tests;
