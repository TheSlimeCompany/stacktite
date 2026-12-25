use std::collections::HashSet;

use stacktite_core::{
    Account, AccountKind, Currency, Date, Fingerprint, Money, Statement, StatementAccount,
    StatementLine,
};

use super::*;

const IDS: [&str; 3] = ["P", "Q", "R"];

type File = Vec<Option<&'static str>>;

fn files(most_transactions: usize) -> Vec<File> {
    let mut files = Vec::new();
    for held in 1..=most_transactions {
        for with_id in 0..1_u8 << held {
            let oldest_first: File = (0..held)
                .map(|i| (with_id >> i & 1 == 1).then_some(IDS[i]))
                .collect();
            if held > 1 {
                files.push(oldest_first.iter().rev().copied().collect());
            }
            files.push(oldest_first);
        }
    }
    files
}

fn with_repeats(files: Vec<File>) -> Vec<File> {
    let mut all = files.clone();
    for file in files {
        for (at, id) in file.iter().enumerate().filter(|(_, id)| id.is_some()) {
            for repeat in at + 1..=file.len() {
                let mut repeated = file.clone();
                repeated.insert(repeat, *id);
                all.push(repeated);
            }
        }
    }
    all
}

fn transactions(file: &File) -> usize {
    let ids: HashSet<&str> = file.iter().copied().flatten().collect();
    ids.len() + file.iter().filter(|id| id.is_none()).count()
}

fn histories(files: &[File], most_files: usize) -> Vec<Vec<File>> {
    let mut all: Vec<Vec<File>> = Vec::new();
    let mut longest = vec![Vec::new()];
    for _ in 0..most_files {
        longest = longest
            .iter()
            .flat_map(|history: &Vec<File>| {
                let held = history.last().map_or(0, transactions);
                files
                    .iter()
                    .filter(move |file| transactions(file) >= held)
                    .map(|file| [history.as_slice(), std::slice::from_ref(file)].concat())
            })
            .collect();
        all.extend_from_slice(&longest);
    }
    all
}

fn statement(file: &File) -> Statement {
    let currency = Currency::new("GBP").unwrap();
    let lines = file
        .iter()
        .map(|id| StatementLine {
            posted: Date::new(2026, 12, 12).unwrap(),
            amount: Money::from_minor(-450, currency),
            payee: "Costa Coffee".to_owned(),
            memo: None,
            bank_transaction_id: id.map(str::to_owned),
        })
        .collect();
    let prints = (0..file.len())
        .map(|n| Fingerprint::from_text(format!("2026-12-12|-4.50|costa coffee|{n}")))
        .collect();
    Statement::new(StatementAccount::default(), lines, prints).unwrap()
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ModelRow {
    id: TransactionId,
    occurrence: u64,
    bank_id: Option<String>,
    added_by: usize,
    bank_id_saved_by: Option<usize>,
}

#[derive(Clone, Debug, Default)]
struct ModelLedger {
    rows: Vec<ModelRow>,
    transactions: i64,
    imports: usize,
}

impl ModelLedger {
    fn of(history: &[File]) -> Self {
        let mut ledger = ModelLedger::default();
        for file in history {
            ledger.import(file);
        }
        ledger
    }

    fn import(&mut self, file: &File) -> usize {
        let import = self.imports;
        self.imports += 1;
        let statement = statement(file);
        let lines = Line::all(&statement);
        let candidates = Candidates::load(
            &lines,
            |bank_id| {
                let holder = self
                    .rows
                    .iter()
                    .find(|row| row.bank_id.as_deref() == Some(bank_id));
                Ok(holder.map(|row| row.id))
            },
            |_| {
                Ok(self
                    .rows
                    .iter()
                    .map(|row| Stored {
                        id: row.id,
                        occurrence: row.occurrence,
                        has_bank_id: row.bank_id.is_some(),
                    })
                    .collect())
            },
        )
        .unwrap();
        let matches = matching::match_lines(&lines, &candidates);
        let kept: Vec<bool> = matches
            .lines
            .iter()
            .map(|found| matches!(found, LineMatch::New | LineMatch::PossibleDuplicate(_)))
            .collect();
        let renumbered = matching::renumber(&lines, &kept, &candidates).unwrap();

        for (id, bank_id) in matches.bank_ids_to_save {
            let row = self.rows.iter_mut().find(|row| row.id == id).unwrap();
            assert_eq!(row.bank_id, None, "a stored id was replaced");
            row.bank_id = Some(bank_id.to_owned());
            row.bank_id_saved_by = Some(import);
        }
        let before = self.rows.len();
        for index in (0..lines.len()).filter(|&index| kept[index]) {
            let print = renumbered
                .get(&index)
                .unwrap_or(&statement.fingerprints()[index]);
            self.transactions += 1;
            self.rows.push(ModelRow {
                id: TransactionId(self.transactions),
                occurrence: occurrence(print),
                bank_id: file[index].map(str::to_owned),
                added_by: import,
                bank_id_saved_by: None,
            });
        }
        self.rows.len() - before
    }

    fn undo(&mut self, import: usize) {
        self.rows.retain(|row| row.added_by != import);
        for row in &mut self.rows {
            if row.bank_id_saved_by == Some(import) {
                row.bank_id = None;
                row.bank_id_saved_by = None;
            }
        }
    }

    fn held(&self) -> Vec<(u64, Option<String>)> {
        let mut held: Vec<_> = self
            .rows
            .iter()
            .map(|row| (row.occurrence, row.bank_id.clone()))
            .collect();
        held.sort_unstable();
        held
    }

    fn check(&self, history: &[File]) {
        check_holds_what_the_files_describe(
            history,
            self.rows.iter().map(|row| row.occurrence),
            self.rows.iter().map(|row| row.bank_id.clone()),
        );
    }
}

fn occurrence(print: &Fingerprint) -> u64 {
    let (_, occurrence) = print.as_str().rsplit_once('|').unwrap();
    occurrence.parse().unwrap()
}

fn check_holds_what_the_files_describe(
    history: &[File],
    prints: impl IntoIterator<Item = u64>,
    ids: impl IntoIterator<Item = Option<String>>,
) {
    let transactions = history.iter().map(transactions).max().unwrap();
    let mut prints: Vec<u64> = prints.into_iter().collect();
    assert_eq!(prints.len(), transactions, "{history:?}");
    prints.sort_unstable();
    prints.dedup();
    assert_eq!(prints.len(), transactions, "{history:?}");

    let mut stored: Vec<String> = ids.into_iter().flatten().collect();
    stored.sort_unstable();
    let mut given: Vec<&str> = history.iter().flatten().copied().flatten().collect();
    given.sort_unstable();
    given.dedup();
    assert_eq!(stored, given, "{history:?}");
}

fn check_in_the_model(histories: Vec<Vec<File>>) {
    for history in histories {
        let mut ledger = ModelLedger::of(&history);
        ledger.check(&history);
        for file in &history {
            assert_eq!(ledger.import(file), 0, "{history:?} then {file:?}");
        }
        ledger.check(&history);
    }
}

#[test]
fn every_short_history_of_whole_days_leaves_what_the_files_describe() {
    let histories = histories(&files(3), 3);
    assert_eq!(histories.len(), 9_206);
    check_in_the_model(histories);
}

#[test]
fn files_that_repeat_an_id_leave_what_they_describe() {
    let files = with_repeats(files(2));
    assert_eq!(files.len(), 23);
    check_in_the_model(histories(&files, 3));
}

fn check_undo_in_the_model(histories: &[Vec<File>]) {
    for history in histories {
        let imported = ModelLedger::of(history);
        for undone in 0..history.len() {
            let mut ledger = imported.clone();
            ledger.undo(undone);
            for row in &ledger.rows {
                let was = imported.rows.iter().find(|was| was.id == row.id).unwrap();
                assert_ne!(was.added_by, undone);
                let given_back = was.bank_id_saved_by == Some(undone);
                assert_eq!(row.bank_id.is_none(), was.bank_id.is_none() || given_back);
            }

            let mut others = history.clone();
            others.remove(undone);
            for files in [history, &others] {
                let mut ledger = ledger.clone();
                for file in files {
                    ledger.import(file);
                }
                if !files.is_empty() {
                    ledger.check(files);
                }
            }
        }
    }
}

#[test]
fn after_an_undo_the_files_imported_again_leave_what_they_describe() {
    check_undo_in_the_model(&histories(&files(3), 3));
    check_undo_in_the_model(&histories(&with_repeats(files(2)), 3));
}

#[test]
fn undoing_the_newest_import_gives_back_the_ledger_before_it_and_importing_it_again_the_one_after()
{
    for history in histories(&files(3), 3) {
        let (newest, earlier) = history.split_last().unwrap();
        let before = ModelLedger::of(earlier);
        let after = ModelLedger::of(&history);

        let mut ledger = after.clone();
        ledger.undo(earlier.len());
        assert_eq!(ledger.rows, before.rows, "{history:?}");

        ledger.import(newest);
        assert_eq!(ledger.held(), after.held(), "{history:?}");
    }
}

#[test]
fn undoing_every_import_in_any_order_leaves_nothing() {
    for history in histories(&files(2), 3) {
        for first in 0..history.len() {
            for forward in [true, false] {
                let mut order: Vec<usize> = (0..history.len()).collect();
                order.rotate_left(first);
                if !forward {
                    order.reverse();
                }
                let mut ledger = ModelLedger::of(&history);
                for import in order {
                    ledger.undo(import);
                }
                assert_eq!(ledger.rows, [], "{history:?}");
            }
        }
    }
}

#[test]
fn the_database_agrees_for_every_history_of_two_transactions() {
    let histories = histories(&files(2), 3);
    assert_eq!(histories.len(), 774);
    check_in_the_database(&histories);
}

#[test]
fn the_database_agrees_for_files_that_repeat_an_id() {
    check_in_the_database(&histories(&with_repeats(files(2)), 2));
}

#[test]
fn the_database_agrees_after_an_undo_and_after_importing_the_files_again() {
    let mut histories = histories(&files(2), 3);
    histories.extend(self::histories(&with_repeats(files(2)), 2));
    let ledger = Ledger::open_in_memory().unwrap();
    for (n, history) in histories.iter().enumerate() {
        let account = create_account(&ledger, n);
        let undone = n % history.len();
        let mut model = ModelLedger::of(history);
        let imports: Vec<ImportId> = history
            .iter()
            .map(|file| import(&ledger, account, file).import)
            .collect();
        assert_eq!(held(&ledger, account), model.held(), "{history:?}");

        let (_, listed) = ledger.list_imports(account).unwrap();
        let shown = listed
            .imports
            .iter()
            .find(|shown| shown.id == imports[undone])
            .unwrap();
        ledger.undo_import(shown.id, &shown.undo).unwrap();
        model.undo(undone);
        assert_eq!(held(&ledger, account), model.held(), "{history:?}");

        for file in history {
            import(&ledger, account, file);
            model.import(file);
            assert_eq!(held(&ledger, account), model.held(), "{history:?}");
        }
    }
}

fn create_account(ledger: &Ledger, n: usize) -> AccountId {
    let currency = Currency::new("GBP").unwrap();
    let name = format!("Account {n}");
    let account = Account::new(&name, AccountKind::Current, currency, None).unwrap();
    ledger.create_account(&account).unwrap()
}

fn import(ledger: &Ledger, account: AccountId, file: &File) -> ImportOutcome {
    let preview = ledger
        .preview_import(ImportTarget::Account(account), statement(file), "dec.csv")
        .unwrap();
    ledger.commit_import(&preview).unwrap()
}

fn held(ledger: &Ledger, account: AccountId) -> Vec<(u64, Option<String>)> {
    let filter = crate::TransactionFilter::account(account);
    let (_, page) = ledger
        .list_transactions(&filter, None, crate::MAX_PAGE_SIZE)
        .unwrap();
    let mut held: Vec<_> = page
        .transactions
        .into_iter()
        .map(|stored| stored.transaction)
        .map(|row| (occurrence(&row.fingerprint), row.bank_transaction_id))
        .collect();
    held.sort_unstable();
    held
}

fn check_in_the_database(histories: &[Vec<File>]) {
    let ledger = Ledger::open_in_memory().unwrap();
    for (n, history) in histories.iter().enumerate() {
        let account = create_account(&ledger, n);
        let check = || {
            let (prints, ids): (Vec<_>, Vec<_>) = held(&ledger, account).into_iter().unzip();
            check_holds_what_the_files_describe(history, prints, ids);
        };
        for file in history {
            import(&ledger, account, file);
        }
        check();
        for file in history {
            let added = import(&ledger, account, file).added();
            assert_eq!(added, 0, "{history:?} then {file:?}");
        }
        check();
    }
}
