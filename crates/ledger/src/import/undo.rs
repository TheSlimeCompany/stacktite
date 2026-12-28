use rusqlite::types::Type;
use rusqlite::{Connection, OptionalExtension, Row, params};
use stacktite_core::Date;

use super::ImportId;
use crate::transactions::account_currency;
use crate::transfers::delete_transfers_without_a_side;
use crate::{AccountId, Error, Ledger, Result, Revision};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ImportTime {
    pub on: Date,
    pub hour: u8,
    pub minute: u8,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SetCounts {
    pub by_hand: usize,
    pub by_rules: usize,
    pub by_deleted_rules: usize,
}

impl SetCounts {
    pub fn all(self) -> usize {
        self.by_hand + self.by_rules + self.by_deleted_rules
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UndoEffect {
    transactions: usize,
    categories: SetCounts,
    bank_ids: usize,
    later_import_skipped_lines: bool,
    transfers: SetCounts,
    other_sides: usize,
    has_rules: bool,
}

impl UndoEffect {
    pub fn transactions(&self) -> usize {
        self.transactions
    }

    pub fn categories(&self) -> SetCounts {
        self.categories
    }

    pub fn bank_ids(&self) -> usize {
        self.bank_ids
    }

    pub fn later_import_skipped_lines(&self) -> bool {
        self.later_import_skipped_lines
    }

    pub fn transfers(&self) -> SetCounts {
        self.transfers
    }

    pub fn other_sides(&self) -> usize {
        self.other_sides
    }

    pub fn has_rules(&self) -> bool {
        self.has_rules
    }

    pub fn is_nothing(&self) -> bool {
        self.transactions == 0 && self.bank_ids == 0
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredImport {
    pub id: ImportId,
    pub imported_at: ImportTime,
    pub file_name: String,
    pub added: usize,
    pub skipped: usize,
    pub undo: UndoEffect,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AccountImports {
    pub imports: Vec<StoredImport>,
    pub transactions_without_import: usize,
}

const IMPORTS: &str = "SELECT i.id, datetime(i.imported_at, 'localtime'), i.file_name,
            i.added, i.skipped, count(t.id),
            (SELECT count(*) FROM transactions s WHERE s.bank_id_saved_by = i.id),
            count(o.id),
            count(t.category_id) FILTER (WHERE t.set_by = 'hand'),
            count(t.category_id) FILTER (WHERE t.rule_id IS NOT NULL),
            count(t.category_id) FILTER (WHERE t.set_by = 'rule' AND t.rule_id IS NULL),
            count(t.transfer_id) FILTER (WHERE t.set_by = 'hand'),
            count(t.transfer_id) FILTER (WHERE t.rule_id IS NOT NULL),
            count(t.transfer_id) FILTER (WHERE t.set_by = 'rule' AND t.rule_id IS NULL)
     FROM imports i
     LEFT JOIN transactions t ON t.import_id = i.id
     LEFT JOIN transactions o ON o.transfer_id = t.transfer_id AND o.id <> t.id
     WHERE i.account_id = ?1 AND (?2 IS NULL OR i.id = ?2)
     GROUP BY i.id
     ORDER BY i.id DESC";

const TAKE_BACK: [&str; 5] = [
    "UPDATE transactions SET bank_transaction_id = NULL, bank_id_saved_by = NULL
     WHERE bank_id_saved_by = ?1",
    "DELETE FROM dismissed_transfers
     WHERE money_out_id IN (SELECT id FROM transactions WHERE import_id = ?1)",
    "DELETE FROM dismissed_transfers
     WHERE money_in_id IN (SELECT id FROM transactions WHERE import_id = ?1)",
    "UPDATE transfers
     SET other_account_id = (SELECT account_id FROM imports WHERE id = ?1)
     WHERE id IN (
         SELECT transfer_id FROM transactions WHERE import_id = ?1 AND transfer_id IS NOT NULL
     )",
    "DELETE FROM transactions WHERE import_id = ?1",
];

impl Ledger {
    pub fn list_imports(&self, account: AccountId) -> Result<(Revision, AccountImports)> {
        self.read_with_revision(|conn| {
            account_currency(conn, account)?;
            let transactions_without_import = conn.query_row(
                "SELECT count(*) FROM transactions WHERE account_id = ?1 AND import_id IS NULL",
                [account.0],
                |row| count(row, 0),
            )?;
            Ok(AccountImports {
                imports: imports(conn, account, None)?,
                transactions_without_import,
            })
        })
    }

    pub fn undo_import(&self, import: ImportId, confirmed: &UndoEffect) -> Result<()> {
        self.write(|tx| {
            let account = tx
                .query_row(
                    "SELECT account_id FROM imports WHERE id = ?1",
                    [import.0],
                    |row| row.get(0),
                )
                .optional()?
                .map(AccountId)
                .ok_or(Error::UnknownImport(import))?;
            let now = imports(tx, account, Some(import))?;
            if !now.iter().any(|stored| stored.undo == *confirmed) {
                return Err(Error::UndoEffectChanged);
            }
            for step in TAKE_BACK {
                tx.execute(step, [import.0])?;
            }
            delete_transfers_without_a_side(tx)?;
            tx.execute("DELETE FROM imports WHERE id = ?1", [import.0])?;
            Ok(())
        })
    }
}

fn imports(
    conn: &Connection,
    account: AccountId,
    only: Option<ImportId>,
) -> Result<Vec<StoredImport>> {
    let newest_that_skipped: Option<i64> = conn.query_row(
        "SELECT max(id) FROM imports WHERE account_id = ?1 AND skipped > 0",
        [account.0],
        |row| row.get(0),
    )?;
    let has_rules = conn.query_row("SELECT EXISTS (SELECT 1 FROM rules)", [], |row| row.get(0))?;
    let mut statement = conn.prepare(IMPORTS)?;
    let rows = statement.query_map(params![account.0, only.map(|import| import.0)], |row| {
        let id = row.get(0)?;
        let transactions = count(row, 5)?;
        Ok(StoredImport {
            id: ImportId(id),
            imported_at: import_time(row, 1)?,
            file_name: row.get(2)?,
            added: count(row, 3)?,
            skipped: count(row, 4)?,
            undo: UndoEffect {
                transactions,
                categories: set_counts(row, 8)?,
                bank_ids: count(row, 6)?,
                later_import_skipped_lines: transactions > 0
                    && newest_that_skipped.is_some_and(|newest| newest > id),
                transfers: set_counts(row, 11)?,
                other_sides: count(row, 7)?,
                has_rules,
            },
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn count(row: &Row<'_>, column: usize) -> rusqlite::Result<usize> {
    let count: i64 = row.get(column)?;
    Ok(usize::try_from(count).unwrap_or(usize::MAX))
}

fn set_counts(row: &Row<'_>, first: usize) -> rusqlite::Result<SetCounts> {
    Ok(SetCounts {
        by_hand: count(row, first)?,
        by_rules: count(row, first + 1)?,
        by_deleted_rules: count(row, first + 2)?,
    })
}

fn import_time(row: &Row<'_>, column: usize) -> rusqlite::Result<ImportTime> {
    let text: String = row.get(column)?;
    let parse = || {
        let (on, time) = text.split_once(' ')?;
        let mut parts = time.split(':').map(|part| part.parse().ok());
        Some(ImportTime {
            on: Date::from_iso(on).ok()?,
            hour: parts.next()??,
            minute: parts.next()??,
        })
    };
    parse().ok_or_else(|| {
        rusqlite::Error::FromSqlConversionFailure(
            column,
            Type::Text,
            format!("{text:?} is not a date and time").into(),
        )
    })
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use rusqlite::types::Value;
    use stacktite_core::{
        AmountColumns, CsvDelimiter, CsvMapping, DateOrder, DecimalSeparator, MoneyOut,
        StatementLine,
    };

    use super::*;
    use crate::import::tests::{
        create_account, import, import_rows, kinds, last_imported, line, prints, some, statement,
        stored,
    };
    use crate::rules::tests::MakeRule;
    use crate::transfers::assert_every_transfer_is_sound;
    use crate::{
        Figure, ImportSource, ImportTarget, Rule, RuleAction, RuleWords, TempLedger, TransactionId,
    };

    fn listed(ledger: &Ledger, account: AccountId) -> Vec<StoredImport> {
        ledger.list_imports(account).unwrap().1.imports
    }

    fn effect(ledger: &Ledger, account: AccountId, import: ImportId) -> UndoEffect {
        let listed = listed(ledger, account);
        listed.iter().find(|each| each.id == import).unwrap().undo
    }

    fn undo(ledger: &Ledger, account: AccountId, import: ImportId) {
        let confirmed = effect(ledger, account, import);
        ledger.undo_import(import, &confirmed).unwrap();
    }

    fn payees(ledger: &Ledger, account: AccountId) -> Vec<String> {
        stored(ledger, account)
            .into_iter()
            .map(|stored| stored.transaction.payee)
            .collect()
    }

    fn balance(ledger: &Ledger, account: AccountId) -> i64 {
        match ledger
            .account_figures(account, None)
            .unwrap()
            .1
            .account
            .balance
        {
            Figure::Exact(money) => money.minor(),
            Figure::TooLarge(_) => panic!("too large"),
        }
    }

    fn categorise(ledger: &Ledger, transaction: TransactionId) {
        let category = ledger.list_categories().unwrap().1[0].id;
        ledger.set_category(&[transaction], Some(category)).unwrap();
    }

    fn everything(ledger: &Ledger) -> Vec<Vec<Value>> {
        ledger
            .read(|conn| {
                let mut rows = Vec::new();
                for table in [
                    "accounts",
                    "transactions",
                    "imports",
                    "csv_mappings",
                    "transfers",
                    "dismissed_transfers",
                ] {
                    let mut statement =
                        conn.prepare(&format!("SELECT * FROM {table} ORDER BY 1"))?;
                    let columns = statement.column_count();
                    let found = statement.query_map([], |row| {
                        (0..columns).map(|column| row.get(column)).collect()
                    })?;
                    rows.extend(found.collect::<rusqlite::Result<Vec<_>>>()?);
                }
                Ok(rows)
            })
            .unwrap()
    }

    fn mapping() -> CsvMapping {
        CsvMapping {
            delimiter: CsvDelimiter::Comma,
            header_rows: 1,
            date_column: 0,
            date_order: DateOrder::DayMonthYear,
            amount: AmountColumns::Signed(2),
            money_out: MoneyOut::Negative,
            decimal_separator: DecimalSeparator::Point,
            payee_column: 1,
            memo_column: None,
            pending: None,
            transaction_id_column: None,
        }
    }

    #[test]
    fn an_undo_removes_the_transactions_its_import_added_and_no_others() {
        let file = TempLedger::new();
        for ledger in [file.ledger.clone(), Ledger::open_in_memory().unwrap()] {
            let account = create_account(&ledger, "Everyday", "GBP");
            let other = create_account(&ledger, "Joint", "GBP");
            let rent = line(1, -90_000, "Rent", None);
            let bakery = line(2, -300, "Bakery", None);
            let salary = line(3, 200_000, "Salary", None);
            import(&ledger, account, vec![rent.clone()]);
            let undone = import(&ledger, account, vec![rent, bakery.clone(), salary]).import;
            import(&ledger, account, vec![line(4, -100, "Bus", None)]);
            import(&ledger, other, vec![bakery]);
            assert_eq!(balance(&ledger, account), 109_600);
            let before = ledger.revision().unwrap();

            undo(&ledger, account, undone);

            assert_ne!(ledger.revision().unwrap(), before);
            assert_eq!(payees(&ledger, account), ["Bus", "Rent"]);
            assert_eq!(payees(&ledger, other), ["Bakery"]);
            assert_eq!(balance(&ledger, account), -90_100);
            assert_eq!(balance(&ledger, other), -300);
            let left = listed(&ledger, account);
            assert_eq!(left.len(), 2);
            assert!(left.iter().all(|import| import.id != undone));
        }
    }

    #[test]
    fn importing_the_same_file_after_an_undo_adds_the_same_rows_under_new_ids() {
        let ledger = Ledger::open_in_memory().unwrap();
        let account = create_account(&ledger, "Everyday", "GBP");
        let lines = vec![
            line(1, -450, "Costa", Some("P")),
            line(1, -450, "Costa", Some("Q")),
            line(1, -450, "Costa", Some("Q")),
            line(2, -900, "Cinema", None),
        ];
        let first = import(&ledger, account, lines.clone());
        let rows = stored(&ledger, account);
        undo(&ledger, account, first.import);
        assert!(stored(&ledger, account).is_empty());

        let second = import(&ledger, account, lines);

        assert_eq!((second.added(), second.skipped()), (3, 1));
        assert!(second.import > first.import);
        let again = stored(&ledger, account);
        assert!(again.iter().map(|row| row.id).min() > rows.iter().map(|row| row.id).max());
        let content = |rows: Vec<crate::StoredTransaction>| -> Vec<_> {
            rows.into_iter().map(|row| row.transaction).collect()
        };
        assert_eq!(content(again), content(rows));
    }

    #[test]
    fn the_effect_counts_what_would_go_and_says_when_a_later_import_skipped_lines() {
        let ledger = Ledger::open_in_memory().unwrap();
        let account = create_account(&ledger, "Everyday", "GBP");
        let lines = vec![
            line(1, -450, "Costa", None),
            line(2, -900, "Cinema", None),
            line(3, -100, "Bus", None),
        ];
        let a = import(&ledger, account, lines[..2].to_vec()).import;
        categorise(&ledger, stored(&ledger, account)[0].id);
        assert_eq!(
            effect(&ledger, account, a),
            UndoEffect {
                transactions: 2,
                categories: SetCounts {
                    by_hand: 1,
                    ..SetCounts::default()
                },
                bank_ids: 0,
                later_import_skipped_lines: false,
                transfers: SetCounts::default(),
                other_sides: 0,
                has_rules: false,
            }
        );

        let b = import(&ledger, account, lines.clone()).import;
        assert!(effect(&ledger, account, a).later_import_skipped_lines());
        assert!(!effect(&ledger, account, b).later_import_skipped_lines());

        undo(&ledger, account, a);
        assert_eq!(payees(&ledger, account), ["Bus"]);
        assert_eq!(import(&ledger, account, lines).added(), 2);
        assert_eq!(payees(&ledger, account), ["Bus", "Cinema", "Costa"]);
    }

    #[test]
    fn the_effect_counts_what_was_set_by_hand_by_rules_and_by_deleted_rules_apart() {
        let ledger = Ledger::open_in_memory().unwrap();
        let account = create_account(&ledger, "Everyday", "GBP");
        let payees = [
            "Costa", "Costa", "Cinema", "Bus", "Bus", "Bus", "Pot", "Till",
        ];
        let lines = (1..).zip(payees);
        let lines = lines.map(|(day, payee)| line(day, -100, payee, None));
        let import = import(&ledger, account, lines.collect()).import;
        let category = ledger.list_categories().unwrap().1[0].id;
        let make = |words: &str, action| {
            let words = RuleWords::new(words).unwrap();
            let made = ledger.make_rule(&Rule { words, action }, true);
            made.unwrap().0
        };
        make("costa", RuleAction::Category(category));
        let gone = make("bus", RuleAction::Category(category));
        ledger.delete_rule(gone).unwrap();
        make("pot", RuleAction::Transfer(None));
        let by_hand = |payee: &str| {
            let rows = stored(&ledger, account);
            let row = rows.iter().find(|row| row.transaction.payee == payee);
            row.unwrap().id
        };
        categorise(&ledger, by_hand("Cinema"));
        ledger.mark_transfers(&[by_hand("Till")], None).unwrap();
        categorise(&ledger, by_hand("Costa"));

        let effect = effect(&ledger, account, import);

        let counts = |by_hand, by_rules, by_deleted_rules| SetCounts {
            by_hand,
            by_rules,
            by_deleted_rules,
        };
        assert_eq!(effect.categories(), counts(2, 1, 3));
        assert_eq!(effect.categories().all(), 6);
        assert_eq!(effect.transfers(), counts(1, 1, 0));
    }

    #[test]
    fn an_undo_is_refused_once_a_rule_has_become_the_users_choice() {
        let ledger = Ledger::open_in_memory().unwrap();
        let account = create_account(&ledger, "Everyday", "GBP");
        let import = import(&ledger, account, vec![line(1, -450, "Costa", None)]).import;
        let category = ledger.list_categories().unwrap().1[0].id;
        let rule = Rule {
            words: RuleWords::new("costa").unwrap(),
            action: RuleAction::Category(category),
        };
        ledger.make_rule(&rule, true).unwrap();
        let shown = effect(&ledger, account, import);
        categorise(&ledger, stored(&ledger, account)[0].id);

        let refused = ledger.undo_import(import, &shown);

        assert!(
            matches!(refused, Err(Error::UndoEffectChanged)),
            "{refused:?}"
        );
    }

    #[test]
    fn an_undo_takes_back_the_bank_ids_its_import_saved_and_changes_nothing_else() {
        let ledger = Ledger::open_in_memory().unwrap();
        let account = create_account(&ledger, "Everyday", "GBP");
        let costa = |id| line(1, -450, "Costa", id);
        let cinema = line(2, -900, "Cinema", Some("C"));
        import(&ledger, account, vec![costa(None), cinema.clone()]);
        let costa_id = stored(&ledger, account)[1].id;
        categorise(&ledger, costa_id);
        let before = stored(&ledger, account);
        let b = import(&ledger, account, vec![costa(Some("P")), cinema]).import;
        assert_ne!(stored(&ledger, account), before);
        let undo_b = effect(&ledger, account, b);
        assert_eq!((undo_b.transactions(), undo_b.bank_ids()), (0, 1));
        assert!(!undo_b.is_nothing());

        ledger.undo_import(b, &undo_b).unwrap();

        assert_eq!(stored(&ledger, account), before);
        assert_eq!(import_rows(&ledger), 1);
    }

    #[test]
    fn two_imports_that_share_a_transaction_can_be_undone_in_either_order() {
        for id_first in [true, false] {
            let ledger = Ledger::open_in_memory().unwrap();
            let account = create_account(&ledger, "Everyday", "GBP");
            let costa = |id| vec![line(1, -450, "Costa", id)];
            let a = import(&ledger, account, costa(None)).import;
            let b = import(&ledger, account, costa(Some("P"))).import;

            if id_first {
                undo(&ledger, account, b);
                assert_eq!(prints(&ledger, account)[0].1, None);
                undo(&ledger, account, a);
            } else {
                undo(&ledger, account, a);
                assert!(stored(&ledger, account).is_empty());
                assert!(effect(&ledger, account, b).is_nothing());
                undo(&ledger, account, b);
            }

            assert!(stored(&ledger, account).is_empty());
            assert_eq!(import_rows(&ledger), 0);
        }
    }

    #[test]
    fn an_import_that_matched_by_a_taken_back_id_saves_it_when_it_is_imported_again() {
        let ledger = Ledger::open_in_memory().unwrap();
        let account = create_account(&ledger, "Everyday", "GBP");
        let costa = |id| vec![line(1, -450, "Costa", id)];
        import(&ledger, account, costa(None));
        let b = import(&ledger, account, costa(Some("P"))).import;
        let c = import(&ledger, account, costa(Some("P"))).import;
        assert!(effect(&ledger, account, c).is_nothing());

        undo(&ledger, account, b);
        assert_eq!(prints(&ledger, account)[0].1, None);

        let again = import(&ledger, account, costa(Some("P")));
        assert_eq!(again.added(), 0);
        assert_eq!(prints(&ledger, account)[0].1, some("P"));
        assert_eq!(effect(&ledger, account, again.import).bank_ids(), 1);
    }

    #[test]
    fn undoing_an_import_leaves_a_possible_duplicate_a_later_one_kept() {
        for left_out in [false, true] {
            let ledger = Ledger::open_in_memory().unwrap();
            let account = create_account(&ledger, "Everyday", "GBP");
            let costa = |id| vec![line(1, -450, "Costa", Some(id))];
            let a = import(&ledger, account, costa("P")).import;
            let target = ImportTarget::Account(account);
            let mut preview = ledger
                .preview_import(target, statement(costa("Q")), "b.csv")
                .unwrap();
            assert_eq!(kinds(preview.matches()), ["possible"]);
            preview.set_left_out(0, left_out).unwrap();
            ledger.commit_import(&preview).unwrap();
            assert_eq!(
                effect(&ledger, account, a).later_import_skipped_lines(),
                left_out
            );

            undo(&ledger, account, a);
            let ids: Vec<_> = prints(&ledger, account)
                .into_iter()
                .map(|(_, id)| id)
                .collect();
            assert_eq!(ids, if left_out { vec![] } else { vec![some("Q")] });

            assert_eq!(import(&ledger, account, costa("P")).added(), 1);
            let both = prints(&ledger, account).len();
            assert_eq!(both, if left_out { 1 } else { 2 });
        }
    }

    #[test]
    fn transactions_and_ids_stored_before_they_were_recorded_stay() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("stacktite.db");
        let mut old = Connection::open(&path).unwrap();
        crate::migrations::migrate(&mut old, &crate::migrations::MIGRATIONS[..7]).unwrap();
        old.execute_batch(
            "INSERT INTO accounts (id, name, name_key, kind, currency)
                VALUES (1, 'Everyday', 'everyday', 'current', 'GBP');
             INSERT INTO imports (id, account_id, imported_at, file_name, added, skipped) VALUES
                (1, 1, '2026-12-01T12:00:00Z', 'nov.csv', 1, 0),
                (2, 1, '2026-12-02T12:00:00Z', 'nov-ids.csv', 1, 1);
             INSERT INTO transactions
                (account_id, posted, amount_minor, payee, fingerprint, bank_transaction_id,
                 import_id)
             VALUES
                (1, '2026-11-01', -100, 'Oldest', 'oldest|0', 'O', NULL),
                (1, '2026-11-02', -200, 'Matched', 'matched|0', 'M', 1),
                (1, '2026-11-03', -300, 'Added', 'added|0', 'A', 2);",
        )
        .unwrap();
        drop(old);
        let ledger = Ledger::open(&path).unwrap();
        let account = AccountId(1);
        let rows = stored(&ledger, account);
        let (_, shown) = ledger.list_imports(account).unwrap();
        assert_eq!(shown.transactions_without_import, 1);
        assert_eq!(shown.imports[0].undo.transactions(), 1);
        assert_eq!(shown.imports[0].undo.bank_ids(), 0);

        undo(&ledger, account, ImportId(2));
        assert_eq!(stored(&ledger, account), rows[1..]);

        undo(&ledger, account, ImportId(1));
        assert_eq!(stored(&ledger, account), rows[2..]);
        assert_eq!(rows[2].transaction.payee, "Oldest");
    }

    #[test]
    fn an_undo_is_refused_when_its_effect_is_not_the_one_confirmed() {
        let app = TempLedger::new();
        let ledger = &app.ledger;
        let account = create_account(ledger, "Everyday", "GBP");
        let costa = |id| vec![line(1, -450, "Costa", id)];
        let a = import(ledger, account, costa(None)).import;
        let elsewhere = Ledger::open(&app.path).unwrap();
        let joint = create_account(ledger, "Joint", "GBP");
        import(ledger, joint, vec![line(1, 450, "Joint", None)]);
        let changes: [&dyn Fn(); 4] = [
            &|| categorise(&elsewhere, stored(&elsewhere, account)[0].id),
            &|| {
                import(&elsewhere, account, costa(Some("P")));
            },
            &|| {
                let costa = stored(&elsewhere, account)[0].id;
                elsewhere.mark_transfers(&[costa], None).unwrap();
            },
            &|| {
                let costa = stored(&elsewhere, account)[0].id;
                let joint = stored(&elsewhere, joint)[0].id;
                elsewhere.link_transfer(costa, joint).unwrap();
            },
        ];
        for change in changes {
            let confirmed = effect(ledger, account, a);
            change();
            let before = everything(ledger);

            let refused = ledger.undo_import(a, &confirmed);

            assert!(
                matches!(refused, Err(Error::UndoEffectChanged)),
                "{refused:?}"
            );
            assert_eq!(everything(ledger), before);
        }
        undo(ledger, account, a);
    }

    fn rows_in(ledger: &Ledger, table: &str) -> i64 {
        ledger
            .read(|conn| {
                let count = format!("SELECT count(*) FROM {table}");
                Ok(conn.query_row(&count, [], |row| row.get(0))?)
            })
            .unwrap()
    }

    #[test]
    fn undoing_the_import_of_one_side_leaves_the_other_naming_the_account_it_went_into() {
        for out_goes_first in [true, false] {
            let ledger = Ledger::open_in_memory().unwrap();
            let everyday = create_account(&ledger, "Everyday", "GBP");
            let card = create_account(&ledger, "Card", "GBP");
            let payment = line(4, -10_000, "Card payment", None);
            let received = line(7, 10_000, "Payment received", None);
            let mut sides = [(everyday, payment), (card, received)].map(|(account, line)| {
                let import = import(&ledger, account, vec![line]).import;
                (account, import, stored(&ledger, account)[0].id)
            });
            ledger.link_transfer(sides[0].2, sides[1].2).unwrap();
            if !out_goes_first {
                sides.reverse();
            }
            let [(gone_from, gone, _), (left_in, left, stays)] = sides;
            let undo_gone = effect(&ledger, gone_from, gone);
            assert_eq!(
                (undo_gone.transfers().by_hand, undo_gone.other_sides()),
                (1, 1)
            );

            undo(&ledger, gone_from, gone);

            let side = stored(&ledger, left_in)[0].clone();
            assert_eq!(side.id, stays);
            assert_eq!(side.category, None);
            let transfer = side.transfer.unwrap();
            assert_eq!(transfer.other_account, Some(gone_from));
            assert_eq!(transfer.other_side, None);
            assert_every_transfer_is_sound(&ledger);

            let undo_left = effect(&ledger, left_in, left);
            assert_eq!(
                (undo_left.transfers().by_hand, undo_left.other_sides()),
                (1, 0)
            );
            undo(&ledger, left_in, left);
            assert_every_transfer_is_sound(&ledger);
            assert_eq!(rows_in(&ledger, "transfers"), 0);
        }
    }

    #[test]
    fn an_undo_forgets_the_dismissed_pairs_of_the_transactions_that_go() {
        for undo_money_in in [true, false] {
            let ledger = Ledger::open_in_memory().unwrap();
            let everyday = create_account(&ledger, "Everyday", "GBP");
            let card = create_account(&ledger, "Card", "GBP");
            let payment = vec![line(4, -10_000, "Card payment", None)];
            let received = vec![line(7, 10_000, "Payment received", None)];
            let out = import(&ledger, everyday, payment.clone()).import;
            let into = import(&ledger, card, received.clone()).import;
            let pairs = || -> Vec<_> {
                let suggested = ledger.suggested_transfers().unwrap().1;
                suggested
                    .iter()
                    .map(|pair| (pair.money_out.id, pair.money_in.id))
                    .collect()
            };
            let (money_out, money_in) = pairs()[0];
            ledger
                .dismiss_suggested_transfer(money_out, money_in)
                .unwrap();
            assert_eq!(pairs(), []);

            if undo_money_in {
                undo(&ledger, card, into);
                import(&ledger, card, received);
            } else {
                undo(&ledger, everyday, out);
                import(&ledger, everyday, payment);
            }

            assert_eq!(rows_in(&ledger, "dismissed_transfers"), 0);
            assert_eq!(pairs().len(), 1);
        }
    }

    #[test]
    fn importing_never_links_and_a_matched_line_leaves_its_transfer_alone() {
        let ledger = Ledger::open_in_memory().unwrap();
        let everyday = create_account(&ledger, "Everyday", "GBP");
        let card = create_account(&ledger, "Card", "GBP");
        let payment = |id| vec![line(4, -10_000, "Card payment", id)];
        import(&ledger, everyday, payment(None));
        let marked = stored(&ledger, everyday)[0].id;
        ledger.mark_transfers(&[marked], Some(card)).unwrap();
        let before = stored(&ledger, everyday)[0].transfer;
        let received = line(4, 10_000, "Payment received", None);

        import(&ledger, card, vec![received]);

        assert_eq!(stored(&ledger, everyday)[0].transfer, before);
        assert_eq!(stored(&ledger, card)[0].transfer, None);
        assert_eq!(ledger.suggested_transfers().unwrap().1.len(), 1);

        let again = import(&ledger, everyday, payment(Some("P")));
        assert_eq!((again.added(), again.skipped()), (0, 1));
        assert_eq!(prints(&ledger, everyday)[0].1, some("P"));
        assert_eq!(stored(&ledger, everyday)[0].transfer, before);

        let other_side = stored(&ledger, card)[0].id;
        ledger.link_transfer(marked, other_side).unwrap();
        let linked = stored(&ledger, everyday)[0].transfer;
        import(&ledger, everyday, payment(Some("P")));
        assert_eq!(stored(&ledger, everyday)[0].transfer, linked);
    }

    #[test]
    fn an_import_undone_somewhere_else_is_unknown() {
        let app = TempLedger::new();
        let ledger = &app.ledger;
        let account = create_account(ledger, "Everyday", "GBP");
        let a = import(ledger, account, vec![line(1, -450, "Costa", None)]).import;
        import(ledger, account, vec![line(2, -900, "Cinema", None)]);
        let confirmed = effect(ledger, account, a);
        undo(&Ledger::open(&app.path).unwrap(), account, a);
        let before = everything(ledger);

        for import in [a, ImportId(99)] {
            let refused = ledger.undo_import(import, &confirmed);
            assert!(
                matches!(refused, Err(Error::UnknownImport(id)) if id == import),
                "{refused:?}"
            );
        }
        assert_eq!(everything(ledger), before);
    }

    #[test]
    fn an_undo_that_fails_part_way_changes_nothing() {
        let ledger = Ledger::open_in_memory().unwrap();
        let account = create_account(&ledger, "Everyday", "GBP");
        let costa = |id| line(1, -450, "Costa", id);
        import(&ledger, account, vec![costa(None)]);
        let cinema = line(2, -900, "Cinema", None);
        let b = import(&ledger, account, vec![costa(Some("P")), cinema]).import;
        ledger
            .write(|tx| {
                Ok(tx.execute_batch(
                    "CREATE TRIGGER full BEFORE DELETE ON imports
                     BEGIN SELECT RAISE(ABORT, 'the disk is full'); END",
                )?)
            })
            .unwrap();
        let confirmed = effect(&ledger, account, b);
        assert_eq!((confirmed.transactions(), confirmed.bank_ids()), (1, 1));
        let before = everything(&ledger);

        let failed = ledger.undo_import(b, &confirmed);

        assert!(matches!(failed, Err(Error::Sqlite(_))), "{failed:?}");
        assert_eq!(everything(&ledger), before);
    }

    #[test]
    fn a_preview_open_during_an_undo_is_refused_when_a_line_it_skipped_is_new_again() {
        let ledger = Ledger::open_in_memory().unwrap();
        let account = create_account(&ledger, "Everyday", "GBP");
        let costa = |id| vec![line(1, -450, "Costa", id)];
        let a = import(&ledger, account, costa(None)).import;
        let b = import(&ledger, account, costa(Some("P"))).import;
        let preview = ledger
            .preview_import(
                ImportTarget::Account(account),
                statement(costa(Some("P"))),
                "c.csv",
            )
            .unwrap();
        assert_eq!(kinds(preview.matches()), ["already"]);

        undo(&ledger, account, b);
        assert_eq!(ledger.commit_import(&preview).unwrap().added(), 0);
        assert_eq!(prints(&ledger, account)[0].1, some("P"));

        undo(&ledger, account, a);
        let refused = ledger.commit_import(&preview);
        assert!(
            matches!(refused, Err(Error::ImportPreviewOutdated)),
            "{refused:?}"
        );
    }

    #[test]
    fn an_undo_moves_the_last_import_back_and_keeps_the_column_mapping() {
        let ledger = Ledger::open_in_memory().unwrap();
        let everyday = create_account(&ledger, "Everyday", "GBP");
        let joint = create_account(&ledger, "Joint", "GBP");
        import(&ledger, everyday, vec![line(1, -450, "Costa", None)]);
        let preview = ledger
            .preview_import(
                ImportTarget::Account(joint),
                statement(vec![line(1, -450, "Costa", None)]),
                ImportSource::csv("wrong-account.csv", mapping()),
            )
            .unwrap();
        let mistaken = ledger.commit_import(&preview).unwrap().import;
        assert_eq!(last_imported(&ledger), Some(joint));

        undo(&ledger, joint, mistaken);

        assert_eq!(last_imported(&ledger), Some(everyday));
        assert_eq!(
            ledger.account_figures(joint, None).unwrap().1.last_import,
            None
        );
        let (_, start) = ledger.import_start().unwrap();
        assert_eq!(start.csv_mappings.get(&joint), Some(&mapping()));
        assert_eq!(start.accounts.len(), 2);
    }

    #[test]
    fn an_accounts_imports_are_listed_newest_first_with_their_counts() {
        let file = TempLedger::new();
        for ledger in [file.ledger.clone(), Ledger::open_in_memory().unwrap()] {
            let account = create_account(&ledger, "Everyday", "GBP");
            let other = create_account(&ledger, "Joint", "GBP");
            assert_eq!(
                ledger.list_imports(account).unwrap().1,
                AccountImports::default()
            );
            let costa = line(1, -450, "Costa", None);
            let a = import(&ledger, account, vec![costa.clone()]).import;
            import(&ledger, other, vec![costa.clone()]);
            let cinema = line(2, -900, "Cinema", None);
            let b = import(&ledger, account, vec![costa, cinema]).import;

            let (revision, shown) = ledger.list_imports(account).unwrap();

            assert_eq!(revision, ledger.revision().unwrap());
            assert_eq!(shown.transactions_without_import, 0);
            let rows: Vec<_> = shown
                .imports
                .iter()
                .map(|import| {
                    let file_name = import.file_name.as_str();
                    (import.id, file_name, import.added, import.skipped)
                })
                .collect();
            assert_eq!(
                rows,
                [(b, "statement.csv", 1, 1), (a, "statement.csv", 1, 0)]
            );
        }
    }

    #[test]
    fn a_deleted_account_has_no_imports_to_list() {
        let ledger = Ledger::open_in_memory().unwrap();
        let account = create_account(&ledger, "Everyday", "GBP");
        let costa = |id| vec![line(1, -450, "Costa", id)];
        import(&ledger, account, costa(None));
        let b = import(&ledger, account, costa(Some("P"))).import;
        let confirmed = effect(&ledger, account, b);
        let contents = ledger.account_details(account).unwrap().1.contents;
        ledger.delete_account(account, &contents).unwrap();

        let listed = ledger.list_imports(account);
        assert!(
            matches!(listed, Err(Error::UnknownAccount(id)) if id == account),
            "{listed:?}"
        );
        let refused = ledger.undo_import(b, &confirmed);
        assert!(
            matches!(refused, Err(Error::UnknownImport(_))),
            "{refused:?}"
        );
    }

    #[test]
    fn an_account_whose_import_was_undone_after_the_count_is_not_deleted() {
        let ledger = Ledger::open_in_memory().unwrap();
        let account = create_account(&ledger, "Everyday", "GBP");
        let a = import(&ledger, account, vec![line(1, -450, "Costa", None)]).import;
        let contents = ledger.account_details(account).unwrap().1.contents;
        undo(&ledger, account, a);
        let refused = ledger.delete_account(account, &contents);
        assert!(
            matches!(refused, Err(Error::AccountContentsChanged)),
            "{refused:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn import_times_are_in_the_users_time_zone() {
        const TIME_ZONE: &str = "TEST-5:45";
        if std::env::var("TZ").as_deref() != Ok(TIME_ZONE) {
            let test = "import::undo::tests::import_times_are_in_the_users_time_zone";
            let run = std::process::Command::new(std::env::current_exe().unwrap())
                .args([test, "--exact"])
                .env("TZ", TIME_ZONE)
                .output()
                .unwrap();
            let report = String::from_utf8_lossy(&run.stdout);
            assert!(run.status.success(), "{report}");
            assert!(report.contains("1 passed"), "{report}");
            return;
        }
        let ledger = Ledger::open_in_memory().unwrap();
        let account = create_account(&ledger, "Everyday", "GBP");
        import(&ledger, account, Vec::new());
        ledger
            .write(|tx| {
                let at = "2026-12-31T20:30:00Z";
                Ok(tx.execute("UPDATE imports SET imported_at = ?1", [at])?)
            })
            .unwrap();
        assert_eq!(
            listed(&ledger, account)[0].imported_at,
            ImportTime {
                on: Date::new(2027, 1, 1).unwrap(),
                hour: 2,
                minute: 15,
            }
        );
    }

    #[test]
    fn an_undo_of_ten_thousand_lines_holds_the_write_lock_briefly() {
        let file = TempLedger::new();
        let ledger = &file.ledger;
        let account = create_account(ledger, "Everyday", "GBP");
        let lines = |ids: bool, from: u32, to: u32| -> Vec<StatementLine> {
            (from..to)
                .map(|i| {
                    let id = format!("T{i}");
                    let day = 1 + u8::try_from(i % 28).unwrap();
                    line(
                        day,
                        -i64::from(i),
                        &format!("Shop {i}"),
                        ids.then_some(&*id),
                    )
                })
                .collect()
        };
        import(ledger, account, lines(false, 0, 10_000));
        let undone = import(ledger, account, lines(true, 0, 20_000)).import;
        let confirmed = effect(ledger, account, undone);
        assert_eq!(
            (confirmed.transactions(), confirmed.bank_ids()),
            (10_000, 10_000)
        );

        let started = Instant::now();
        ledger.undo_import(undone, &confirmed).unwrap();
        let elapsed = started.elapsed();

        assert_eq!(effect_of_all(ledger, account), (10_000, 0));
        assert!(
            elapsed < Duration::from_secs(2),
            "the undo took {elapsed:?}"
        );
    }

    fn effect_of_all(ledger: &Ledger, account: AccountId) -> (usize, usize) {
        listed(ledger, account)
            .iter()
            .fold((0, 0), |(transactions, ids), import| {
                (
                    transactions + import.undo.transactions(),
                    ids + import.undo.bank_ids(),
                )
            })
    }

    #[test]
    fn an_undo_finds_its_rows_through_indexes() {
        let ledger = Ledger::open_in_memory().unwrap();
        for sql in TAKE_BACK {
            let plan: Vec<String> = ledger
                .read(|conn| {
                    let mut statement = conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}"))?;
                    let rows = statement.query_map([1], |row| row.get(3))?;
                    Ok(rows.collect::<rusqlite::Result<_>>()?)
                })
                .unwrap();
            assert!(!plan.is_empty());
            assert!(
                plan.iter()
                    .all(|step| step.starts_with("SEARCH") || step.contains("SUBQUERY")),
                "{sql}: {plan:?}"
            );
        }
    }
}
