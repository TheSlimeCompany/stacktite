use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

use stacktite_core::{Date, Fingerprint, Money, Statement, StatementAccount, StatementLine};

use super::tests::{assert_every_transfer_is_sound, create_account};
use super::*;
use crate::CategoryId;
use crate::{ImportId, ImportTarget};

const AMOUNTS: [i64; 7] = [-100, 100, -100, 100, -250, 250, 0];

const OPERATIONS: [&str; 13] = [
    "mark",
    "mark",
    "categorise",
    "link",
    "link",
    "unmark",
    "accept",
    "accept",
    "dismiss",
    "restore",
    "undo a change",
    "import",
    "undo an import",
];

struct Random(u64);

impl Random {
    fn below(&mut self, bound: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        usize::try_from(self.0 >> 33).unwrap() % bound
    }

    fn pick<T: Copy>(&mut self, from: &[T]) -> Option<T> {
        (!from.is_empty()).then(|| from[self.below(from.len())])
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ModelRow {
    account: AccountId,
    import: ImportId,
    day: i64,
    minor: i64,
    category: Option<CategoryId>,
    transfer: Option<TransferId>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Model {
    currencies: BTreeMap<AccountId, String>,
    rows: BTreeMap<TransactionId, ModelRow>,
    named: BTreeMap<TransferId, Option<AccountId>>,
    dismissed: BTreeSet<(TransactionId, TransactionId)>,
    newest_transfer: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct View {
    category: Option<CategoryId>,
    transfer: Option<TransferId>,
    named: Option<AccountId>,
    sides: Vec<TransactionId>,
}

struct Done {
    change: Change,
    before: Vec<(TransactionId, View)>,
    after: Vec<(TransactionId, View)>,
    dismissed: Option<(TransactionId, TransactionId)>,
}

impl Model {
    fn read(ledger: &Ledger) -> Self {
        ledger
            .read(|conn| {
                let mut model = Model {
                    newest_transfer: conn
                        .query_row(
                            "SELECT seq FROM sqlite_sequence WHERE name = 'transfers'",
                            [],
                            |row| row.get(0),
                        )
                        .optional()?
                        .unwrap_or(0),
                    ..Model::default()
                };
                let mut accounts = conn.prepare("SELECT id, currency FROM accounts")?;
                let mut found = accounts.query([])?;
                while let Some(row) = found.next()? {
                    model.currencies.insert(AccountId(row.get(0)?), row.get(1)?);
                }
                let mut transactions = conn.prepare(
                    "SELECT id, account_id, import_id, CAST(julianday(posted) AS INTEGER),
                            amount_minor, category_id, transfer_id
                     FROM transactions",
                )?;
                let mut found = transactions.query([])?;
                while let Some(row) = found.next()? {
                    let stored = ModelRow {
                        account: AccountId(row.get(1)?),
                        import: ImportId(row.get(2)?),
                        day: row.get(3)?,
                        minor: row.get(4)?,
                        category: row.get::<_, Option<i64>>(5)?.map(CategoryId),
                        transfer: row.get::<_, Option<i64>>(6)?.map(TransferId),
                    };
                    model.rows.insert(TransactionId(row.get(0)?), stored);
                }
                let mut transfers = conn.prepare("SELECT id, other_account_id FROM transfers")?;
                let mut found = transfers.query([])?;
                while let Some(row) = found.next()? {
                    let named = row.get::<_, Option<i64>>(1)?.map(AccountId);
                    model.named.insert(TransferId(row.get(0)?), named);
                }
                let mut dismissed =
                    conn.prepare("SELECT money_out_id, money_in_id FROM dismissed_transfers")?;
                let mut found = dismissed.query([])?;
                while let Some(row) = found.next()? {
                    let pair = (TransactionId(row.get(0)?), TransactionId(row.get(1)?));
                    model.dismissed.insert(pair);
                }
                Ok(model)
            })
            .unwrap()
    }

    fn sides(&self, transfer: TransferId) -> Vec<TransactionId> {
        self.rows
            .iter()
            .filter(|(_, row)| row.transfer == Some(transfer))
            .map(|(id, _)| *id)
            .collect()
    }

    fn is_linked(&self, id: TransactionId) -> bool {
        self.rows[&id]
            .transfer
            .is_some_and(|transfer| self.sides(transfer).len() == 2)
    }

    fn view(&self, id: TransactionId) -> Option<View> {
        let row = self.rows.get(&id)?;
        Some(View {
            category: row.category,
            transfer: row.transfer,
            named: row.transfer.and_then(|transfer| self.named[&transfer]),
            sides: row
                .transfer
                .map(|transfer| self.sides(transfer))
                .unwrap_or_default(),
        })
    }

    fn views(&self, ids: &[TransactionId]) -> Vec<(TransactionId, View)> {
        ids.iter().map(|&id| (id, self.view(id).unwrap())).collect()
    }

    fn new_transfer(&mut self, named: Option<AccountId>) -> TransferId {
        self.newest_transfer += 1;
        let id = TransferId(self.newest_transfer);
        self.named.insert(id, named);
        id
    }

    fn set(
        &mut self,
        id: TransactionId,
        category: Option<CategoryId>,
        transfer: Option<TransferId>,
    ) {
        let row = self.rows.get_mut(&id).unwrap();
        (row.category, row.transfer) = (category, transfer);
    }

    fn mark(&mut self, id: TransactionId, named: Option<AccountId>) -> bool {
        if self.is_linked(id) || named == Some(self.rows[&id].account) {
            return false;
        }
        match self.rows[&id].transfer {
            Some(transfer) => {
                self.named.insert(transfer, named);
            }
            None => {
                let transfer = self.new_transfer(named);
                self.set(id, None, Some(transfer));
            }
        }
        true
    }

    fn link(&mut self, one: TransactionId, other: TransactionId) -> bool {
        let (a, b) = (&self.rows[&one], &self.rows[&other]);
        let opposite = (a.minor < 0 && b.minor > 0) || (a.minor > 0 && b.minor < 0);
        if a.account == b.account || !opposite || self.is_linked(one) || self.is_linked(other) {
            return false;
        }
        let kept = match (a.transfer, b.transfer) {
            (Some(a), Some(b)) => {
                self.named.remove(&a.max(b));
                a.min(b)
            }
            (Some(only), None) | (None, Some(only)) => only,
            (None, None) => self.new_transfer(None),
        };
        self.named.insert(kept, None);
        self.set(one, None, Some(kept));
        self.set(other, None, Some(kept));
        true
    }

    fn unmark(&mut self, id: TransactionId) -> bool {
        let Some(transfer) = self.rows[&id].transfer else {
            return false;
        };
        let sides = self.sides(transfer);
        for &side in &sides {
            self.set(side, None, None);
        }
        self.named.remove(&transfer);
        if let [one, other] = sides[..] {
            self.dismissed.insert(if self.rows[&one].minor < 0 {
                (one, other)
            } else {
                (other, one)
            });
        }
        true
    }

    fn days_apart_if_likely(&self, out: TransactionId, into: TransactionId) -> Option<u64> {
        let (a, b) = (&self.rows[&out], &self.rows[&into]);
        let may_join = |side: &ModelRow, other: &ModelRow| {
            side.transfer.is_none_or(|transfer| {
                self.named[&transfer].is_none_or(|named| named == other.account)
            })
        };
        let days = a.day.abs_diff(b.day);
        (a.minor < 0
            && i128::from(a.minor) + i128::from(b.minor) == 0
            && a.account != b.account
            && self.currencies[&a.account] == self.currencies[&b.account]
            && days <= 4
            && !self.is_linked(out)
            && !self.is_linked(into)
            && may_join(a, b)
            && may_join(b, a)
            && !self.dismissed.contains(&(out, into)))
        .then_some(days)
    }

    fn suggested(&self) -> Vec<(TransactionId, TransactionId)> {
        let mut likely = Vec::new();
        for &out in self.rows.keys() {
            for &into in self.rows.keys() {
                if let Some(days) = self.days_apart_if_likely(out, into) {
                    likely.push((days, self.rows[&out].day, out, into));
                }
            }
        }
        let mut chosen: Vec<(TransactionId, TransactionId)> = Vec::new();
        while let Some(&(_, _, out, into)) = likely.iter().min() {
            chosen.push((out, into));
            likely.retain(|&(_, _, a, b)| a != out && b != into);
        }
        chosen.sort_by_key(|&(out, into)| {
            Reverse((self.rows[&out].day.max(self.rows[&into].day), out))
        });
        chosen
    }

    fn effect_of_losing(&self, going: impl Fn(&ModelRow) -> bool) -> (usize, usize) {
        let marked: Vec<_> = self
            .rows
            .iter()
            .filter(|(_, row)| going(row) && row.transfer.is_some())
            .collect();
        let linked = marked.iter().filter(|(id, _)| self.is_linked(**id));
        (marked.len(), linked.count())
    }

    fn lose(&mut self, going: impl Fn(&ModelRow) -> bool, now_named: Option<AccountId>) {
        let gone: Vec<TransactionId> = self
            .rows
            .iter()
            .filter(|(_, row)| going(row))
            .map(|(id, _)| *id)
            .collect();
        for id in &gone {
            if let Some(transfer) = self.rows.remove(id).unwrap().transfer {
                if self.sides(transfer).is_empty() {
                    self.named.remove(&transfer);
                } else {
                    self.named.insert(transfer, now_named);
                }
            }
        }
        self.dismissed
            .retain(|(out, into)| !gone.contains(out) && !gone.contains(into));
    }

    fn can_undo(&self, ledger: &Ledger, done: &Done) -> bool {
        let categories = ledger.list_categories().unwrap().1;
        done.after
            .iter()
            .all(|(id, after)| self.view(*id).as_ref() == Some(after))
            && done.before.iter().all(|(_, before)| {
                before
                    .category
                    .is_none_or(|id| categories.iter().any(|category| category.id == id))
                    && before
                        .named
                        .is_none_or(|id| self.currencies.contains_key(&id))
            })
            && done
                .dismissed
                .is_none_or(|pair| self.dismissed.contains(&pair))
    }

    fn undo(&mut self, done: &Done) {
        for (id, after) in &done.after {
            self.set(*id, None, None);
            if let Some(transfer) = after.transfer
                && !done
                    .before
                    .iter()
                    .any(|(_, before)| before.transfer == Some(transfer))
            {
                self.named.remove(&transfer);
            }
        }
        let mut before: Vec<_> = done.before.iter().collect();
        before.sort_by_key(|(_, view)| view.transfer);
        let mut under = BTreeMap::new();
        for (id, view) in before {
            let transfer = view.transfer.map(|was| {
                *under.entry(was).or_insert_with(|| {
                    let Some(named) = self.named.get_mut(&was) else {
                        return self.new_transfer(view.named);
                    };
                    *named = view.named;
                    was
                })
            });
            self.set(*id, view.category, transfer);
        }
        if let Some(pair) = done.dismissed {
            self.dismissed.remove(&pair);
        }
    }
}

fn import(ledger: &Ledger, random: &mut Random, account: AccountId, imported: &mut usize) {
    let currency = ledger
        .account_details(account)
        .unwrap()
        .1
        .account
        .currency();
    let mut lines = Vec::new();
    let mut prints = Vec::new();
    for _ in 0..1 + random.below(4) {
        *imported += 1;
        let minor = if random.below(40) == 0 {
            i64::MIN
        } else {
            AMOUNTS[random.below(AMOUNTS.len())]
        };
        let day = u8::try_from(1 + random.below(12)).unwrap();
        lines.push(StatementLine {
            posted: Date::new(2026, 12, day).unwrap(),
            amount: Money::from_minor(minor, currency),
            payee: format!("PAYEE {imported}"),
            memo: None,
            bank_transaction_id: None,
        });
        prints.push(Fingerprint::from_text(format!("synthetic {imported}|0")));
    }
    let statement = Statement::new(StatementAccount::default(), lines, prints).unwrap();
    let preview = ledger
        .preview_import(ImportTarget::Account(account), statement, "dec.csv")
        .unwrap();
    ledger.commit_import(&preview).unwrap();
}

fn check_a_random_history(seed: u64, steps: usize, succeeded: &mut BTreeMap<&str, usize>) {
    let ledger = &Ledger::open_in_memory().unwrap();
    let random = &mut Random(seed);
    let mut accounts: Vec<AccountId> = ["GBP", "GBP", "GBP", "EUR"]
        .iter()
        .enumerate()
        .map(|(n, code)| create_account(ledger, &format!("Account {n}"), code))
        .collect();
    let categories: Vec<CategoryId> = (0..6)
        .map(|n| ledger.list_categories().unwrap().1[n].id)
        .collect();
    let mut imported = 0;
    for &account in accounts.iter().cycle().take(12) {
        import(ledger, random, account, &mut imported);
    }
    let mut model = Model::read(ledger);
    let mut done: Vec<Done> = Vec::new();

    for step in 0..steps {
        let ids: Vec<TransactionId> = model.rows.keys().copied().collect();
        let mut operation = OPERATIONS[random.below(OPERATIONS.len())];
        if ids.len() < 25 {
            operation = "import";
        } else if random.below(60) == 0 {
            operation = "delete an account";
        }
        let one = random.pick(&ids).unwrap_or(TransactionId(0));
        let other = random.pick(&ids).unwrap_or(TransactionId(0));
        let before = model.clone();
        let mut change = None;
        let (expected, happened) = match operation {
            "mark" => {
                let named = random.pick(&accounts).filter(|_| random.below(2) == 0);
                let result = ledger.mark_transfers(&[one], named);
                let happened = result.is_ok();
                change = result.ok().map(|change| (change, vec![one]));
                (model.mark(one, named), happened)
            }
            "categorise" => {
                let category = random.pick(&categories).filter(|_| random.below(4) > 0);
                let result = ledger.set_category(&[one], category);
                let allowed = category.is_none() || model.rows[&one].transfer.is_none();
                if allowed {
                    let transfer = model.rows[&one].transfer;
                    model.set(one, category, transfer);
                }
                (allowed, result.is_ok())
            }
            "link" => {
                let result = ledger.link_transfer(one, other);
                let happened = result.is_ok();
                change = result
                    .ok()
                    .map(|change| (change, vec![one.min(other), one.max(other)]));
                (model.link(one, other), happened)
            }
            "unmark" => {
                let sides = model.view(one).unwrap().sides;
                let result = ledger.unmark_transfers(&[one]);
                let happened = result.is_ok();
                change = result.ok().map(|change| (change, sides));
                (model.unmark(one), happened)
            }
            "accept" | "dismiss" => {
                let (out, into) = random
                    .pick(&model.suggested())
                    .filter(|_| random.below(5) > 0)
                    .unwrap_or((one, other));
                let likely = model.days_apart_if_likely(out, into).is_some();
                if operation == "accept" {
                    let result = ledger.accept_suggested_transfer(out, into);
                    let happened = result.is_ok();
                    change = result
                        .ok()
                        .map(|change| (change, vec![out.min(into), out.max(into)]));
                    (likely && model.link(out, into), happened)
                } else {
                    let result = ledger.dismiss_suggested_transfer(out, into);
                    let happened = result.is_ok();
                    change = result.ok().map(|change| (change, Vec::new()));
                    let allowed = likely || model.dismissed.contains(&(out, into));
                    if allowed {
                        model.dismissed.insert((out, into));
                    }
                    (allowed, happened)
                }
            }
            "restore" => {
                let dismissed: Vec<_> = model.dismissed.iter().copied().collect();
                let (out, into) = random.pick(&dismissed).unwrap_or((one, other));
                ledger.restore_suggested_transfer(out, into).unwrap();
                model.dismissed.remove(&(out, into));
                (true, true)
            }
            "undo a change" => {
                if done.is_empty() {
                    continue;
                }
                let back = random.below(4).min(done.len() - 1);
                let undone = done.remove(done.len() - 1 - back);
                let result = ledger.undo_change(&undone.change);
                assert!(
                    matches!(result, Ok(()) | Err(Error::ChangeOutdated)),
                    "{result:?}"
                );
                let allowed = model.can_undo(ledger, &undone);
                if allowed {
                    model.undo(&undone);
                }
                (allowed, result.is_ok())
            }
            "import" => {
                let into = random.pick(&accounts).unwrap();
                import(ledger, random, into, &mut imported);
                model = Model::read(ledger);
                (true, true)
            }
            "undo an import" => {
                let ModelRow {
                    account, import, ..
                } = model.rows[&one];
                let listed = ledger.list_imports(account).unwrap().1.imports;
                let effect = listed.iter().find(|each| each.id == import).unwrap().undo;
                let going = |row: &ModelRow| row.import == import;
                assert_eq!(
                    (effect.transfers().all(), effect.other_sides()),
                    model.effect_of_losing(going)
                );
                ledger.undo_import(import, &effect).unwrap();
                model.lose(going, Some(account));
                (true, true)
            }
            _ => {
                let at = random.below(accounts.len());
                let account = accounts[at];
                let contents = ledger.account_details(account).unwrap().1.contents;
                let going = |row: &ModelRow| row.account == account;
                assert_eq!(
                    (contents.transfers(), contents.other_sides()),
                    model.effect_of_losing(going)
                );
                let naming = model.named.values().filter(|n| **n == Some(account));
                assert_eq!(contents.named_by_transfers(), naming.count());
                ledger.delete_account(account, &contents).unwrap();
                model.lose(going, None);
                for named in model.named.values_mut() {
                    if *named == Some(account) {
                        *named = None;
                    }
                }
                let code = model.currencies.remove(&account).unwrap();
                accounts[at] = create_account(ledger, &format!("Replacement {step}"), &code);
                model.currencies.insert(accounts[at], code);
                (true, true)
            }
        };

        let context = format!("seed {seed}, step {step}: {operation} {one:?} {other:?}");
        assert_eq!(happened, expected, "{context}");
        assert_eq!(Model::read(ledger), model, "{context}");
        assert_every_transfer_is_sound(ledger);
        let suggested: Vec<_> = ledger
            .suggested_transfers()
            .unwrap()
            .1
            .iter()
            .map(|suggested| (suggested.money_out.id, suggested.money_in.id))
            .collect();
        assert_eq!(suggested, model.suggested(), "{context}");
        if happened {
            *succeeded.entry(operation).or_default() += 1;
        }

        if let Some((change, touched)) = change {
            let views = (before.views(&touched), model.views(&touched));
            let dismissed = model
                .dismissed
                .difference(&before.dismissed)
                .next()
                .copied();
            let applied = Done {
                change,
                before: views.0,
                after: views.1,
                dismissed,
            };
            if random.below(3) == 0 {
                ledger.undo_change(&applied.change).unwrap();
                model.undo(&applied);
                assert_eq!(Model::read(ledger), model, "undoing {context}");
                assert_every_transfer_is_sound(ledger);
                assert_eq!(model.suggested(), before.suggested(), "undoing {context}");
            } else {
                done.push(applied);
            }
        }
    }
}

#[test]
fn every_random_history_leaves_what_a_plain_model_does_and_no_broken_transfer() {
    let mut succeeded = BTreeMap::new();
    for seed in 0..12 {
        check_a_random_history(0x5EED + seed, 300, &mut succeeded);
    }
    for operation in OPERATIONS.iter().chain(&["delete an account"]) {
        let times = succeeded.get(operation).copied().unwrap_or(0);
        assert!(times >= 20, "{operation} worked only {times} times");
    }
}
