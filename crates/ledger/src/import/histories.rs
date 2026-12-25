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

fn histories(most_transactions: usize, most_files: usize) -> Vec<Vec<File>> {
    let files = files(most_transactions);
    let mut all: Vec<Vec<File>> = Vec::new();
    let mut longest = vec![Vec::new()];
    for _ in 0..most_files {
        longest = longest
            .iter()
            .flat_map(|history: &Vec<File>| {
                let held = history.last().map_or(0, Vec::len);
                files
                    .iter()
                    .filter(move |file| file.len() >= held)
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

#[derive(Debug, Default)]
struct ModelLedger {
    rows: Vec<(u64, Option<String>)>,
}

impl ModelLedger {
    fn import(&mut self, file: &File) -> usize {
        let statement = statement(file);
        let lines = Line::all(&statement);
        let candidates = Candidates::load(
            &lines,
            |bank_id| {
                let at = self
                    .rows
                    .iter()
                    .position(|(_, id)| id.as_deref() == Some(bank_id));
                Ok(at.map(row_id))
            },
            |_| {
                let stored = self.rows.iter().enumerate();
                Ok(stored
                    .map(|(at, (occurrence, id))| Stored {
                        id: row_id(at),
                        occurrence: *occurrence,
                        has_bank_id: id.is_some(),
                    })
                    .collect())
            },
        )
        .unwrap();
        let matches = matching::match_lines(&lines, &candidates);
        let kept: Vec<bool> = matches
            .lines
            .iter()
            .map(|found| !matches!(found, LineMatch::AlreadyImported(_)))
            .collect();
        let renumbered = matching::renumber(&lines, &kept, &candidates).unwrap();

        for (TransactionId(row), bank_id) in matches.bank_ids_to_save {
            let stored = &mut self.rows[usize::try_from(row).unwrap()].1;
            assert_eq!(*stored, None, "a stored id was replaced");
            *stored = Some(bank_id.to_owned());
        }
        let before = self.rows.len();
        for index in (0..lines.len()).filter(|&index| kept[index]) {
            let print = renumbered
                .get(&index)
                .unwrap_or(&statement.fingerprints()[index]);
            let (_, occurrence) = print.as_str().rsplit_once('|').unwrap();
            self.rows
                .push((occurrence.parse().unwrap(), file[index].map(str::to_owned)));
        }
        self.rows.len() - before
    }
}

fn row_id(at: usize) -> TransactionId {
    TransactionId(i64::try_from(at).unwrap())
}

fn check_holds_what_the_files_describe(
    history: &[File],
    prints: impl IntoIterator<Item = u64>,
    ids: impl IntoIterator<Item = Option<String>>,
) {
    let transactions = history.iter().map(Vec::len).max().unwrap();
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

#[test]
fn every_short_history_of_whole_days_leaves_what_the_files_describe() {
    let histories = histories(3, 3);
    assert_eq!(histories.len(), 9_206);
    for history in histories {
        let mut ledger = ModelLedger::default();
        for file in &history {
            ledger.import(file);
        }
        let check = |ledger: &ModelLedger| {
            check_holds_what_the_files_describe(
                &history,
                ledger.rows.iter().map(|(occurrence, _)| *occurrence),
                ledger.rows.iter().map(|(_, id)| id.clone()),
            );
        };
        check(&ledger);
        for file in &history {
            assert_eq!(ledger.import(file), 0, "{history:?} then {file:?}");
        }
        check(&ledger);
    }
}

#[test]
fn the_database_agrees_for_every_history_of_two_transactions() {
    let currency = Currency::new("GBP").unwrap();
    let histories = histories(2, 3);
    assert_eq!(histories.len(), 774);
    let ledger = Ledger::open_in_memory().unwrap();
    for (n, history) in histories.iter().enumerate() {
        let name = format!("Account {n}");
        let account = Account::new(&name, AccountKind::Current, currency, None).unwrap();
        let account = ledger.create_account(&account).unwrap();
        let import = |file: &File| {
            let preview = ledger
                .preview_import(ImportTarget::Account(account), statement(file), "dec.csv")
                .unwrap();
            ledger.commit_import(&preview).unwrap().added()
        };
        let check = || {
            let (_, page) = ledger
                .list_transactions(
                    &crate::TransactionFilter::account(account),
                    None,
                    crate::MAX_PAGE_SIZE,
                )
                .unwrap();
            let rows = page.transactions.iter().map(|stored| &stored.transaction);
            check_holds_what_the_files_describe(
                history,
                rows.clone().map(|row| {
                    let (_, occurrence) = row.fingerprint.as_str().rsplit_once('|').unwrap();
                    occurrence.parse().unwrap()
                }),
                rows.map(|row| row.bank_transaction_id.clone()),
            );
        };
        for file in history {
            import(file);
        }
        check();
        for file in history {
            assert_eq!(import(file), 0, "{history:?} then {file:?}");
        }
        check();
    }
}
