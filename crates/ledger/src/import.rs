use std::collections::HashMap;

use rusqlite::{Connection, OptionalExtension, params};
use stacktite_core::{Account, CsvMapping, Currency, Statement, StatementLine, Transaction};

use crate::accounts::{AccountRow, StoredAccount, all_accounts};
use crate::csv_mappings;
use crate::rules::{RuleSet, Winner, apply};
use crate::transactions::{account_currency, insert_transactions};
use crate::{AccountId, Error, Ledger, Result, Revision, TransactionId};
use matching::{Candidates, Content, Line, Stored};

pub use undo::{AccountImports, ImportTime, SetCounts, StoredImport, UndoEffect};

mod matching;
mod undo;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ImportId(pub(crate) i64);

impl std::fmt::Display for ImportId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImportStart {
    pub accounts: Vec<StoredAccount>,
    pub last_imported: Option<AccountId>,
    pub csv_mappings: HashMap<AccountId, CsvMapping>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportSource {
    file_name: String,
    csv_mapping: Option<CsvMapping>,
}

impl ImportSource {
    pub fn file(file_name: impl Into<String>) -> Self {
        ImportSource {
            file_name: file_name.into(),
            csv_mapping: None,
        }
    }

    pub fn csv(file_name: impl Into<String>, mapping: CsvMapping) -> Self {
        ImportSource {
            file_name: file_name.into(),
            csv_mapping: Some(mapping),
        }
    }

    pub fn file_name(&self) -> &str {
        &self.file_name
    }

    pub fn csv_mapping(&self) -> Option<&CsvMapping> {
        self.csv_mapping.as_ref()
    }
}

impl From<&str> for ImportSource {
    fn from(file_name: &str) -> Self {
        ImportSource::file(file_name)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImportTarget {
    Account(AccountId),
    NewAccount(Currency),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineMatch {
    New,
    AlreadyImported(TransactionId),
    PossibleDuplicate(TransactionId),
    RepeatsLine(usize),
}

impl LineMatch {
    fn same_kind(self, other: Self) -> bool {
        std::mem::discriminant(&self) == std::mem::discriminant(&other)
    }
}

#[derive(Clone, Debug)]
enum Destination {
    Account(AccountId),
    NewAccount {
        currency: Currency,
        details: Option<Account>,
    },
}

#[derive(Clone, Debug)]
pub struct ImportPreview {
    revision: Revision,
    destination: Destination,
    statement: Statement,
    source: ImportSource,
    matches: Vec<LineMatch>,
    left_out: Vec<bool>,
}

impl ImportPreview {
    pub fn revision(&self) -> Revision {
        self.revision
    }

    pub fn target(&self) -> ImportTarget {
        match self.destination {
            Destination::Account(id) => ImportTarget::Account(id),
            Destination::NewAccount { currency, .. } => ImportTarget::NewAccount(currency),
        }
    }

    pub fn set_new_account(&mut self, account: Account) -> Result<()> {
        match &mut self.destination {
            Destination::NewAccount { currency, details } => {
                if account.currency() != *currency {
                    return Err(Error::StatementCurrency {
                        account: account.currency(),
                        statement: *currency,
                    });
                }
                *details = Some(account);
                Ok(())
            }
            Destination::Account(_) => Err(Error::NotANewAccountImport),
        }
    }

    pub fn statement(&self) -> &Statement {
        &self.statement
    }

    pub fn source(&self) -> &ImportSource {
        &self.source
    }

    pub fn matches(&self) -> &[LineMatch] {
        &self.matches
    }

    pub fn lines(&self) -> impl ExactSizeIterator<Item = (&StatementLine, LineMatch)> {
        self.statement
            .lines()
            .iter()
            .zip(self.matches.iter().copied())
    }

    pub fn new_count(&self) -> usize {
        self.count(|m| matches!(m, LineMatch::New))
    }

    pub fn already_imported_count(&self) -> usize {
        self.count(|m| matches!(m, LineMatch::AlreadyImported(_)))
    }

    pub fn possible_duplicate_count(&self) -> usize {
        self.count(|m| matches!(m, LineMatch::PossibleDuplicate(_)))
    }

    pub fn repeated_count(&self) -> usize {
        self.count(|m| matches!(m, LineMatch::RepeatsLine(_)))
    }

    fn count(&self, kind: impl Fn(LineMatch) -> bool) -> usize {
        self.matches.iter().filter(|m| kind(**m)).count()
    }

    pub fn set_left_out(&mut self, line: usize, left_out: bool) -> Result<()> {
        match self.matches.get(line) {
            Some(LineMatch::PossibleDuplicate(_)) => {
                self.left_out[line] = left_out;
                Ok(())
            }
            _ => Err(Error::NotAPossibleDuplicate { line }),
        }
    }

    pub fn is_left_out(&self, line: usize) -> bool {
        self.left_out.get(line).copied().unwrap_or(false)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineOutcome {
    Added(TransactionId),
    AlreadyImported(TransactionId),
    LeftOut(TransactionId),
    RepeatsLine(usize),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportOutcome {
    pub account: AccountId,
    pub import: ImportId,
    pub lines: Vec<LineOutcome>,
    pub set_by_rules: usize,
}

impl ImportOutcome {
    pub fn added(&self) -> usize {
        self.lines
            .iter()
            .filter(|line| matches!(line, LineOutcome::Added(_)))
            .count()
    }

    pub fn skipped(&self) -> usize {
        self.lines.len() - self.added()
    }
}

const BY_BANK_TRANSACTION_ID: &str = "SELECT id FROM transactions
     WHERE account_id = ?1 AND bank_transaction_id = ?2
     ORDER BY id
     LIMIT 1";

const BY_FINGERPRINT: &str = "SELECT id, bank_transaction_id IS NOT NULL FROM transactions
     WHERE account_id = ?1 AND fingerprint = ?2";

const WITH_STEM: &str = "SELECT id, bank_transaction_id IS NOT NULL, fingerprint FROM transactions
     WHERE account_id = ?1 AND fingerprint > ?2 AND fingerprint < ?3";

const SAVE_BANK_TRANSACTION_ID: &str = "UPDATE transactions
     SET bank_transaction_id = ?2, bank_id_saved_by = ?3
     WHERE id = ?1 AND bank_transaction_id IS NULL";

impl Ledger {
    pub fn import_start(&self) -> Result<(Revision, ImportStart)> {
        self.read_with_revision(|conn| {
            Ok(ImportStart {
                accounts: all_accounts(conn)?,
                last_imported: last_imported_account(conn)?,
                csv_mappings: csv_mappings::all(conn)?,
            })
        })
    }

    pub fn preview_import(
        &self,
        target: ImportTarget,
        statement: Statement,
        source: impl Into<ImportSource>,
    ) -> Result<ImportPreview> {
        let (revision, destination, matches) = match target {
            ImportTarget::Account(account) => {
                let lines = Line::all(&statement);
                let (revision, candidates) = self.read_with_revision(|conn| {
                    check_currency(conn, account, &statement)?;
                    load_candidates(conn, account, &lines)
                })?;
                let matches = matching::match_lines(&lines, &candidates).lines;
                (revision, Destination::Account(account), matches)
            }
            ImportTarget::NewAccount(currency) => {
                if let Some(found) = statement.currency()
                    && found != currency
                {
                    return Err(Error::StatementCurrency {
                        account: currency,
                        statement: found,
                    });
                }
                let destination = Destination::NewAccount {
                    currency,
                    details: None,
                };
                let lines = Line::all(&statement);
                let matches = matching::match_lines(&lines, &Candidates::default()).lines;
                (self.revision()?, destination, matches)
            }
        };
        let left_out = vec![false; matches.len()];
        Ok(ImportPreview {
            revision,
            destination,
            statement,
            source: source.into(),
            matches,
            left_out,
        })
    }

    pub fn commit_import(&self, preview: &ImportPreview) -> Result<ImportOutcome> {
        let into = match &preview.destination {
            Destination::Account(id) => CommitInto::Account(*id),
            Destination::NewAccount {
                details: Some(account),
                ..
            } => CommitInto::NewAccount(AccountRow::new(account)),
            Destination::NewAccount { details: None, .. } => {
                return Err(Error::NewAccountNotGiven);
            }
        };
        let statement = &preview.statement;
        let prepared = Prepared::new(statement);
        let rules = self.read(RuleSet::load)?;
        let held_in = match into {
            CommitInto::Account(id) => Some(id),
            CommitInto::NewAccount(_) => None,
        };
        let winners = rules.winners(held_in, statement);
        self.write(move |tx| {
            let account = match into {
                CommitInto::Account(id) => {
                    check_currency(tx, id, statement)?;
                    id
                }
                CommitInto::NewAccount(row) => row.insert(tx)?,
            };
            let rules_now = RuleSet::load(tx)?;
            let winners = if rules_now == rules {
                winners
            } else {
                rules_now.winners(Some(account), statement)
            };
            commit_lines(
                tx,
                account,
                &preview.matches,
                &preview.left_out,
                prepared,
                &winners,
                &preview.source,
            )
        })
    }
}

fn last_imported_account(conn: &Connection) -> Result<Option<AccountId>> {
    Ok(conn
        .query_row(
            "SELECT account_id FROM imports ORDER BY id DESC LIMIT 1",
            [],
            |row| row.get(0),
        )
        .optional()?
        .map(AccountId))
}

enum CommitInto<'a> {
    Account(AccountId),
    NewAccount(AccountRow<'a>),
}

struct Prepared<'a> {
    lines: Vec<Line<'a>>,
    oldest_first: Vec<(usize, Transaction)>,
}

impl<'a> Prepared<'a> {
    fn new(statement: &'a Statement) -> Self {
        let oldest_first = statement
            .indices_oldest_first()
            .map(|index| {
                let line = &statement.lines()[index];
                let print = &statement.fingerprints()[index];
                (index, Transaction::from_statement_line(line, print))
            })
            .collect();
        Prepared {
            lines: Line::all(statement),
            oldest_first,
        }
    }
}

fn commit_lines(
    tx: &rusqlite::Transaction<'_>,
    account: AccountId,
    expected: &[LineMatch],
    left_out: &[bool],
    prepared: Prepared<'_>,
    winners: &[Winner],
    source: &ImportSource,
) -> Result<ImportOutcome> {
    let Prepared {
        lines,
        oldest_first,
    } = prepared;
    let candidates = load_candidates(tx, account, &lines)?;
    let matches = matching::match_lines(&lines, &candidates);
    let found = matches.lines;
    let changed = found
        .iter()
        .zip(expected)
        .any(|(now, then)| !now.same_kind(*then) && !matches!(now, LineMatch::AlreadyImported(_)));
    if changed {
        return Err(Error::ImportPreviewOutdated);
    }
    let kept: Vec<bool> = found
        .iter()
        .zip(left_out)
        .map(|(found, &left_out)| match found {
            LineMatch::New => true,
            LineMatch::PossibleDuplicate(_) => !left_out,
            LineMatch::AlreadyImported(_) | LineMatch::RepeatsLine(_) => false,
        })
        .collect();
    let mut renumbered = matching::renumber(&lines, &kept, &candidates)?;
    let added = kept.iter().filter(|&&kept| kept).count();
    let import = record_import(tx, account, &source.file_name, added, found.len() - added)?;
    save_bank_ids(tx, import, &matches.bank_ids_to_save)?;
    if let Some(mapping) = &source.csv_mapping {
        csv_mappings::save(tx, account, mapping)?;
    }
    let (indices, rows): (Vec<usize>, Vec<Transaction>) = oldest_first
        .into_iter()
        .filter(|(index, _)| kept[*index])
        .map(|(index, mut row)| {
            if let Some(print) = renumbered.remove(&index) {
                row.fingerprint = print;
            }
            (index, row)
        })
        .unzip();
    let ids = insert_transactions(tx, account, Some(import), &rows)?;

    let mut stored = vec![None; found.len()];
    let mut set_by_rules = 0;
    for (index, id) in indices.into_iter().zip(ids) {
        stored[index] = Some(id);
        if winners[index].is_some() {
            apply(tx, id, winners[index])?;
            set_by_rules += 1;
        }
    }
    let lines = found
        .iter()
        .zip(stored)
        .map(|(found, stored)| match (found, stored) {
            (_, Some(id)) => LineOutcome::Added(id),
            (LineMatch::AlreadyImported(id), None) => LineOutcome::AlreadyImported(*id),
            (LineMatch::PossibleDuplicate(id), None) => LineOutcome::LeftOut(*id),
            (LineMatch::RepeatsLine(first), None) => LineOutcome::RepeatsLine(*first),
            (LineMatch::New, None) => unreachable!("every new line is kept and stored"),
        })
        .collect();
    Ok(ImportOutcome {
        account,
        import,
        lines,
        set_by_rules,
    })
}

fn check_currency(conn: &Connection, account: AccountId, statement: &Statement) -> Result<()> {
    let expected = account_currency(conn, account)?;
    match statement.currency() {
        Some(found) if found != expected => Err(Error::StatementCurrency {
            account: expected,
            statement: found,
        }),
        _ => Ok(()),
    }
}

fn load_candidates<'a>(
    conn: &Connection,
    account: AccountId,
    lines: &[Line<'a>],
) -> Result<Candidates<'a>> {
    let mut by_bank_transaction_id = conn.prepare_cached(BY_BANK_TRANSACTION_ID)?;
    let mut by_fingerprint = conn.prepare_cached(BY_FINGERPRINT)?;
    let mut with_stem = conn.prepare_cached(WITH_STEM)?;
    Candidates::load(
        lines,
        |bank_id| {
            Ok(by_bank_transaction_id
                .query_row(params![account.0, bank_id], |row| row.get(0))
                .optional()?
                .map(TransactionId))
        },
        |content| {
            let mut stored = Vec::new();
            match content {
                Content::Numbered(stem) => {
                    let prefix = format!("{stem}|");
                    let mut rows =
                        with_stem.query(params![account.0, prefix, format!("{stem}}}")])?;
                    while let Some(row) = rows.next()? {
                        let text: String = row.get(2)?;
                        if let Some(occurrence) = text
                            .strip_prefix(&prefix)
                            .and_then(matching::parse_occurrence)
                        {
                            stored.push(Stored {
                                id: TransactionId(row.get(0)?),
                                occurrence,
                                has_bank_id: row.get(1)?,
                            });
                        }
                    }
                }
                Content::Unnumbered(text) => {
                    let mut rows = by_fingerprint.query(params![account.0, text])?;
                    while let Some(row) = rows.next()? {
                        stored.push(Stored {
                            id: TransactionId(row.get(0)?),
                            occurrence: 0,
                            has_bank_id: row.get(1)?,
                        });
                    }
                }
            }
            Ok(stored)
        },
    )
}

fn save_bank_ids(
    conn: &Connection,
    import: ImportId,
    bank_ids: &[(TransactionId, &str)],
) -> Result<()> {
    let mut save = conn.prepare_cached(SAVE_BANK_TRANSACTION_ID)?;
    for (id, bank_id) in bank_ids {
        save.execute(params![id.0, bank_id, import.0])?;
    }
    Ok(())
}

fn record_import(
    conn: &Connection,
    account: AccountId,
    file_name: &str,
    added: usize,
    skipped: usize,
) -> Result<ImportId> {
    let count = |n: usize| i64::try_from(n).expect("a statement holds fewer than i64::MAX lines");
    conn.execute(
        "INSERT INTO imports (account_id, imported_at, file_name, added, skipped)
         VALUES (?1, strftime('%Y-%m-%dT%H:%M:%SZ', 'now'), ?2, ?3, ?4)",
        params![account.0, file_name, count(added), count(skipped)],
    )?;
    Ok(ImportId(conn.last_insert_rowid()))
}

#[cfg(test)]
mod histories;

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use stacktite_core::{
        Account, AccountKind, AmountColumns, CsvDelimiter, Currency, Date, DateOrder,
        DecimalSeparator, Fingerprint, Money, MoneyOut, StatementAccount, StatementLine,
    };

    use super::*;
    use crate::{StoredTransaction, TempLedger};

    fn currency(code: &str) -> Currency {
        Currency::new(code).unwrap()
    }

    pub(super) fn create_account(ledger: &Ledger, name: &str, code: &str) -> AccountId {
        let account = Account::new(name, AccountKind::Current, currency(code), None).unwrap();
        ledger.create_account(&account).unwrap()
    }

    fn day(n: u8) -> Date {
        Date::new(2026, 12, n).unwrap()
    }

    pub(super) fn line(n: u8, minor: i64, payee: &str, bank_id: Option<&str>) -> StatementLine {
        StatementLine {
            posted: day(n),
            amount: Money::from_minor(minor, currency("GBP")),
            payee: payee.to_owned(),
            memo: None,
            bank_transaction_id: bank_id.map(str::to_owned),
        }
    }

    fn with_memo(line: StatementLine, memo: &str) -> StatementLine {
        StatementLine {
            memo: Some(memo.to_owned()),
            ..line
        }
    }

    pub(super) fn statement(lines: Vec<StatementLine>) -> Statement {
        let mut seen: HashMap<String, u64> = HashMap::new();
        let prints = lines
            .iter()
            .map(|line| {
                let stem = format!(
                    "{}|{}|{}",
                    line.posted.to_iso_string(),
                    line.amount.to_decimal_string(),
                    line.payee.to_lowercase()
                );
                let count = seen.entry(stem.clone()).or_insert(0);
                let print = Fingerprint::from_text(format!("{stem}|{count}"));
                *count += 1;
                print
            })
            .collect();
        Statement::new(StatementAccount::default(), lines, prints).unwrap()
    }

    pub(super) fn import(
        ledger: &Ledger,
        account: AccountId,
        lines: Vec<StatementLine>,
    ) -> ImportOutcome {
        let preview = ledger
            .preview_import(
                ImportTarget::Account(account),
                statement(lines),
                "statement.csv",
            )
            .unwrap();
        ledger.commit_import(&preview).unwrap()
    }

    pub(super) fn stored(ledger: &Ledger, account: AccountId) -> Vec<StoredTransaction> {
        let (_, page) = ledger
            .list_transactions(
                &crate::TransactionFilter::account(account),
                None,
                crate::MAX_PAGE_SIZE,
            )
            .unwrap();
        assert!(page.next.is_none(), "more than one page");
        page.transactions
    }

    pub(super) fn prints(ledger: &Ledger, account: AccountId) -> Vec<(String, Option<String>)> {
        let mut found: Vec<_> = stored(ledger, account)
            .into_iter()
            .map(|s| {
                (
                    s.transaction.fingerprint.as_str().to_owned(),
                    s.transaction.bank_transaction_id,
                )
            })
            .collect();
        found.sort();
        found
    }

    pub(super) fn import_rows(ledger: &Ledger) -> i64 {
        ledger
            .read(|conn| Ok(conn.query_row("SELECT count(*) FROM imports", [], |row| row.get(0))?))
            .unwrap()
    }

    pub(super) fn last_imported(ledger: &Ledger) -> Option<AccountId> {
        ledger.import_start().unwrap().1.last_imported
    }

    pub(super) fn kinds(matches: &[LineMatch]) -> Vec<&'static str> {
        matches
            .iter()
            .map(|m| match m {
                LineMatch::New => "new",
                LineMatch::AlreadyImported(_) => "already",
                LineMatch::PossibleDuplicate(_) => "possible",
                LineMatch::RepeatsLine(_) => "repeats",
            })
            .collect()
    }

    fn outcomes(outcome: &ImportOutcome) -> Vec<&'static str> {
        outcome
            .lines
            .iter()
            .map(|line| match line {
                LineOutcome::Added(_) => "added",
                LineOutcome::AlreadyImported(_) => "already",
                LineOutcome::LeftOut(_) => "left out",
                LineOutcome::RepeatsLine(_) => "repeats",
            })
            .collect()
    }

    pub(super) fn some(id: &str) -> Option<String> {
        Some(id.to_owned())
    }

    #[test]
    fn previewing_changes_nothing() {
        let file = TempLedger::new();
        for ledger in [file.ledger.clone(), Ledger::open_in_memory().unwrap()] {
            let account = create_account(&ledger, "Everyday", "GBP");
            import(
                &ledger,
                account,
                vec![
                    line(1, -450, "Costa", Some("A")),
                    line(3, -900, "Cinema", None),
                ],
            );
            let before = ledger.revision().unwrap();
            let transactions = stored(&ledger, account);

            let preview = ledger
                .preview_import(
                    ImportTarget::Account(account),
                    statement(vec![
                        line(1, -450, "Costa", Some("B")),
                        line(2, -300, "Bakery", None),
                        line(3, -900, "Cinema", Some("C")),
                    ]),
                    "statement.csv",
                )
                .unwrap();

            assert_eq!(kinds(preview.matches()), ["possible", "new", "already"]);
            assert_eq!(preview.revision(), before);
            assert_eq!(ledger.revision().unwrap(), before);
            assert_eq!(stored(&ledger, account), transactions);
            assert_eq!(import_rows(&ledger), 1);
        }
    }

    #[test]
    fn commits_every_line_of_a_first_import_oldest_first() {
        let ledger = Ledger::open_in_memory().unwrap();
        let account = create_account(&ledger, "Everyday", "GBP");
        let lines = vec![
            line(3, -100, "Rent", None),
            line(2, -200, "Dinner", None),
            line(2, -300, "Lunch", None),
            line(1, -400, "Bus", None),
        ];
        let preview = ledger
            .preview_import(
                ImportTarget::Account(account),
                statement(lines.clone()),
                "statement.csv",
            )
            .unwrap();
        assert_eq!(preview.new_count(), 4);
        assert_eq!(preview.already_imported_count(), 0);
        assert_eq!(preview.possible_duplicate_count(), 0);
        assert_eq!(preview.target(), ImportTarget::Account(account));
        assert_eq!(preview.statement().lines(), lines.as_slice());
        assert!(preview.lines().all(|(_, m)| m == LineMatch::New));

        let outcome = ledger.commit_import(&preview).unwrap();

        assert_eq!(outcome.added(), 4);
        assert_eq!(outcome.skipped(), 0);
        let payees: Vec<_> = stored(&ledger, account)
            .into_iter()
            .map(|s| s.transaction.payee)
            .collect();
        assert_eq!(payees, ["Rent", "Dinner", "Lunch", "Bus"]);
        for (line, outcome) in lines.iter().zip(&outcome.lines) {
            let LineOutcome::Added(id) = outcome else {
                panic!("{outcome:?}")
            };
            let stored = stored(&ledger, account);
            let row = stored.iter().find(|s| s.id == *id).unwrap();
            assert_eq!(row.transaction.payee, line.payee);
        }
    }

    #[test]
    fn committing_the_same_statement_twice_adds_its_transactions_once() {
        let file = TempLedger::new();
        for ledger in [file.ledger.clone(), Ledger::open_in_memory().unwrap()] {
            let account = create_account(&ledger, "Everyday", "GBP");
            let lines = vec![
                line(1, -450, "Costa", Some("A")),
                line(1, -450, "Costa", None),
                line(2, 10_000, "Salary", None),
            ];
            let first = ledger
                .preview_import(
                    ImportTarget::Account(account),
                    statement(lines.clone()),
                    "statement.csv",
                )
                .unwrap();
            let committed = ledger.commit_import(&first).unwrap();
            assert_eq!(committed.added(), 3);

            let again = ledger
                .preview_import(
                    ImportTarget::Account(account),
                    statement(lines),
                    "statement.csv",
                )
                .unwrap();
            assert_eq!(kinds(again.matches()), ["already"; 3]);
            for preview in [&again, &first] {
                let outcome = ledger.commit_import(preview).unwrap();
                assert_eq!(outcomes(&outcome), ["already"; 3]);
                assert_eq!(outcome.added(), 0);
                assert_eq!(outcome.skipped(), 3);
                let ids: Vec<_> = committed
                    .lines
                    .iter()
                    .map(|line| match line {
                        LineOutcome::Added(id) => LineOutcome::AlreadyImported(*id),
                        other => panic!("{other:?}"),
                    })
                    .collect();
                assert_eq!(outcome.lines, ids);
            }
            assert_eq!(stored(&ledger, account).len(), 3);
            assert_eq!(import_rows(&ledger), 3);
        }
    }

    #[test]
    fn committing_an_overlapping_file_adds_only_the_new_lines() {
        let ledger = Ledger::open_in_memory().unwrap();
        let account = create_account(&ledger, "Everyday", "GBP");
        import(
            &ledger,
            account,
            vec![
                line(1, -100, "Bus", None),
                line(2, -200, "Bakery", None),
                line(3, -300, "Cinema", None),
            ],
        );

        let outcome = import(
            &ledger,
            account,
            vec![
                line(2, -200, "Bakery", None),
                line(3, -300, "Cinema", None),
                line(4, -400, "Grocer", None),
            ],
        );

        assert_eq!(outcomes(&outcome), ["already", "already", "added"]);
        assert_eq!(
            prints(&ledger, account),
            [
                ("2026-12-01|-1.00|bus|0".to_owned(), None),
                ("2026-12-02|-2.00|bakery|0".to_owned(), None),
                ("2026-12-03|-3.00|cinema|0".to_owned(), None),
                ("2026-12-04|-4.00|grocer|0".to_owned(), None),
            ]
        );
    }

    #[test]
    fn a_line_with_a_stored_bank_id_is_already_imported_whatever_its_fingerprint() {
        let ledger = Ledger::open_in_memory().unwrap();
        let account = create_account(&ledger, "Everyday", "GBP");
        let first = import(
            &ledger,
            account,
            vec![
                line(1, -450, "Costa", Some("A")),
                line(2, -450, "Costa", Some("B")),
            ],
        );
        let LineOutcome::Added(a) = first.lines[0] else {
            panic!()
        };

        let preview = ledger
            .preview_import(
                ImportTarget::Account(account),
                statement(vec![
                    line(1, -450, "COSTA COFFEE LTD", Some("A")),
                    line(2, -450, "Costa", Some("A")),
                ]),
                "statement.csv",
            )
            .unwrap();

        assert_eq!(
            preview.matches(),
            [LineMatch::AlreadyImported(a), LineMatch::AlreadyImported(a)]
        );
    }

    #[test]
    fn a_line_with_a_stored_fingerprint_is_already_imported_when_either_has_no_bank_id() {
        for (stored_id, line_id) in [(None, Some("B")), (Some("A"), None), (None, None)] {
            let ledger = Ledger::open_in_memory().unwrap();
            let account = create_account(&ledger, "Everyday", "GBP");
            let first = import(&ledger, account, vec![line(1, -450, "Costa", stored_id)]);
            let LineOutcome::Added(id) = first.lines[0] else {
                panic!()
            };

            let outcome = import(&ledger, account, vec![line(1, -450, "Costa", line_id)]);

            assert_eq!(
                outcome.lines,
                [LineOutcome::AlreadyImported(id)],
                "stored {stored_id:?}, line {line_id:?}"
            );
            assert_eq!(stored(&ledger, account).len(), 1);
        }
    }

    #[test]
    fn a_kept_possible_duplicate_is_stored_with_the_next_free_occurrence() {
        let ledger = Ledger::open_in_memory().unwrap();
        let account = create_account(&ledger, "Everyday", "GBP");
        let first = import(&ledger, account, vec![line(1, -450, "Costa", Some("A"))]);
        let LineOutcome::Added(a) = first.lines[0] else {
            panic!()
        };

        let preview = ledger
            .preview_import(
                ImportTarget::Account(account),
                statement(vec![line(1, -450, "Costa", Some("B"))]),
                "statement.csv",
            )
            .unwrap();
        assert_eq!(preview.matches(), [LineMatch::PossibleDuplicate(a)]);
        assert_eq!(preview.possible_duplicate_count(), 1);
        assert!(!preview.is_left_out(0));

        let outcome = ledger.commit_import(&preview).unwrap();

        assert_eq!(outcomes(&outcome), ["added"]);
        assert_eq!(
            prints(&ledger, account),
            [
                ("2026-12-01|-4.50|costa|0".to_owned(), some("A")),
                ("2026-12-01|-4.50|costa|1".to_owned(), some("B")),
            ]
        );
    }

    #[test]
    fn a_possible_duplicate_left_out_stores_nothing() {
        let ledger = Ledger::open_in_memory().unwrap();
        let account = create_account(&ledger, "Everyday", "GBP");
        let first = import(&ledger, account, vec![line(1, -450, "Costa", Some("A"))]);
        let LineOutcome::Added(a) = first.lines[0] else {
            panic!()
        };
        let mut preview = ledger
            .preview_import(
                ImportTarget::Account(account),
                statement(vec![
                    line(1, -450, "Costa", Some("B")),
                    line(2, -100, "Bus", None),
                ]),
                "statement.csv",
            )
            .unwrap();

        preview.set_left_out(0, true).unwrap();
        assert!(preview.is_left_out(0));
        let outcome = ledger.commit_import(&preview).unwrap();

        assert_eq!(
            outcome.lines[0],
            LineOutcome::LeftOut(a),
            "{:?}",
            outcome.lines
        );
        assert_eq!(outcome.added(), 1);
        assert_eq!(outcome.skipped(), 1);
        assert_eq!(
            prints(&ledger, account),
            [
                ("2026-12-01|-4.50|costa|0".to_owned(), some("A")),
                ("2026-12-02|-1.00|bus|0".to_owned(), None),
            ]
        );
    }

    #[test]
    fn a_possible_duplicate_left_out_can_be_kept_again() {
        let ledger = Ledger::open_in_memory().unwrap();
        let account = create_account(&ledger, "Everyday", "GBP");
        import(&ledger, account, vec![line(1, -450, "Costa", Some("A"))]);
        let mut preview = ledger
            .preview_import(
                ImportTarget::Account(account),
                statement(vec![line(1, -450, "Costa", Some("B"))]),
                "statement.csv",
            )
            .unwrap();

        preview.set_left_out(0, true).unwrap();
        preview.set_left_out(0, false).unwrap();

        assert!(!preview.is_left_out(0));
        let outcome = ledger.commit_import(&preview).unwrap();
        assert_eq!(outcomes(&outcome), ["added"]);
    }

    #[test]
    fn only_a_possible_duplicate_can_be_left_out() {
        let ledger = Ledger::open_in_memory().unwrap();
        let account = create_account(&ledger, "Everyday", "GBP");
        import(&ledger, account, vec![line(1, -450, "Costa", None)]);
        let mut preview = ledger
            .preview_import(
                ImportTarget::Account(account),
                statement(vec![
                    line(1, -450, "Costa", None),
                    line(2, -100, "Bus", None),
                ]),
                "statement.csv",
            )
            .unwrap();

        for line in [0, 1, 2, usize::MAX] {
            let result = preview.set_left_out(line, true);
            assert!(
                matches!(result, Err(Error::NotAPossibleDuplicate { line: l }) if l == line),
                "{line}: {result:?}"
            );
            assert!(!preview.is_left_out(line));
        }
        let outcome = ledger.commit_import(&preview).unwrap();
        assert_eq!(outcomes(&outcome), ["already", "added"]);
    }

    #[test]
    fn the_next_free_occurrence_skips_indices_the_account_and_the_import_hold() {
        let ledger = Ledger::open_in_memory().unwrap();
        let account = create_account(&ledger, "Everyday", "GBP");
        import(
            &ledger,
            account,
            vec![
                line(1, -450, "Costa", Some("A")),
                line(1, -450, "Costa", Some("A2")),
            ],
        );

        let outcome = import(
            &ledger,
            account,
            vec![
                line(1, -450, "Costa", Some("B")),
                line(1, -450, "Costa", Some("C")),
                line(1, -450, "Costa", Some("D")),
            ],
        );

        assert_eq!(outcomes(&outcome), ["added"; 3]);
        assert_eq!(
            prints(&ledger, account),
            [
                ("2026-12-01|-4.50|costa|0".to_owned(), some("A")),
                ("2026-12-01|-4.50|costa|1".to_owned(), some("A2")),
                ("2026-12-01|-4.50|costa|2".to_owned(), some("D")),
                ("2026-12-01|-4.50|costa|3".to_owned(), some("B")),
                ("2026-12-01|-4.50|costa|4".to_owned(), some("C")),
            ]
        );
    }

    #[test]
    fn the_next_free_occurrence_fills_a_gap_and_ignores_other_payees() {
        let ledger = Ledger::open_in_memory().unwrap();
        let account = create_account(&ledger, "Everyday", "GBP");
        ledger
            .write(|tx| {
                let row = |print: &str, id: &str| {
                    Transaction::from_statement_line(
                        &line(1, -450, "Costa", Some(id)),
                        &Fingerprint::from_text(print.to_owned()),
                    )
                };
                insert_transactions(
                    tx,
                    account,
                    None,
                    &[
                        row("2026-12-01|-4.50|costa|0", "A"),
                        row("2026-12-01|-4.50|costa|2", "A2"),
                        row("2026-12-01|-4.50|costa coffee|1", "X"),
                        row("2026-12-01|-4.50|costa\\|x|1", "Y"),
                    ],
                )
            })
            .unwrap();

        import(&ledger, account, vec![line(1, -450, "Costa", Some("B"))]);

        assert!(
            prints(&ledger, account).contains(&("2026-12-01|-4.50|costa|1".to_owned(), some("B"))),
            "{:?}",
            prints(&ledger, account)
        );
    }

    #[test]
    fn possible_duplicates_are_numbered_within_their_own_account() {
        let ledger = Ledger::open_in_memory().unwrap();
        let everyday = create_account(&ledger, "Everyday", "GBP");
        let savings = create_account(&ledger, "Savings", "GBP");
        import(
            &ledger,
            savings,
            vec![
                line(1, -450, "Costa", Some("S")),
                line(1, -450, "Costa", Some("S2")),
            ],
        );
        import(&ledger, everyday, vec![line(1, -450, "Costa", Some("A"))]);

        import(&ledger, everyday, vec![line(1, -450, "Costa", Some("B"))]);

        assert_eq!(
            prints(&ledger, everyday),
            [
                ("2026-12-01|-4.50|costa|0".to_owned(), some("A")),
                ("2026-12-01|-4.50|costa|1".to_owned(), some("B")),
            ]
        );
    }

    #[test]
    fn a_day_split_across_two_files_keeps_both_coffees() {
        let ledger = Ledger::open_in_memory().unwrap();
        let account = create_account(&ledger, "Everyday", "GBP");
        import(
            &ledger,
            account,
            vec![line(12, -450, "Costa", Some("A-9am"))],
        );

        let preview = ledger
            .preview_import(
                ImportTarget::Account(account),
                statement(vec![line(12, -450, "Costa", Some("B-3pm"))]),
                "statement.csv",
            )
            .unwrap();
        assert_eq!(kinds(preview.matches()), ["possible"]);
        ledger.commit_import(&preview).unwrap();

        assert_eq!(
            prints(&ledger, account),
            [
                ("2026-12-12|-4.50|costa|0".to_owned(), some("A-9am")),
                ("2026-12-12|-4.50|costa|1".to_owned(), some("B-3pm")),
            ]
        );
        let balance: i64 = stored(&ledger, account)
            .iter()
            .map(|s| s.transaction.amount.minor())
            .sum();
        assert_eq!(balance, -900);
    }

    #[test]
    fn a_day_split_across_two_files_without_ids_matches_the_second_coffee_to_the_first() {
        let ledger = Ledger::open_in_memory().unwrap();
        let account = create_account(&ledger, "Everyday", "GBP");
        import(&ledger, account, vec![line(12, -450, "Costa", None)]);

        let outcome = import(&ledger, account, vec![line(12, -450, "Costa", None)]);

        assert_eq!(outcomes(&outcome), ["already"]);
        assert_eq!(stored(&ledger, account).len(), 1);
    }

    #[test]
    fn identical_lines_in_a_different_order_are_each_stored_once() {
        let ledger = Ledger::open_in_memory().unwrap();
        let account = create_account(&ledger, "Everyday", "GBP");
        let x = with_memo(line(12, -450, "Costa", Some("X")), "flat white");
        let y = with_memo(line(12, -450, "Costa", Some("Y")), "espresso");
        let first = import(&ledger, account, vec![x.clone()]);
        let LineOutcome::Added(x_id) = first.lines[0] else {
            panic!()
        };

        let preview = ledger
            .preview_import(
                ImportTarget::Account(account),
                statement(vec![y, x]),
                "statement.csv",
            )
            .unwrap();
        assert_eq!(
            preview.matches(),
            [LineMatch::New, LineMatch::AlreadyImported(x_id)]
        );
        ledger.commit_import(&preview).unwrap();

        let mut rows: Vec<_> = stored(&ledger, account)
            .into_iter()
            .map(|s| {
                (
                    s.transaction.memo.unwrap(),
                    s.transaction.fingerprint.as_str().to_owned(),
                )
            })
            .collect();
        rows.sort();
        assert_eq!(
            rows,
            [
                ("espresso".to_owned(), "2026-12-12|-4.50|costa|1".to_owned()),
                (
                    "flat white".to_owned(),
                    "2026-12-12|-4.50|costa|0".to_owned()
                ),
            ]
        );
    }

    #[test]
    fn a_second_coffee_without_an_id_listed_before_the_stored_one_is_added() {
        let ledger = Ledger::open_in_memory().unwrap();
        let account = create_account(&ledger, "Everyday", "GBP");
        import(&ledger, account, vec![line(12, -450, "Costa", Some("P"))]);

        let outcome = import(
            &ledger,
            account,
            vec![
                line(12, -450, "Costa", None),
                line(12, -450, "Costa", Some("P")),
            ],
        );

        assert_eq!(outcomes(&outcome), ["added", "already"]);
        assert_eq!(
            prints(&ledger, account),
            [
                ("2026-12-12|-4.50|costa|0".to_owned(), some("P")),
                ("2026-12-12|-4.50|costa|1".to_owned(), None),
            ]
        );
    }

    #[test]
    fn two_coffees_listed_in_either_order_after_a_file_without_ids_are_counted_once() {
        let ledger = Ledger::open_in_memory().unwrap();
        let account = create_account(&ledger, "Everyday", "GBP");
        let p = line(12, -450, "Costa", Some("P"));
        let q = line(12, -450, "Costa", Some("Q"));
        import(&ledger, account, vec![line(12, -450, "Costa", None)]);

        let second = import(&ledger, account, vec![p.clone(), q.clone()]);
        let third = import(&ledger, account, vec![q, p]);

        assert_eq!(outcomes(&second), ["already", "added"]);
        assert_eq!(outcomes(&third), ["already", "already"]);
        assert_eq!(
            prints(&ledger, account),
            [
                ("2026-12-12|-4.50|costa|0".to_owned(), some("P")),
                ("2026-12-12|-4.50|costa|1".to_owned(), some("Q")),
            ]
        );
    }

    #[test]
    fn a_line_with_an_id_saves_it_on_the_transaction_without_one_and_changes_nothing_else() {
        let ledger = Ledger::open_in_memory().unwrap();
        let account = create_account(&ledger, "Everyday", "GBP");
        import(
            &ledger,
            account,
            vec![with_memo(line(1, -450, "Costa", None), "flat white")],
        );
        ledger
            .write(|tx| {
                Ok(tx.execute(
                    "UPDATE transactions SET category_id = (SELECT min(id) FROM categories)",
                    [],
                )?)
            })
            .unwrap();
        let import_of = || -> i64 {
            ledger
                .read(|conn| {
                    Ok(conn.query_row("SELECT import_id FROM transactions", [], |row| row.get(0))?)
                })
                .unwrap()
        };
        let mut expected = stored(&ledger, account);
        assert!(expected[0].category.is_some());
        let first_import = import_of();

        let outcome = import(
            &ledger,
            account,
            vec![with_memo(line(1, -450, "COSTA", Some("A")), "espresso")],
        );

        assert_eq!(
            outcome.lines,
            [LineOutcome::AlreadyImported(expected[0].id)]
        );
        expected[0].transaction.bank_transaction_id = some("A");
        assert_eq!(stored(&ledger, account), expected);
        assert_eq!(import_of(), first_import);

        let renamed = import(
            &ledger,
            account,
            vec![line(1, -450, "Costa Coffee Ltd", Some("A"))],
        );
        assert_eq!(outcomes(&renamed), ["already"]);
    }

    #[test]
    fn a_stored_bank_id_is_never_replaced() {
        for (line_id, left_out) in [(None, false), (Some("B"), false), (Some("B"), true)] {
            let ledger = Ledger::open_in_memory().unwrap();
            let account = create_account(&ledger, "Everyday", "GBP");
            import(&ledger, account, vec![line(1, -450, "Costa", Some("A"))]);
            let mut preview = ledger
                .preview_import(
                    ImportTarget::Account(account),
                    statement(vec![line(1, -450, "Costa", line_id)]),
                    "statement.csv",
                )
                .unwrap();
            if left_out {
                preview.set_left_out(0, true).unwrap();
            }
            ledger.commit_import(&preview).unwrap();

            assert_eq!(
                prints(&ledger, account)[0],
                ("2026-12-01|-4.50|costa|0".to_owned(), some("A")),
                "{line_id:?}, left out: {left_out}"
            );
        }
    }

    #[test]
    fn lines_with_ids_take_transactions_without_one_before_lines_without_ids_do() {
        let ledger = Ledger::open_in_memory().unwrap();
        let account = create_account(&ledger, "Everyday", "GBP");
        import(
            &ledger,
            account,
            vec![
                line(1, -450, "Costa", Some("A")),
                line(1, -450, "Costa", None),
            ],
        );

        let outcome = import(
            &ledger,
            account,
            vec![
                line(1, -450, "Costa", None),
                line(1, -450, "Costa", Some("B")),
            ],
        );

        assert_eq!(outcomes(&outcome), ["already", "already"]);
        assert_eq!(
            prints(&ledger, account),
            [
                ("2026-12-01|-4.50|costa|0".to_owned(), some("A")),
                ("2026-12-01|-4.50|costa|1".to_owned(), some("B")),
            ]
        );
    }

    #[test]
    fn a_line_takes_the_matching_transaction_with_the_lowest_occurrence() {
        for (stored_ids, line_id, taken) in [
            ([Some("A"), None], None, 0),
            ([None, Some("A")], None, 0),
            ([None, None], None, 0),
            ([None, None], Some("B"), 0),
            ([Some("A"), None], Some("B"), 1),
            ([Some("A"), Some("C")], Some("B"), 0),
        ] {
            let ledger = Ledger::open_in_memory().unwrap();
            let account = create_account(&ledger, "Everyday", "GBP");
            let first = import(
                &ledger,
                account,
                stored_ids
                    .map(|id| line(1, -450, "Costa", id))
                    .into_iter()
                    .collect(),
            );
            let LineOutcome::Added(expected) = first.lines[taken] else {
                panic!()
            };

            let preview = ledger
                .preview_import(
                    ImportTarget::Account(account),
                    statement(vec![line(1, -450, "Costa", line_id)]),
                    "statement.csv",
                )
                .unwrap();

            let (LineMatch::AlreadyImported(found) | LineMatch::PossibleDuplicate(found)) =
                preview.matches()[0]
            else {
                panic!("{stored_ids:?}, {line_id:?}: {:?}", preview.matches())
            };
            assert_eq!(found, expected, "{stored_ids:?}, {line_id:?}");
        }
    }

    #[test]
    fn two_lines_with_one_id_save_it_on_one_transaction() {
        let ledger = Ledger::open_in_memory().unwrap();
        let account = create_account(&ledger, "Everyday", "GBP");
        import(
            &ledger,
            account,
            vec![line(1, -450, "Costa", None), line(1, -450, "Costa", None)],
        );

        let outcome = import(
            &ledger,
            account,
            vec![
                line(1, -450, "Costa", Some("A")),
                line(1, -450, "Costa", Some("A")),
            ],
        );

        assert_eq!(outcome.lines[0], outcome.lines[1]);
        assert_eq!(
            prints(&ledger, account),
            [
                ("2026-12-01|-4.50|costa|0".to_owned(), some("A")),
                ("2026-12-01|-4.50|costa|1".to_owned(), None),
            ]
        );
    }

    #[test]
    fn two_lines_with_one_new_id_store_one_transaction() {
        let ledger = Ledger::open_in_memory().unwrap();
        let stored_first = create_account(&ledger, "Everyday", "GBP");
        for repeat in [
            line(1, -450, "Costa", Some("A")),
            line(2, -500, "Costa Coffee", Some("A")),
        ] {
            for target in [
                ImportTarget::Account(stored_first),
                ImportTarget::NewAccount(currency("GBP")),
            ] {
                ledger
                    .write(|tx| Ok(tx.execute("DELETE FROM transactions", [])?))
                    .unwrap();
                let lines = vec![
                    line(1, -450, "Costa", Some("A")),
                    line(1, -100, "Bus", None),
                    repeat.clone(),
                ];
                let mut preview = ledger
                    .preview_import(target, statement(lines.clone()), "dec.ofx")
                    .unwrap();
                assert_eq!(
                    preview.matches(),
                    [LineMatch::New, LineMatch::New, LineMatch::RepeatsLine(0)]
                );
                assert_eq!((preview.new_count(), preview.repeated_count()), (2, 1));
                assert_eq!(preview.already_imported_count(), 0);
                if target == ImportTarget::NewAccount(currency("GBP")) {
                    let name = format!("New for {}", repeat.payee);
                    preview.set_new_account(account(&name, "GBP")).unwrap();
                }

                let outcome = ledger.commit_import(&preview).unwrap();

                assert_eq!(outcomes(&outcome), ["added", "added", "repeats"]);
                assert_eq!(outcome.lines[2], LineOutcome::RepeatsLine(0));
                assert_eq!((outcome.added(), outcome.skipped()), (2, 1));
                let recorded: (i64, i64) = ledger
                    .read(|conn| {
                        Ok(conn.query_row(
                            "SELECT added, skipped FROM imports WHERE id = ?1",
                            [outcome.import.0],
                            |row| Ok((row.get(0)?, row.get(1)?)),
                        )?)
                    })
                    .unwrap();
                assert_eq!(recorded, (2, 1));
                let kept = [
                    ("2026-12-01|-1.00|bus|0".to_owned(), None),
                    ("2026-12-01|-4.50|costa|0".to_owned(), some("A")),
                ];
                assert_eq!(prints(&ledger, outcome.account), kept);

                let again = import(&ledger, outcome.account, lines);
                assert_eq!(outcomes(&again), ["already"; 3]);
                assert_eq!(again.lines[0], again.lines[2]);
                assert_eq!(prints(&ledger, outcome.account), kept);
            }
        }
    }

    #[test]
    fn a_line_repeating_a_possible_duplicate_is_stored_neither_when_it_is_kept_nor_left_out() {
        for left_out in [false, true] {
            let ledger = Ledger::open_in_memory().unwrap();
            let account = create_account(&ledger, "Everyday", "GBP");
            let first = import(&ledger, account, vec![line(1, -450, "Costa", Some("A"))]);
            let LineOutcome::Added(a) = first.lines[0] else {
                panic!()
            };
            let mut preview = ledger
                .preview_import(
                    ImportTarget::Account(account),
                    statement(vec![
                        line(1, -450, "Costa", Some("B")),
                        line(1, -450, "Costa", Some("B")),
                    ]),
                    "dec.ofx",
                )
                .unwrap();
            assert_eq!(
                preview.matches(),
                [LineMatch::PossibleDuplicate(a), LineMatch::RepeatsLine(0)]
            );
            assert!(matches!(
                preview.set_left_out(1, true),
                Err(Error::NotAPossibleDuplicate { line: 1 })
            ));
            preview.set_left_out(0, left_out).unwrap();

            let outcome = ledger.commit_import(&preview).unwrap();

            let ids: Vec<_> = prints(&ledger, account)
                .into_iter()
                .map(|(_, id)| id)
                .collect();
            if left_out {
                assert_eq!(
                    outcome.lines,
                    [LineOutcome::LeftOut(a), LineOutcome::RepeatsLine(0)]
                );
                assert_eq!((outcome.added(), outcome.skipped()), (0, 2));
                assert_eq!(ids, [some("A")]);
            } else {
                assert_eq!(outcomes(&outcome), ["added", "repeats"]);
                assert_eq!((outcome.added(), outcome.skipped()), (1, 1));
                assert_eq!(ids, [some("A"), some("B")]);
            }
        }
    }

    #[test]
    fn a_repeat_finds_the_stored_transaction_its_first_line_does_not_look_like() {
        let ledger = Ledger::open_in_memory().unwrap();
        let account = create_account(&ledger, "Everyday", "GBP");
        import(&ledger, account, vec![line(2, -500, "Costa", None)]);

        let outcome = import(
            &ledger,
            account,
            vec![
                line(1, -450, "Costa Coffee", Some("A")),
                line(2, -500, "Costa", Some("A")),
            ],
        );

        assert_eq!(outcomes(&outcome), ["already", "already"]);
        assert_eq!(outcome.lines[0], outcome.lines[1]);
        assert_eq!(
            prints(&ledger, account),
            [("2026-12-02|-5.00|costa|0".to_owned(), some("A"))]
        );
    }

    #[test]
    fn a_repeat_takes_no_stored_transaction_from_another_line() {
        let costa = |id| line(1, -450, "Costa", id);
        let pret = |id| line(2, -300, "Pret", id);
        for (held, lines, expected) in [
            (
                vec![costa(Some("Y")), costa(Some("Z"))],
                vec![costa(Some("A")), costa(Some("A")), costa(Some("B"))],
                ["possible 0", "repeats", "possible 1"],
            ),
            (
                vec![costa(None)],
                vec![pret(Some("A")), costa(Some("A")), costa(None)],
                ["new", "repeats", "already 0"],
            ),
            (
                vec![costa(None)],
                vec![pret(Some("A")), costa(Some("A")), costa(Some("B"))],
                ["new", "repeats", "already 0"],
            ),
            (
                vec![costa(None), costa(None)],
                vec![costa(Some("A")), costa(Some("A")), costa(None)],
                ["already 0", "already 0", "already 1"],
            ),
        ] {
            let ledger = Ledger::open_in_memory().unwrap();
            let account = create_account(&ledger, "Everyday", "GBP");
            let held = import(&ledger, account, held).lines;
            let place = |id: TransactionId| {
                held.iter()
                    .position(|line| *line == LineOutcome::Added(id))
                    .unwrap()
            };

            let preview = ledger
                .preview_import(
                    ImportTarget::Account(account),
                    statement(lines.clone()),
                    "dec.ofx",
                )
                .unwrap();

            let found: Vec<String> = preview
                .matches()
                .iter()
                .map(|found| match *found {
                    LineMatch::New => "new".to_owned(),
                    LineMatch::AlreadyImported(id) => format!("already {}", place(id)),
                    LineMatch::PossibleDuplicate(id) => format!("possible {}", place(id)),
                    LineMatch::RepeatsLine(_) => "repeats".to_owned(),
                })
                .collect();
            assert_eq!(found, expected, "{lines:?}");
        }
    }

    #[test]
    fn a_repeat_leaves_its_occurrence_free_for_another_line() {
        let ledger = Ledger::open_in_memory().unwrap();
        let account = create_account(&ledger, "Everyday", "GBP");
        import(&ledger, account, vec![line(1, -450, "Costa", Some("Z"))]);

        let outcome = import(
            &ledger,
            account,
            vec![
                line(1, -450, "Costa", Some("A")),
                line(1, -450, "Costa", Some("A")),
                line(1, -450, "Costa", Some("B")),
            ],
        );

        assert_eq!(outcomes(&outcome), ["added", "repeats", "added"]);
        assert_eq!(
            prints(&ledger, account),
            [
                ("2026-12-01|-4.50|costa|0".to_owned(), some("Z")),
                ("2026-12-01|-4.50|costa|1".to_owned(), some("A")),
                ("2026-12-01|-4.50|costa|2".to_owned(), some("B")),
            ]
        );
    }

    #[test]
    fn both_lines_with_one_id_are_skipped_when_another_import_stores_it_after_the_preview() {
        for (stored_id, left_out) in [(Some("B"), false), (Some("B"), true), (None, false)] {
            let app = TempLedger::new();
            let account = create_account(&app.ledger, "Everyday", "GBP");
            if left_out {
                import(
                    &app.ledger,
                    account,
                    vec![line(1, -450, "Costa", Some("A"))],
                );
            }
            let mut preview = app
                .ledger
                .preview_import(
                    ImportTarget::Account(account),
                    statement(vec![
                        line(1, -450, "Costa", Some("B")),
                        line(1, -450, "Costa", Some("B")),
                    ]),
                    "dec.ofx",
                )
                .unwrap();
            if left_out {
                preview.set_left_out(0, true).unwrap();
            }
            assert_eq!(kinds(preview.matches())[1], "repeats");
            let other = Ledger::open(&app.path).unwrap();
            import(&other, account, vec![line(1, -450, "Costa", stored_id)]);
            let held = stored(&app.ledger, account).len();

            let outcome = app.ledger.commit_import(&preview).unwrap();

            assert_eq!(outcomes(&outcome), ["already", "already"]);
            assert_eq!(outcome.lines[0], outcome.lines[1]);
            assert_eq!((outcome.added(), outcome.skipped()), (0, 2));
            assert_eq!(stored(&app.ledger, account).len(), held);
        }
    }

    #[test]
    fn a_line_keeps_its_own_occurrence_when_it_is_free() {
        let ledger = Ledger::open_in_memory().unwrap();
        let account = create_account(&ledger, "Everyday", "GBP");
        import(&ledger, account, vec![line(1, -450, "Costa", Some("A"))]);

        import(
            &ledger,
            account,
            vec![
                line(1, -450, "Costa", Some("B")),
                line(1, -450, "Costa", Some("C")),
                line(1, -450, "Costa", Some("A")),
            ],
        );

        assert_eq!(
            prints(&ledger, account),
            [
                ("2026-12-01|-4.50|costa|0".to_owned(), some("A")),
                ("2026-12-01|-4.50|costa|1".to_owned(), some("C")),
                ("2026-12-01|-4.50|costa|2".to_owned(), some("B")),
            ]
        );
    }

    #[test]
    fn transactions_stored_by_0_1_0_still_match() {
        let ledger = Ledger::open_in_memory().unwrap();
        let account = create_account(&ledger, "Everyday", "GBP");
        ledger
            .write(|tx| {
                Ok(tx.execute(
                    "INSERT INTO transactions
                         (account_id, posted, amount_minor, payee, fingerprint, bank_transaction_id)
                     VALUES
                         (?1, '2026-12-12', -450, 'Costa', '2026-12-12|-4.50|costa|0', NULL),
                         (?1, '2026-12-12', -450, 'Costa', '2026-12-12|-4.50|costa|1', 'Q'),
                         (?1, '2026-12-12', -450, 'Costa', '2026-12-12|-4.50|costa|2', 'R'),
                         (?1, '2026-12-13', -1200, 'Bar | Grill',
                          '2026-12-13|-12.00|bar \\| grill|0', NULL),
                         (?1, '2026-12-14', 100000, 'ACME', '2026-12-14|1000.00|acme|0', 'S')",
                    [account.0],
                )?)
            })
            .unwrap();
        let printed = |lines: Vec<(StatementLine, &str)>| {
            let (lines, texts): (Vec<_>, Vec<_>) = lines.into_iter().unzip();
            let texts = texts
                .into_iter()
                .map(|text| Fingerprint::from_text(text.to_owned()))
                .collect();
            Statement::new(StatementAccount::default(), lines, texts).unwrap()
        };
        let file = |ids: [Option<&str>; 5]| {
            printed(vec![
                (
                    line(14, 100_000, "ACME", ids[0]),
                    "2026-12-14|1000.00|acme|0",
                ),
                (
                    line(13, -1_200, "Bar | Grill", ids[1]),
                    "2026-12-13|-12.00|bar \\| grill|0",
                ),
                (line(12, -450, "Costa", ids[2]), "2026-12-12|-4.50|costa|0"),
                (line(12, -450, "Costa", ids[3]), "2026-12-12|-4.50|costa|1"),
                (line(12, -450, "Costa", ids[4]), "2026-12-12|-4.50|costa|2"),
            ])
        };

        for ids in [
            [None; 5],
            [Some("S"), Some("T"), Some("R"), Some("Q"), Some("P")],
            [Some("S"), None, Some("P"), None, Some("R")],
        ] {
            let preview = ledger
                .preview_import(ImportTarget::Account(account), file(ids), "dec.csv")
                .unwrap();
            assert_eq!(kinds(preview.matches()), ["already"; 5], "{ids:?}");
            ledger.commit_import(&preview).unwrap();
        }
        assert_eq!(
            prints(&ledger, account),
            [
                ("2026-12-12|-4.50|costa|0".to_owned(), some("P")),
                ("2026-12-12|-4.50|costa|1".to_owned(), some("Q")),
                ("2026-12-12|-4.50|costa|2".to_owned(), some("R")),
                ("2026-12-13|-12.00|bar \\| grill|0".to_owned(), some("T")),
                ("2026-12-14|1000.00|acme|0".to_owned(), some("S")),
            ]
        );
    }

    #[test]
    fn a_line_imported_by_another_process_after_the_preview_is_skipped() {
        let app = TempLedger::new();
        let account = create_account(&app.ledger, "Everyday", "GBP");
        let preview = app
            .ledger
            .preview_import(
                ImportTarget::Account(account),
                statement(vec![
                    line(1, -100, "Bus", Some("1")),
                    line(2, -200, "Bakery", None),
                    line(3, -300, "Cinema", Some("3")),
                ]),
                "statement.csv",
            )
            .unwrap();
        assert_eq!(kinds(preview.matches()), ["new"; 3]);

        let other = Ledger::open(&app.path).unwrap();
        import(
            &other,
            account,
            vec![
                line(2, -200, "Bakery", None),
                line(3, -300, "Cinema", Some("3")),
            ],
        );
        assert_ne!(app.ledger.revision().unwrap(), preview.revision());

        let outcome = app.ledger.commit_import(&preview).unwrap();

        assert_eq!(outcomes(&outcome), ["added", "already", "already"]);
        assert_eq!(stored(&app.ledger, account).len(), 3);
    }

    #[test]
    fn a_commit_whose_lines_now_match_differently_writes_nothing() {
        let cases: [(&str, Vec<StatementLine>, &[&str], &str); 7] = [
            (
                "new becomes a possible duplicate",
                vec![line(1, -450, "Costa", Some("A"))],
                &["new"],
                "INSERT INTO transactions
                     (account_id, posted, amount_minor, payee, fingerprint, bank_transaction_id)
                 VALUES (?1, '2026-12-01', -450, 'Costa', '2026-12-01|-4.50|costa|0', 'Z')",
            ),
            (
                "already imported becomes new",
                vec![line(1, -450, "Costa", None)],
                &["already"],
                "DELETE FROM transactions WHERE account_id = ?1",
            ),
            (
                "possible duplicate becomes new",
                vec![line(1, -450, "Costa", Some("B"))],
                &["possible"],
                "DELETE FROM transactions WHERE account_id = ?1",
            ),
            (
                "one of two already imported becomes a possible duplicate",
                vec![
                    line(1, -450, "Costa", Some("A")),
                    line(2, -300, "Bakery", Some("B")),
                ],
                &["already", "already"],
                "UPDATE transactions SET bank_transaction_id = 'Z'
                 WHERE account_id = ?1 AND payee = 'Bakery'",
            ),
            (
                "the line a repeat follows becomes a possible duplicate",
                vec![
                    line(3, -900, "Cinema", Some("C")),
                    line(3, -900, "Cinema", Some("C")),
                ],
                &["new", "repeats"],
                "INSERT INTO transactions
                     (account_id, posted, amount_minor, payee, fingerprint, bank_transaction_id)
                 VALUES (?1, '2026-12-03', -900, 'Cinema', '2026-12-03|-9.00|cinema|0', 'Z')",
            ),
            (
                "the possible duplicate a repeat follows becomes new",
                vec![
                    line(1, -450, "Costa", Some("B")),
                    line(1, -450, "Costa", Some("B")),
                ],
                &["possible", "repeats"],
                "DELETE FROM transactions WHERE account_id = ?1",
            ),
            (
                "two lines with one id already imported become new and a repeat",
                vec![
                    line(1, -450, "Costa", Some("A")),
                    line(1, -450, "Costa", Some("A")),
                ],
                &["already", "already"],
                "DELETE FROM transactions WHERE account_id = ?1",
            ),
        ];
        for (case, lines, seen, change) in cases {
            let app = TempLedger::new();
            let account = create_account(&app.ledger, "Everyday", "GBP");
            if seen[0] != "new" {
                import(
                    &app.ledger,
                    account,
                    vec![
                        line(1, -450, "Costa", Some("A")),
                        line(2, -300, "Bakery", None),
                    ],
                );
            }
            let preview = app
                .ledger
                .preview_import(
                    ImportTarget::Account(account),
                    statement(lines),
                    "statement.csv",
                )
                .unwrap();
            assert_eq!(kinds(preview.matches()), seen, "{case}");

            let other = Ledger::open(&app.path).unwrap();
            other
                .write(|tx| Ok(tx.execute(change, [account.0])?))
                .unwrap();
            let before = (prints(&app.ledger, account), import_rows(&app.ledger));

            let result = app.ledger.commit_import(&preview);

            assert!(
                matches!(result, Err(Error::ImportPreviewOutdated)),
                "{case}: {result:?}"
            );
            assert_eq!(
                (prints(&app.ledger, account), import_rows(&app.ledger)),
                before,
                "{case}"
            );
            let again = app
                .ledger
                .preview_import(
                    ImportTarget::Account(account),
                    preview.statement().clone(),
                    "statement.csv",
                )
                .unwrap();
            app.ledger.commit_import(&again).unwrap();
        }
    }

    #[test]
    fn refuses_a_statement_in_another_currency_and_writes_nothing() {
        let ledger = Ledger::open_in_memory().unwrap();
        let account = create_account(&ledger, "Everyday", "GBP");
        let euros = StatementLine {
            amount: Money::from_minor(-450, currency("EUR")),
            ..line(1, -450, "Costa", None)
        };
        let stated_only = Statement::new(
            StatementAccount {
                currency: Some(currency("EUR")),
                ..StatementAccount::default()
            },
            Vec::new(),
            Vec::new(),
        )
        .unwrap();
        let before = ledger.revision().unwrap();

        for statement in [statement(vec![euros]), stated_only] {
            let result =
                ledger.preview_import(ImportTarget::Account(account), statement, "statement.csv");
            assert!(
                matches!(
                    result,
                    Err(Error::StatementCurrency { account, statement })
                        if account == currency("GBP") && statement == currency("EUR")
                ),
                "{result:?}"
            );
        }
        assert_eq!(ledger.revision().unwrap(), before);
        assert!(stored(&ledger, account).is_empty());
        assert_eq!(import_rows(&ledger), 0);
    }

    fn account(name: &str, code: &str) -> Account {
        Account::new(name, AccountKind::Current, currency(code), None).unwrap()
    }

    fn preview_new(
        ledger: &Ledger,
        account: Account,
        lines: Vec<StatementLine>,
    ) -> Result<ImportPreview> {
        let target = ImportTarget::NewAccount(account.currency());
        let mut preview = ledger.preview_import(target, statement(lines), "nov.csv")?;
        preview.set_new_account(account)?;
        Ok(preview)
    }

    #[test]
    fn importing_into_a_new_account_stores_the_account_and_every_line_in_one_write() {
        let ledger = Ledger::open_in_memory().unwrap();
        let lines = vec![
            line(2, -450, "Costa", None),
            line(1, -450, "Costa", None),
            line(1, -450, "Costa", None),
        ];

        let preview = preview_new(&ledger, account("Everyday", "GBP"), lines.clone()).unwrap();
        assert_eq!(preview.target(), ImportTarget::NewAccount(currency("GBP")));
        assert_eq!(preview.new_count(), 3);
        assert_eq!(preview.already_imported_count(), 0);
        assert_eq!(preview.possible_duplicate_count(), 0);
        let before = ledger.revision().unwrap();
        let outcome = ledger.commit_import(&preview).unwrap();

        assert_eq!(outcomes(&outcome), ["added", "added", "added"]);
        let id = outcome.account;
        let (revision, accounts) = ledger.list_accounts().unwrap();
        assert_eq!(accounts.len(), 1);
        assert_eq!(accounts[0].id, id);
        assert_eq!(accounts[0].account.name(), "Everyday");
        assert_eq!(stored(&ledger, id).len(), 3);
        assert_eq!(import_rows(&ledger), 1);
        assert_eq!(last_imported(&ledger), Some(id));
        assert_ne!(revision, before);

        let again = import(&ledger, id, lines);
        assert_eq!(outcomes(&again), ["already", "already", "already"]);
    }

    #[test]
    fn an_import_into_a_new_account_abandoned_before_the_commit_leaves_no_account_behind() {
        let ledger = Ledger::open_in_memory().unwrap();
        let before = ledger.revision().unwrap();

        let preview = preview_new(
            &ledger,
            account("Everyday", "GBP"),
            vec![line(1, -450, "Costa", None)],
        )
        .unwrap();
        drop(preview);

        assert_eq!(ledger.revision().unwrap(), before);
        assert!(ledger.list_accounts().unwrap().1.is_empty());
        assert_eq!(import_rows(&ledger), 0);
        assert_eq!(last_imported(&ledger), None);
    }

    #[test]
    fn importing_into_a_new_account_with_a_taken_name_writes_nothing() {
        let ledger = Ledger::open_in_memory().unwrap();
        create_account(&ledger, "Everyday", "GBP");
        let before = ledger.revision().unwrap();

        let preview = preview_new(
            &ledger,
            account("EVERYDAY", "GBP"),
            vec![line(1, -450, "Costa", None)],
        )
        .unwrap();
        let result = ledger.commit_import(&preview);

        assert!(
            matches!(result, Err(Error::DuplicateAccountName { ref existing, .. }) if existing == "Everyday"),
            "{result:?}"
        );
        assert_eq!(ledger.revision().unwrap(), before);
        assert_eq!(ledger.list_accounts().unwrap().1.len(), 1);
        assert_eq!(import_rows(&ledger), 0);
    }

    fn is_euro_over_pounds<T>(result: &Result<T>) -> bool {
        matches!(
            result,
            Err(Error::StatementCurrency { account, statement })
                if *account == currency("EUR") && *statement == currency("GBP")
        )
    }

    #[test]
    fn importing_into_a_new_account_in_another_currency_writes_nothing() {
        let ledger = Ledger::open_in_memory().unwrap();
        let before = ledger.revision().unwrap();

        let refused = preview_new(
            &ledger,
            account("Euro", "EUR"),
            vec![line(1, -450, "Costa", None)],
        );
        assert!(is_euro_over_pounds(&refused), "{refused:?}");

        let mut preview = ledger
            .preview_import(
                ImportTarget::NewAccount(currency("GBP")),
                statement(vec![line(1, -450, "Costa", None)]),
                "nov.csv",
            )
            .unwrap();
        let refused = preview.set_new_account(account("Euro", "EUR"));
        assert!(is_euro_over_pounds(&refused), "{refused:?}");
        let refused = ledger.commit_import(&preview);
        assert!(
            matches!(refused, Err(Error::NewAccountNotGiven)),
            "{refused:?}"
        );

        assert_eq!(ledger.revision().unwrap(), before);
        assert!(ledger.list_accounts().unwrap().1.is_empty());
        assert_eq!(import_rows(&ledger), 0);
    }

    #[test]
    fn a_new_account_import_whose_details_were_never_given_writes_nothing() {
        let ledger = Ledger::open_in_memory().unwrap();
        let before = ledger.revision().unwrap();
        let preview = ledger
            .preview_import(
                ImportTarget::NewAccount(currency("GBP")),
                statement(vec![line(1, -450, "Costa", None)]),
                "nov.csv",
            )
            .unwrap();

        let result = ledger.commit_import(&preview);

        assert!(
            matches!(result, Err(Error::NewAccountNotGiven)),
            "{result:?}"
        );
        assert_eq!(ledger.revision().unwrap(), before);
        assert!(ledger.list_accounts().unwrap().1.is_empty());
    }

    #[test]
    fn an_import_into_a_stored_account_cannot_create_one() {
        let ledger = Ledger::open_in_memory().unwrap();
        let everyday = create_account(&ledger, "Everyday", "GBP");
        let mut preview = ledger
            .preview_import(
                ImportTarget::Account(everyday),
                statement(vec![line(1, -450, "Costa", None)]),
                "nov.csv",
            )
            .unwrap();

        let result = preview.set_new_account(account("Joint", "GBP"));

        assert!(
            matches!(result, Err(Error::NotANewAccountImport)),
            "{result:?}"
        );
        assert_eq!(preview.target(), ImportTarget::Account(everyday));
        let outcome = ledger.commit_import(&preview).unwrap();
        assert_eq!(outcome.account, everyday);
        assert_eq!(ledger.list_accounts().unwrap().1.len(), 1);
    }

    #[test]
    fn an_empty_file_can_create_its_account() {
        let ledger = Ledger::open_in_memory().unwrap();
        let preview = preview_new(&ledger, account("Everyday", "JPY"), Vec::new()).unwrap();
        let outcome = ledger.commit_import(&preview).unwrap();
        assert!(outcome.lines.is_empty());
        assert_eq!(last_imported(&ledger), Some(outcome.account));
    }

    #[test]
    fn the_last_imported_account_is_the_one_the_newest_import_went_into() {
        let ledger = Ledger::open_in_memory().unwrap();
        assert_eq!(last_imported(&ledger), None);
        let first = create_account(&ledger, "First", "GBP");
        let second = create_account(&ledger, "Second", "GBP");
        assert_eq!(last_imported(&ledger), None);

        import(&ledger, second, vec![line(1, -450, "Costa", None)]);
        import(&ledger, first, vec![line(2, -450, "Costa", None)]);
        assert_eq!(last_imported(&ledger), Some(first));

        import(&ledger, second, vec![line(1, -450, "Costa", None)]);
        assert_eq!(last_imported(&ledger), Some(second));
    }

    #[test]
    fn an_import_starts_from_one_read_of_the_accounts_the_last_import_and_the_mappings() {
        let file = TempLedger::new();
        for ledger in [file.ledger.clone(), Ledger::open_in_memory().unwrap()] {
            let (revision, start) = ledger.import_start().unwrap();
            assert_eq!(start, ImportStart::default());
            assert_eq!(revision, ledger.revision().unwrap());

            let savings = create_account(&ledger, "Savings", "GBP");
            let everyday = create_account(&ledger, "Everyday", "GBP");
            let mapping = CsvMapping {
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
            };
            let preview = ledger
                .preview_import(
                    ImportTarget::Account(savings),
                    statement(vec![line(1, -450, "Costa", None)]),
                    ImportSource::csv("dec.csv", mapping.clone()),
                )
                .unwrap();
            ledger.commit_import(&preview).unwrap();

            let (after, start) = ledger.import_start().unwrap();
            assert_ne!(after, revision);
            assert_eq!(after, ledger.revision().unwrap());
            assert_eq!(start.accounts, ledger.list_accounts().unwrap().1);
            let ids: Vec<_> = start.accounts.iter().map(|stored| stored.id).collect();
            assert_eq!(ids, [everyday, savings]);
            assert_eq!(start.last_imported, Some(savings));
            assert_eq!(start.csv_mappings, HashMap::from([(savings, mapping)]));
        }
    }

    #[test]
    fn imports_into_accounts_with_no_or_three_decimal_places() {
        let ledger = Ledger::open_in_memory().unwrap();
        for (name, code, minor, print) in [
            ("Tokyo", "JPY", -1_050, "2026-12-01|-1050|costa|0"),
            ("Kuwait", "KWD", -1_234, "2026-12-01|-1.234|costa|0"),
            ("Zero", "GBP", 0, "2026-12-01|0.00|costa|0"),
            ("Refund", "GBP", 450, "2026-12-01|4.50|costa|0"),
        ] {
            let account = create_account(&ledger, name, code);
            let line = StatementLine {
                amount: Money::from_minor(minor, currency(code)),
                ..line(1, 0, "Costa", None)
            };

            let outcome = import(&ledger, account, vec![line.clone()]);
            assert_eq!(outcomes(&outcome), ["added"], "{code}");
            assert_eq!(prints(&ledger, account), [(print.to_owned(), None)]);

            let again = import(&ledger, account, vec![line]);
            assert_eq!(outcomes(&again), ["already"], "{code}");
        }
    }

    #[test]
    fn refuses_an_account_that_does_not_exist() {
        let ledger = Ledger::open_in_memory().unwrap();
        let result = ledger.preview_import(
            ImportTarget::Account(AccountId(42)),
            statement(Vec::new()),
            "statement.csv",
        );
        assert!(
            matches!(result, Err(Error::UnknownAccount(AccountId(42)))),
            "{result:?}"
        );
    }

    #[test]
    fn refuses_a_commit_into_an_account_removed_after_the_preview() {
        let app = TempLedger::new();
        let account = create_account(&app.ledger, "Everyday", "GBP");
        let preview = app
            .ledger
            .preview_import(
                ImportTarget::Account(account),
                statement(vec![line(1, -100, "Bus", None)]),
                "statement.csv",
            )
            .unwrap();
        app.ledger
            .write(|tx| Ok(tx.execute("DELETE FROM accounts WHERE id = ?1", [account.0])?))
            .unwrap();

        let result = app.ledger.commit_import(&preview);

        assert!(
            matches!(result, Err(Error::UnknownAccount(id)) if id == account),
            "{result:?}"
        );
        assert_eq!(import_rows(&app.ledger), 0);
    }

    #[test]
    fn records_the_import_and_links_the_transactions_it_added() {
        let file = TempLedger::new();
        for ledger in [file.ledger.clone(), Ledger::open_in_memory().unwrap()] {
            let account = create_account(&ledger, "Everyday", "GBP");
            import(&ledger, account, vec![line(1, -100, "Bus", None)]);
            let before = ledger.revision().unwrap();
            let preview = ledger
                .preview_import(
                    ImportTarget::Account(account),
                    statement(vec![
                        line(1, -100, "Bus", None),
                        line(2, -200, "Bakery", None),
                        line(3, -300, "Cinema", None),
                    ]),
                    "Statement – März 2026.csv",
                )
                .unwrap();

            let outcome = ledger.commit_import(&preview).unwrap();

            assert_ne!(ledger.revision().unwrap(), before);
            let (account_id, at, file_name, added, skipped): (i64, String, String, i64, i64) =
                ledger
                    .read(|conn| {
                        Ok(conn.query_row(
                            "SELECT account_id, imported_at, file_name, added, skipped
                             FROM imports WHERE id = ?1",
                            [outcome.import.0],
                            |row| {
                                Ok((
                                    row.get(0)?,
                                    row.get(1)?,
                                    row.get(2)?,
                                    row.get(3)?,
                                    row.get(4)?,
                                ))
                            },
                        )?)
                    })
                    .unwrap();
            assert_eq!(account_id, account.0);
            assert_eq!(file_name, "Statement – März 2026.csv");
            assert_eq!((added, skipped), (2, 1));
            assert_eq!(at.len(), "2026-12-15T13:50:08Z".len(), "{at}");
            assert!(at.ends_with('Z'), "{at}");

            let linked: Vec<(String, Option<i64>)> = ledger
                .read(|conn| {
                    let mut statement = conn.prepare(
                        "SELECT payee, import_id FROM transactions
                         WHERE account_id = ?1 ORDER BY posted",
                    )?;
                    let rows =
                        statement.query_map([account.0], |row| Ok((row.get(0)?, row.get(1)?)))?;
                    Ok(rows.collect::<rusqlite::Result<_>>()?)
                })
                .unwrap();
            assert_eq!(linked[0].0, "Bus");
            assert_ne!(linked[0].1, Some(outcome.import.0));
            assert_eq!(
                &linked[1..],
                [
                    ("Bakery".to_owned(), Some(outcome.import.0)),
                    ("Cinema".to_owned(), Some(outcome.import.0)),
                ]
            );
        }
    }

    #[test]
    fn an_empty_statement_records_an_import_that_added_nothing() {
        let ledger = Ledger::open_in_memory().unwrap();
        let account = create_account(&ledger, "Everyday", "GBP");

        let outcome = import(&ledger, account, Vec::new());

        assert!(outcome.lines.is_empty());
        assert_eq!((outcome.added(), outcome.skipped()), (0, 0));
        assert_eq!(import_rows(&ledger), 1);
    }

    #[test]
    fn import_ids_are_not_reused() {
        let ledger = Ledger::open_in_memory().unwrap();
        let account = create_account(&ledger, "Everyday", "GBP");
        let first = import(&ledger, account, Vec::new());
        ledger
            .write(|tx| Ok(tx.execute("DELETE FROM imports WHERE id = ?1", [first.import.0])?))
            .unwrap();

        let second = import(&ledger, account, Vec::new());

        assert!(second.import > first.import);
        assert_eq!(second.import.to_string(), second.import.0.to_string());
    }

    #[test]
    fn refuses_to_renumber_a_possible_duplicate_with_no_occurrence_index() {
        let ledger = Ledger::open_in_memory().unwrap();
        let account = create_account(&ledger, "Everyday", "GBP");
        let costa = |id: &str| line(1, -450, "Costa", Some(id));
        let unnumbered = |id: &str| {
            Statement::new(
                StatementAccount::default(),
                vec![costa(id)],
                vec![Fingerprint::from_text("costa".to_owned())],
            )
            .unwrap()
        };
        let first = ledger
            .preview_import(
                ImportTarget::Account(account),
                unnumbered("A"),
                "statement.csv",
            )
            .unwrap();
        ledger.commit_import(&first).unwrap();
        let mut preview = ledger
            .preview_import(
                ImportTarget::Account(account),
                unnumbered("B"),
                "statement.csv",
            )
            .unwrap();
        assert_eq!(kinds(preview.matches()), ["possible"]);

        let result = ledger.commit_import(&preview);
        assert!(
            matches!(&result, Err(Error::MalformedFingerprint { fingerprint }) if fingerprint == "costa"),
            "{result:?}"
        );
        assert_eq!(import_rows(&ledger), 1);

        preview.set_left_out(0, true).unwrap();
        ledger.commit_import(&preview).unwrap();
    }

    #[test]
    fn a_commit_of_ten_thousand_lines_holds_the_write_lock_briefly() {
        let file = TempLedger::new();
        let ledger = &file.ledger;
        let account = create_account(ledger, "Everyday", "GBP");
        let other = create_account(ledger, "Card", "GBP");
        let lines = |from: u32, to: u32| -> Vec<StatementLine> {
            (from..to)
                .map(|i| {
                    let id = format!("T{i}");
                    line(
                        1 + (i % 28) as u8,
                        -i64::from(i),
                        &format!("Shop {i}"),
                        Some(&id),
                    )
                })
                .collect()
        };
        import(ledger, other, lines(0, 10_000));
        import(ledger, account, lines(0, 5_000));
        let preview = ledger
            .preview_import(
                ImportTarget::Account(account),
                statement(lines(0, 10_000)),
                "statement.csv",
            )
            .unwrap();
        assert_eq!(preview.new_count(), 5_000);

        let started = Instant::now();
        let outcome = ledger.commit_import(&preview).unwrap();
        let elapsed = started.elapsed();

        assert_eq!(outcome.added(), 5_000);
        assert_eq!(outcome.skipped(), 5_000);
        assert!(
            elapsed < Duration::from_secs(2),
            "the commit took {elapsed:?}"
        );
    }

    #[test]
    fn matching_seeks_through_indexes() {
        let ledger = Ledger::open_in_memory().unwrap();
        for (sql, values, index) in [
            (
                BY_BANK_TRANSACTION_ID,
                vec![
                    rusqlite::types::Value::Integer(1),
                    rusqlite::types::Value::Text("A".to_owned()),
                ],
                "transactions_account_bank_transaction_id",
            ),
            (
                BY_FINGERPRINT,
                vec![
                    rusqlite::types::Value::Integer(1),
                    rusqlite::types::Value::Text("x|0".to_owned()),
                ],
                "transactions_account_fingerprint",
            ),
            (
                WITH_STEM,
                vec![
                    rusqlite::types::Value::Integer(1),
                    rusqlite::types::Value::Text("x|".to_owned()),
                    rusqlite::types::Value::Text("x}".to_owned()),
                ],
                "transactions_account_fingerprint",
            ),
        ] {
            let plan: Vec<String> = ledger
                .read(|conn| {
                    let mut statement = conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}"))?;
                    let rows = statement
                        .query_map(rusqlite::params_from_iter(&values), |row| row.get(3))?;
                    Ok(rows.collect::<rusqlite::Result<_>>()?)
                })
                .unwrap();
            assert!(
                plan.iter()
                    .any(|step| step.starts_with("SEARCH") && step.contains(index)),
                "{sql}: {plan:?}"
            );
            assert!(
                !plan
                    .iter()
                    .any(|step| step.contains("TEMP B-TREE") || step.starts_with("SCAN")),
                "{sql}: {plan:?}"
            );
        }
    }
}
