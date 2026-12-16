//! Importing a statement into an account: previewing what it would change,
//! then committing it.
//!
//! The `imports` table belongs to this module. Its rows are only written
//! here, one per committed import, by [`Ledger::commit_import`] or, for an
//! import that creates its account, [`Ledger::import_into_new_account`].
//!
//! Lines are matched against the account's stored transactions by the three
//! rules of ADR-0003, in SQL against indexes, one line at a time: by the
//! bank's transaction id first, then by fingerprint. Nothing loads every
//! stored fingerprint into Rust. A preview and a commit run the same
//! matching, the commit inside its write, so whatever changed in between,
//! a commit never stores a line the account already holds.

use std::collections::{HashMap, HashSet};

use rusqlite::{Connection, OptionalExtension, params};
use stacktite_core::{Account, CsvMapping, Fingerprint, Statement, StatementLine, Transaction};

use crate::accounts::NewAccount;
use crate::csv_mappings;
use crate::transactions::{account_currency, insert_transactions};
use crate::{AccountId, Error, Ledger, Result, Revision, TransactionId};

/// The ledger's id for a committed import. Ids are only ever handed out by
/// the ledger and never reused (ADR-0004), so one always names the same
/// import.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ImportId(pub(crate) i64);

/// Prints the bare number, so messages read "import 42", not
/// "ImportId(42)".
impl std::fmt::Display for ImportId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

/// Where an imported statement came from: the file's name, kept with the
/// import, and for a CSV file the mapping it was read with, saved as the
/// account's so its next CSV import starts from it.
///
/// A file name alone converts into one, for a file read without a mapping.
#[derive(Clone, Copy, Debug)]
pub struct ImportSource<'a> {
    file_name: &'a str,
    csv_mapping: Option<&'a CsvMapping>,
}

impl<'a> ImportSource<'a> {
    /// A file read without a mapping.
    pub fn file(file_name: &'a str) -> Self {
        ImportSource {
            file_name,
            csv_mapping: None,
        }
    }

    /// A CSV file read with `mapping`. Committing the import saves the
    /// mapping as the account's, in the same write.
    pub fn csv(file_name: &'a str, mapping: &'a CsvMapping) -> Self {
        ImportSource {
            file_name,
            csv_mapping: Some(mapping),
        }
    }
}

impl<'a> From<&'a str> for ImportSource<'a> {
    fn from(file_name: &'a str) -> Self {
        ImportSource::file(file_name)
    }
}

/// How one statement line compares with the transactions its account
/// already holds, by the matching rules of ADR-0003.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineMatch {
    /// No stored transaction matches the line. Committing adds it.
    New,
    /// The line is already in the ledger as this stored transaction: it has
    /// the same bank transaction id (rule 1), or the same fingerprint while
    /// one of the two has no bank transaction id (rule 2). Committing skips
    /// it.
    AlreadyImported(TransactionId),
    /// The line has the same fingerprint as this stored transaction, but both
    /// have a bank transaction id and the ids differ (rule 3). It may be a
    /// second, identical transaction or the same one under a reissued id.
    /// Committing adds it, under the next free occurrence index, unless the
    /// user leaves it out.
    PossibleDuplicate(TransactionId),
}

impl LineMatch {
    /// Whether the two are the same kind of match, whichever stored
    /// transaction each names.
    fn same_kind(self, other: Self) -> bool {
        std::mem::discriminant(&self) == std::mem::discriminant(&other)
    }
}

/// What importing a statement into an account would change, and which
/// possible duplicates the user has left out.
///
/// Built only by [`Ledger::preview_import`], so its matches always belong to
/// its statement and account. [`Ledger::commit_import`] takes it back. Lines
/// are numbered by their zero-based position in the file, as
/// [`Statement::lines`] gives them.
#[derive(Clone, Debug)]
pub struct ImportPreview {
    revision: Revision,
    account: AccountId,
    statement: Statement,
    matches: Vec<LineMatch>,
    left_out: Vec<bool>,
}

impl ImportPreview {
    /// The revision the preview was read at. Once [`Ledger::revision`] moves
    /// past it, the account may have changed, and previewing again shows
    /// what a commit would now do.
    pub fn revision(&self) -> Revision {
        self.revision
    }

    /// The account the statement would be imported into.
    pub fn account(&self) -> AccountId {
        self.account
    }

    /// The statement being imported.
    pub fn statement(&self) -> &Statement {
        &self.statement
    }

    /// How each line matches, in file order.
    pub fn matches(&self) -> &[LineMatch] {
        &self.matches
    }

    /// Each line with how it matches, in file order.
    pub fn lines(&self) -> impl ExactSizeIterator<Item = (&StatementLine, LineMatch)> {
        self.statement
            .lines()
            .iter()
            .zip(self.matches.iter().copied())
    }

    /// How many lines are new.
    pub fn new_count(&self) -> usize {
        self.count(|m| matches!(m, LineMatch::New))
    }

    /// How many lines are already imported.
    pub fn already_imported_count(&self) -> usize {
        self.count(|m| matches!(m, LineMatch::AlreadyImported(_)))
    }

    /// How many lines are possible duplicates, whether kept or left out.
    pub fn possible_duplicate_count(&self) -> usize {
        self.count(|m| matches!(m, LineMatch::PossibleDuplicate(_)))
    }

    fn count(&self, kind: impl Fn(LineMatch) -> bool) -> usize {
        self.matches.iter().filter(|m| kind(**m)).count()
    }

    /// Leaves the possible duplicate at `line` out of the commit, or, with
    /// `false`, keeps it again. Every possible duplicate is kept until it is
    /// left out.
    ///
    /// Fails with [`Error::NotAPossibleDuplicate`], changing nothing, if the
    /// line is not one: a new line is always added and an already imported
    /// one always skipped.
    pub fn set_left_out(&mut self, line: usize, left_out: bool) -> Result<()> {
        match self.matches.get(line) {
            Some(LineMatch::PossibleDuplicate(_)) => {
                self.left_out[line] = left_out;
                Ok(())
            }
            _ => Err(Error::NotAPossibleDuplicate { line }),
        }
    }

    /// Whether the line at `line` is a possible duplicate the user has left
    /// out.
    pub fn is_left_out(&self, line: usize) -> bool {
        self.left_out.get(line).copied().unwrap_or(false)
    }
}

/// What a commit did with one statement line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineOutcome {
    /// Stored as this new transaction. A kept possible duplicate is stored
    /// under the next free occurrence index, so its fingerprint can differ
    /// from the line's.
    Added(TransactionId),
    /// Skipped, because the account already holds it as this transaction.
    AlreadyImported(TransactionId),
    /// Skipped, because it was a possible duplicate of this transaction and
    /// the user left it out.
    LeftOut(TransactionId),
}

/// What [`Ledger::commit_import`] did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportOutcome {
    /// The import that was recorded. Every transaction it added points back
    /// at it.
    pub import: ImportId,
    /// What happened to each line, in file order.
    pub lines: Vec<LineOutcome>,
}

impl ImportOutcome {
    /// How many lines were stored.
    pub fn added(&self) -> usize {
        self.lines
            .iter()
            .filter(|line| matches!(line, LineOutcome::Added(_)))
            .count()
    }

    /// How many lines were not stored: already imported or left out.
    pub fn skipped(&self) -> usize {
        self.lines.len() - self.added()
    }
}

/// Finds the transaction in an account with a bank transaction id, the
/// oldest if a file ever repeated one. Served by
/// `transactions_account_bank_transaction_id`.
const BY_BANK_TRANSACTION_ID: &str = "SELECT id FROM transactions
     WHERE account_id = ?1 AND bank_transaction_id = ?2
     ORDER BY id
     LIMIT 1";

/// Finds the transaction in an account with a fingerprint, which is unique
/// there, and whether it has a bank transaction id. Served by
/// `transactions_account_fingerprint`.
const BY_FINGERPRINT: &str = "SELECT id, bank_transaction_id IS NOT NULL FROM transactions
     WHERE account_id = ?1 AND fingerprint = ?2";

/// The fingerprints in an account that start with a given prefix: every
/// text above `?2` (`{stem}|`) and below `?3` (`{stem}}`, `}` being the
/// character after `|`). A range rather than `LIKE`, so it is a seek on
/// `transactions_account_fingerprint`.
const WITH_STEM: &str = "SELECT fingerprint FROM transactions
     WHERE account_id = ?1 AND fingerprint > ?2 AND fingerprint < ?3";

impl Ledger {
    /// Matches every line of `statement` against the transactions `account`
    /// holds, without writing anything, and returns the preview with the
    /// [`Revision`] it was read at.
    ///
    /// Each line is new, already imported or a possible duplicate, by the
    /// rules of ADR-0003 (see [`LineMatch`]). The preview keeps the statement,
    /// so [`Ledger::commit_import`] commits exactly what was previewed.
    ///
    /// Fails with [`Error::UnknownAccount`] if the account doesn't exist, and
    /// with [`Error::StatementCurrency`] if the statement is in a currency
    /// other than the account's. A statement with no lines and no stated
    /// currency fits any account.
    pub fn preview_import(
        &self,
        account: AccountId,
        statement: Statement,
    ) -> Result<ImportPreview> {
        let (revision, matches) = self.read_with_revision(|conn| {
            check_currency(conn, account, &statement)?;
            match_lines(conn, account, &statement)
        })?;
        let left_out = vec![false; matches.len()];
        Ok(ImportPreview {
            revision,
            account,
            statement,
            matches,
            left_out,
        })
    }

    /// Stores the new lines of a previewed statement, and the possible
    /// duplicates the user kept, and records the import, all in one write.
    /// `source` names the file the statement came from, kept with the import
    /// as it is given; if it carries a CSV mapping, the same write saves it
    /// as the account's, replacing any it had.
    ///
    /// The lines are matched again inside the write, so a commit never stores
    /// a line the account already holds, whatever changed since the preview:
    ///
    /// - A line that has become already imported since (another commit stored
    ///   it) is skipped and reported as [`LineOutcome::AlreadyImported`].
    ///   Committing the same preview twice therefore stores its lines once.
    /// - Any other change to how a line matches fails the commit with
    ///   [`Error::ImportPreviewOutdated`] and writes nothing, because the
    ///   user never saw that line as it now stands: preview it again.
    ///
    /// A kept possible duplicate is stored under the lowest occurrence index
    /// for its date, amount and payee that no transaction in the account
    /// holds and no other line of this import takes, numbered in file order
    /// (ADR-0003 rule 3). Lines are stored oldest first, so a day lists
    /// newest first. The import is recorded even when it adds nothing.
    ///
    /// Everything that doesn't depend on what is stored is prepared before
    /// the write starts; the write only matches, numbers and inserts, so it
    /// holds the lock that other processes wait on briefly.
    ///
    /// Fails with [`Error::UnknownAccount`] if the account has been removed,
    /// and with [`Error::MalformedFingerprint`] if a kept possible
    /// duplicate's fingerprint has no occurrence index to renumber, which a
    /// fingerprint built by `stacktite-import` always has.
    pub fn commit_import<'a>(
        &self,
        preview: &ImportPreview,
        source: impl Into<ImportSource<'a>>,
    ) -> Result<ImportOutcome> {
        let source = source.into();
        let account = preview.account;
        let statement = &preview.statement;
        let prepared = Prepared::new(statement);
        self.write(move |tx| {
            check_currency(tx, account, statement)?;
            commit_lines(
                tx,
                account,
                statement,
                &preview.matches,
                &preview.left_out,
                prepared,
                source,
            )
        })
    }

    /// Stores `account` and imports every line of `statement` into it, in one
    /// write, and returns the new account's id with what the import did.
    ///
    /// This is how an import creates the account it goes into: nothing is
    /// stored until the user commits, so abandoning the import leaves no
    /// account behind. A new account holds no transactions, so every line is
    /// new and nothing needs previewing first. The account is stored by the
    /// same rules as [`Ledger::create_account`], and the lines, and any CSV
    /// mapping `source` carries, as [`Ledger::commit_import`] stores them.
    ///
    /// Fails with [`Error::DuplicateAccountName`] if the name is taken, and
    /// with [`Error::StatementCurrency`] if the statement is in a currency
    /// other than the account's. Either way nothing is written.
    pub fn import_into_new_account<'a>(
        &self,
        account: &Account,
        statement: &Statement,
        source: impl Into<ImportSource<'a>>,
    ) -> Result<(AccountId, ImportOutcome)> {
        let source = source.into();
        if let Some(found) = statement.currency()
            && found != account.currency()
        {
            return Err(Error::StatementCurrency {
                account: account.currency(),
                statement: found,
            });
        }
        let row = NewAccount::new(account);
        let prepared = Prepared::new(statement);
        let expected = vec![LineMatch::New; statement.lines().len()];
        let left_out = vec![false; expected.len()];
        self.write(move |tx| {
            let id = row.insert(tx)?;
            let outcome = commit_lines(tx, id, statement, &expected, &left_out, prepared, source)?;
            Ok((id, outcome))
        })
    }

    /// The account the most recent import went into, so the import sheet
    /// can offer it again. `None` before the first import.
    pub fn last_imported_account(&self) -> Result<Option<AccountId>> {
        self.read(|conn| {
            Ok(conn
                .query_row(
                    "SELECT account_id FROM imports ORDER BY id DESC LIMIT 1",
                    [],
                    |row| row.get(0),
                )
                .optional()?
                .map(AccountId))
        })
    }
}

/// What a commit works out from its statement before its write starts, so
/// the write holds the lock only to match, number and insert.
struct Prepared<'a> {
    /// Each fingerprint split into its stem and occurrence index.
    stems: Vec<Option<(&'a str, u64)>>,
    /// Each line, by its position in the file, as the transaction it would
    /// be stored as, oldest first.
    oldest_first: Vec<(usize, Transaction)>,
}

impl<'a> Prepared<'a> {
    fn new(statement: &'a Statement) -> Self {
        let stems = statement
            .fingerprints()
            .iter()
            .map(split_occurrence)
            .collect();
        let oldest_first = statement
            .indices_oldest_first()
            .map(|index| {
                let line = &statement.lines()[index];
                let print = &statement.fingerprints()[index];
                (index, Transaction::from_statement_line(line, print))
            })
            .collect();
        Prepared {
            stems,
            oldest_first,
        }
    }
}

/// The body of a commit, inside its write: matches the lines again, checks
/// each still matches as `expected` (the matches the user saw), and stores
/// the kept lines, the import and any CSV mapping. See
/// [`Ledger::commit_import`] for the rules.
fn commit_lines(
    tx: &rusqlite::Transaction<'_>,
    account: AccountId,
    statement: &Statement,
    expected: &[LineMatch],
    left_out: &[bool],
    prepared: Prepared<'_>,
    source: ImportSource<'_>,
) -> Result<ImportOutcome> {
    let Prepared {
        stems,
        oldest_first,
    } = prepared;
    let found = match_lines(tx, account, statement)?;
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
            LineMatch::AlreadyImported(_) => false,
        })
        .collect();
    let mut renumbered =
        renumber_possible_duplicates(tx, account, &found, &kept, statement.fingerprints(), &stems)?;

    let added = kept.iter().filter(|&&kept| kept).count();
    let import = record_import(tx, account, source.file_name, added, found.len() - added)?;
    if let Some(mapping) = source.csv_mapping {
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
    for (index, id) in indices.into_iter().zip(ids) {
        stored[index] = Some(id);
    }
    let lines = found
        .iter()
        .zip(stored)
        .map(|(found, stored)| match (found, stored) {
            (_, Some(id)) => LineOutcome::Added(id),
            (LineMatch::AlreadyImported(id), None) => LineOutcome::AlreadyImported(*id),
            (LineMatch::PossibleDuplicate(id), None) => LineOutcome::LeftOut(*id),
            (LineMatch::New, None) => unreachable!("every new line is kept and stored"),
        })
        .collect();
    Ok(ImportOutcome { import, lines })
}

/// Fails with [`Error::StatementCurrency`] if `statement` is in a currency
/// other than `account`'s, or with [`Error::UnknownAccount`].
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

/// How each line of `statement` matches the transactions in `account`, in
/// file order, by the first of ADR-0003's rules that applies.
fn match_lines(
    conn: &Connection,
    account: AccountId,
    statement: &Statement,
) -> Result<Vec<LineMatch>> {
    let mut by_bank_transaction_id = conn.prepare_cached(BY_BANK_TRANSACTION_ID)?;
    let mut by_fingerprint = conn.prepare_cached(BY_FINGERPRINT)?;
    statement
        .entries()
        .map(|(line, print)| {
            // Rule 1: the same bank transaction id, whatever the fingerprint.
            if let Some(bank_id) = &line.bank_transaction_id
                && let Some(id) = by_bank_transaction_id
                    .query_row(params![account.0, bank_id], |row| row.get(0))
                    .optional()?
            {
                return Ok(LineMatch::AlreadyImported(TransactionId(id)));
            }
            let stored: Option<(i64, bool)> = by_fingerprint
                .query_row(params![account.0, print.as_str()], |row| {
                    Ok((row.get(0)?, row.get(1)?))
                })
                .optional()?;
            Ok(match stored {
                None => LineMatch::New,
                // Rule 3: both have an id, and they differ, or rule 1 would
                // have matched.
                Some((id, true)) if line.bank_transaction_id.is_some() => {
                    LineMatch::PossibleDuplicate(TransactionId(id))
                }
                // Rule 2: one of the two has no id.
                Some((id, _)) => LineMatch::AlreadyImported(TransactionId(id)),
            })
        })
        .collect()
}

/// The fingerprint each kept possible duplicate is stored under, by its
/// position in the file: its stem with the lowest occurrence index that no
/// transaction in the account holds and no other line of this import takes,
/// given in file order (ADR-0003 rule 3). The stored transaction it matched
/// holds its own index, so it always changes.
fn renumber_possible_duplicates(
    conn: &Connection,
    account: AccountId,
    found: &[LineMatch],
    kept: &[bool],
    prints: &[Fingerprint],
    stems: &[Option<(&str, u64)>],
) -> Result<HashMap<usize, Fingerprint>> {
    let mut to_renumber = Vec::new();
    for (index, found) in found.iter().enumerate() {
        if kept[index] && matches!(found, LineMatch::PossibleDuplicate(_)) {
            let (stem, _) = stems[index].ok_or_else(|| Error::MalformedFingerprint {
                fingerprint: prints[index].as_str().to_owned(),
            })?;
            to_renumber.push((index, stem));
        }
    }
    if to_renumber.is_empty() {
        return Ok(HashMap::new());
    }

    let mut taken: HashMap<&str, HashSet<u64>> = HashMap::new();
    let mut with_stem = conn.prepare_cached(WITH_STEM)?;
    for &(_, stem) in &to_renumber {
        if taken.contains_key(stem) {
            continue;
        }
        let prefix = format!("{stem}|");
        let mut held = HashSet::new();
        let mut rows = with_stem.query(params![account.0, prefix, format!("{stem}}}")])?;
        while let Some(row) = rows.next()? {
            let text: String = row.get(0)?;
            if let Some(occurrence) = text.strip_prefix(&prefix).and_then(parse_occurrence) {
                held.insert(occurrence);
            }
        }
        taken.insert(stem, held);
    }
    // New lines are stored under their own fingerprints, so their indices are
    // taken too.
    for (index, found) in found.iter().enumerate() {
        if let (LineMatch::New, Some((stem, occurrence))) = (found, stems[index])
            && let Some(held) = taken.get_mut(stem)
        {
            held.insert(occurrence);
        }
    }

    let mut renumbered = HashMap::with_capacity(to_renumber.len());
    for (index, stem) in to_renumber {
        let held = taken
            .get_mut(stem)
            .expect("every stem to renumber was loaded");
        let free = (0..)
            .find(|n| !held.contains(n))
            .expect("u64 has a free index");
        held.insert(free);
        renumbered.insert(index, Fingerprint::from_text(format!("{stem}|{free}")));
    }
    Ok(renumbered)
}

/// Splits a fingerprint into its stem (`{posted}|{amount}|{payee}`) and its
/// occurrence index, or `None` if it doesn't end in `|` and a decimal
/// index. The payee escapes every `|` it holds (ADR-0003), so the last `|`
/// is always the one before the index.
fn split_occurrence(print: &Fingerprint) -> Option<(&str, u64)> {
    let (stem, occurrence) = print.as_str().rsplit_once('|')?;
    Some((stem, parse_occurrence(occurrence)?))
}

/// Reads an occurrence index: one or more ASCII digits and nothing else.
fn parse_occurrence(text: &str) -> Option<u64> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

/// Records a committed import, stamped with the current time in UTC, and
/// returns its id.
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
mod tests {
    use std::time::{Duration, Instant};

    use stacktite_core::{
        Account, AccountKind, Currency, Date, Money, StatementAccount, StatementLine,
    };

    use super::*;
    use crate::{StoredTransaction, TempLedger};

    fn currency(code: &str) -> Currency {
        Currency::new(code).unwrap()
    }

    fn create_account(ledger: &Ledger, name: &str, code: &str) -> AccountId {
        let account = Account::new(name, AccountKind::Current, currency(code), None).unwrap();
        ledger.create_account(&account).unwrap()
    }

    fn day(n: u8) -> Date {
        Date::new(2026, 12, n).unwrap()
    }

    /// A line as a bank file gives it: spending of `minor` pence at `payee`
    /// on day `n` of December 2026, with a bank transaction id if any.
    fn line(n: u8, minor: i64, payee: &str, bank_id: Option<&str>) -> StatementLine {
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

    /// Fingerprints `lines` as ADR-0003 defines, for payees with nothing to
    /// tidy or escape: identical lines are numbered in file order.
    fn statement(lines: Vec<StatementLine>) -> Statement {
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

    fn import(ledger: &Ledger, account: AccountId, lines: Vec<StatementLine>) -> ImportOutcome {
        let preview = ledger.preview_import(account, statement(lines)).unwrap();
        ledger.commit_import(&preview, "statement.csv").unwrap()
    }

    /// Every transaction in `account`, newest first, as the ledger lists them.
    fn stored(ledger: &Ledger, account: AccountId) -> Vec<StoredTransaction> {
        let (_, page) = ledger
            .list_transactions(Some(account), None, crate::MAX_PAGE_SIZE)
            .unwrap();
        assert!(page.next.is_none(), "more than one page");
        page.transactions
    }

    /// Each stored transaction's fingerprint and bank id, sorted.
    fn prints(ledger: &Ledger, account: AccountId) -> Vec<(String, Option<String>)> {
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

    fn import_rows(ledger: &Ledger) -> i64 {
        ledger
            .read(|conn| Ok(conn.query_row("SELECT count(*) FROM imports", [], |row| row.get(0))?))
            .unwrap()
    }

    fn kinds(matches: &[LineMatch]) -> Vec<&'static str> {
        matches
            .iter()
            .map(|m| match m {
                LineMatch::New => "new",
                LineMatch::AlreadyImported(_) => "already",
                LineMatch::PossibleDuplicate(_) => "possible",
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
            })
            .collect()
    }

    fn some(id: &str) -> Option<String> {
        Some(id.to_owned())
    }

    #[test]
    fn previewing_changes_nothing() {
        let file = TempLedger::new();
        for ledger in [file.ledger.clone(), Ledger::open_in_memory().unwrap()] {
            let account = create_account(&ledger, "Everyday", "GBP");
            import(&ledger, account, vec![line(1, -450, "Costa", Some("A"))]);
            let before = ledger.revision().unwrap();
            let transactions = stored(&ledger, account);

            let preview = ledger
                .preview_import(
                    account,
                    statement(vec![
                        line(1, -450, "Costa", Some("B")),
                        line(2, -300, "Bakery", None),
                    ]),
                )
                .unwrap();

            assert_eq!(kinds(preview.matches()), ["possible", "new"]);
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
        // Newest first, as most bank exports are.
        let lines = vec![
            line(3, -100, "Rent", None),
            line(2, -200, "Dinner", None),
            line(2, -300, "Lunch", None),
            line(1, -400, "Bus", None),
        ];
        let preview = ledger
            .preview_import(account, statement(lines.clone()))
            .unwrap();
        assert_eq!(preview.new_count(), 4);
        assert_eq!(preview.already_imported_count(), 0);
        assert_eq!(preview.possible_duplicate_count(), 0);
        assert_eq!(preview.account(), account);
        assert_eq!(preview.statement().lines(), lines.as_slice());
        assert!(preview.lines().all(|(_, m)| m == LineMatch::New));

        let outcome = ledger.commit_import(&preview, "december.csv").unwrap();

        assert_eq!(outcome.added(), 4);
        assert_eq!(outcome.skipped(), 0);
        let payees: Vec<_> = stored(&ledger, account)
            .into_iter()
            .map(|s| s.transaction.payee)
            .collect();
        assert_eq!(payees, ["Rent", "Dinner", "Lunch", "Bus"]);
        // Each outcome names the transaction its own line became.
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
                .preview_import(account, statement(lines.clone()))
                .unwrap();
            let committed = ledger.commit_import(&first, "a.csv").unwrap();
            assert_eq!(committed.added(), 3);

            // A fresh preview and the stale one both find every line imported.
            let again = ledger.preview_import(account, statement(lines)).unwrap();
            assert_eq!(kinds(again.matches()), ["already"; 3]);
            for preview in [&again, &first] {
                let outcome = ledger.commit_import(preview, "a.csv").unwrap();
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

        // The bank renamed the payee and moved the date, but kept its id. The
        // second line's fingerprint matches B's, yet its id matches A's, and
        // rule 1 comes first.
        let preview = ledger
            .preview_import(
                account,
                statement(vec![
                    line(1, -450, "COSTA COFFEE LTD", Some("A")),
                    line(2, -450, "Costa", Some("A")),
                ]),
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
            .preview_import(account, statement(vec![line(1, -450, "Costa", Some("B"))]))
            .unwrap();
        assert_eq!(preview.matches(), [LineMatch::PossibleDuplicate(a)]);
        assert_eq!(preview.possible_duplicate_count(), 1);
        assert!(!preview.is_left_out(0));

        let outcome = ledger.commit_import(&preview, "b.csv").unwrap();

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
                account,
                statement(vec![
                    line(1, -450, "Costa", Some("B")),
                    line(2, -100, "Bus", None),
                ]),
            )
            .unwrap();

        preview.set_left_out(0, true).unwrap();
        assert!(preview.is_left_out(0));
        let outcome = ledger.commit_import(&preview, "b.csv").unwrap();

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
            .preview_import(account, statement(vec![line(1, -450, "Costa", Some("B"))]))
            .unwrap();

        preview.set_left_out(0, true).unwrap();
        preview.set_left_out(0, false).unwrap();

        assert!(!preview.is_left_out(0));
        let outcome = ledger.commit_import(&preview, "b.csv").unwrap();
        assert_eq!(outcomes(&outcome), ["added"]);
    }

    #[test]
    fn only_a_possible_duplicate_can_be_left_out() {
        let ledger = Ledger::open_in_memory().unwrap();
        let account = create_account(&ledger, "Everyday", "GBP");
        import(&ledger, account, vec![line(1, -450, "Costa", None)]);
        let mut preview = ledger
            .preview_import(
                account,
                statement(vec![
                    line(1, -450, "Costa", None),
                    line(2, -100, "Bus", None),
                ]),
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
        let outcome = ledger.commit_import(&preview, "b.csv").unwrap();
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

        // |0 and |1 match A and A2 under other ids; |2 is new and keeps its
        // own index, so the two possible duplicates take |3 and |4, in file
        // order.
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
        // `costa` |0 and |2 with no |1, plus payees that share its prefix.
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

    /// ADR-0003, first case: file A holds a 9am coffee, a "since last
    /// download" file B a second, identical one from 3pm.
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
                account,
                statement(vec![line(12, -450, "Costa", Some("B-3pm"))]),
            )
            .unwrap();
        assert_eq!(kinds(preview.matches()), ["possible"]);
        ledger.commit_import(&preview, "b.csv").unwrap();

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

    /// ADR-0003, the accepted risk: the same split in files with no ids
    /// drops the 3pm coffee, because nothing tells the two apart.
    #[test]
    fn a_day_split_across_two_files_without_ids_matches_the_second_coffee_to_the_first() {
        let ledger = Ledger::open_in_memory().unwrap();
        let account = create_account(&ledger, "Everyday", "GBP");
        import(&ledger, account, vec![line(12, -450, "Costa", None)]);

        let outcome = import(&ledger, account, vec![line(12, -450, "Costa", None)]);

        assert_eq!(outcomes(&outcome), ["already"]);
        assert_eq!(stored(&ledger, account).len(), 1);
    }

    /// ADR-0003, second case: file A, oldest first, holds coffee X; file B,
    /// newest first, holds coffee Y then X, which differ only in their memos.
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
            .preview_import(account, statement(vec![y, x]))
            .unwrap();
        // Y gets |0 in file B, the same as stored X, under another id; X gets
        // |1 but matches its stored self by id.
        assert_eq!(
            preview.matches(),
            [
                LineMatch::PossibleDuplicate(x_id),
                LineMatch::AlreadyImported(x_id)
            ]
        );
        ledger.commit_import(&preview, "b.csv").unwrap();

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
    fn a_line_imported_by_another_process_after_the_preview_is_skipped() {
        let app = TempLedger::new();
        let account = create_account(&app.ledger, "Everyday", "GBP");
        let preview = app
            .ledger
            .preview_import(
                account,
                statement(vec![
                    line(1, -100, "Bus", Some("1")),
                    line(2, -200, "Bakery", None),
                    line(3, -300, "Cinema", Some("3")),
                ]),
            )
            .unwrap();
        assert_eq!(kinds(preview.matches()), ["new"; 3]);

        // Another process imports an overlapping file in the meantime.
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

        let outcome = app.ledger.commit_import(&preview, "a.csv").unwrap();

        assert_eq!(outcomes(&outcome), ["added", "already", "already"]);
        assert_eq!(stored(&app.ledger, account).len(), 3);
    }

    #[test]
    fn a_commit_whose_lines_now_match_differently_writes_nothing() {
        // Each case changes the account after the preview so that a line no
        // longer matches as the user saw it.
        let cases: [(&str, Vec<StatementLine>, &[&str], &str); 3] = [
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
        ];
        for (case, lines, seen, change) in cases {
            let app = TempLedger::new();
            let account = create_account(&app.ledger, "Everyday", "GBP");
            if seen != ["new"] {
                import(
                    &app.ledger,
                    account,
                    vec![line(1, -450, "Costa", Some("A"))],
                );
            }
            let preview = app
                .ledger
                .preview_import(account, statement(lines))
                .unwrap();
            assert_eq!(kinds(preview.matches()), seen, "{case}");

            let other = Ledger::open(&app.path).unwrap();
            other
                .write(|tx| Ok(tx.execute(change, [account.0])?))
                .unwrap();
            let before = (prints(&app.ledger, account), import_rows(&app.ledger));

            let result = app.ledger.commit_import(&preview, "a.csv");

            assert!(
                matches!(result, Err(Error::ImportPreviewOutdated)),
                "{case}: {result:?}"
            );
            assert_eq!(
                (prints(&app.ledger, account), import_rows(&app.ledger)),
                before,
                "{case}"
            );
            // Previewing again shows the line as it now stands, and commits.
            let again = app
                .ledger
                .preview_import(account, preview.statement().clone())
                .unwrap();
            app.ledger.commit_import(&again, "a.csv").unwrap();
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
            let result = ledger.preview_import(account, statement);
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

    #[test]
    fn importing_into_a_new_account_stores_the_account_and_every_line_in_one_write() {
        let ledger = Ledger::open_in_memory().unwrap();
        let lines = vec![
            line(2, -450, "Costa", None),
            line(1, -450, "Costa", None),
            line(1, -450, "Costa", None),
        ];

        let (id, outcome) = ledger
            .import_into_new_account(
                &account("Everyday", "GBP"),
                &statement(lines.clone()),
                "nov.csv",
            )
            .unwrap();

        assert_eq!(outcomes(&outcome), ["added", "added", "added"]);
        let (_, accounts) = ledger.list_accounts().unwrap();
        assert_eq!(accounts.len(), 1);
        assert_eq!(accounts[0].id, id);
        assert_eq!(accounts[0].account.name(), "Everyday");
        assert_eq!(stored(&ledger, id).len(), 3);
        assert_eq!(import_rows(&ledger), 1);
        assert_eq!(ledger.last_imported_account().unwrap(), Some(id));

        // The account now holds the lines, so the same file adds nothing.
        let again = import(&ledger, id, lines);
        assert_eq!(outcomes(&again), ["already", "already", "already"]);
    }

    #[test]
    fn importing_into_a_new_account_with_a_taken_name_writes_nothing() {
        let ledger = Ledger::open_in_memory().unwrap();
        create_account(&ledger, "Everyday", "GBP");
        let before = ledger.revision().unwrap();

        let result = ledger.import_into_new_account(
            &account("EVERYDAY", "GBP"),
            &statement(vec![line(1, -450, "Costa", None)]),
            "nov.csv",
        );

        assert!(
            matches!(result, Err(Error::DuplicateAccountName { ref existing, .. }) if existing == "Everyday"),
            "{result:?}"
        );
        assert_eq!(ledger.revision().unwrap(), before);
        assert_eq!(ledger.list_accounts().unwrap().1.len(), 1);
        assert_eq!(import_rows(&ledger), 0);
    }

    #[test]
    fn importing_into_a_new_account_in_another_currency_writes_nothing() {
        let ledger = Ledger::open_in_memory().unwrap();
        let before = ledger.revision().unwrap();

        let result = ledger.import_into_new_account(
            &account("Euro", "EUR"),
            &statement(vec![line(1, -450, "Costa", None)]),
            "nov.csv",
        );

        assert!(
            matches!(
                result,
                Err(Error::StatementCurrency { account, statement })
                    if account == currency("EUR") && statement == currency("GBP")
            ),
            "{result:?}"
        );
        assert_eq!(ledger.revision().unwrap(), before);
        assert!(ledger.list_accounts().unwrap().1.is_empty());
    }

    #[test]
    fn an_empty_file_can_create_its_account() {
        let ledger = Ledger::open_in_memory().unwrap();
        let (id, outcome) = ledger
            .import_into_new_account(
                &account("Everyday", "JPY"),
                &statement(Vec::new()),
                "empty.csv",
            )
            .unwrap();
        assert!(outcome.lines.is_empty());
        assert_eq!(ledger.last_imported_account().unwrap(), Some(id));
    }

    #[test]
    fn the_last_imported_account_is_the_one_the_newest_import_went_into() {
        let ledger = Ledger::open_in_memory().unwrap();
        assert_eq!(ledger.last_imported_account().unwrap(), None);
        let first = create_account(&ledger, "First", "GBP");
        let second = create_account(&ledger, "Second", "GBP");
        // Creating an account is not importing into it.
        assert_eq!(ledger.last_imported_account().unwrap(), None);

        import(&ledger, second, vec![line(1, -450, "Costa", None)]);
        import(&ledger, first, vec![line(2, -450, "Costa", None)]);
        assert_eq!(ledger.last_imported_account().unwrap(), Some(first));

        // An import that adds nothing is still the latest.
        import(&ledger, second, vec![line(1, -450, "Costa", None)]);
        assert_eq!(ledger.last_imported_account().unwrap(), Some(second));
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
        let result = ledger.preview_import(AccountId(42), statement(Vec::new()));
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
            .preview_import(account, statement(vec![line(1, -100, "Bus", None)]))
            .unwrap();
        app.ledger
            .write(|tx| Ok(tx.execute("DELETE FROM accounts WHERE id = ?1", [account.0])?))
            .unwrap();

        let result = app.ledger.commit_import(&preview, "a.csv");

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
                    account,
                    statement(vec![
                        line(1, -100, "Bus", None),
                        line(2, -200, "Bakery", None),
                        line(3, -300, "Cinema", None),
                    ]),
                )
                .unwrap();

            let outcome = ledger
                .commit_import(&preview, "Statement – März 2026.csv")
                .unwrap();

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
        let first = ledger.preview_import(account, unnumbered("A")).unwrap();
        ledger.commit_import(&first, "a.csv").unwrap();
        let mut preview = ledger.preview_import(account, unnumbered("B")).unwrap();
        assert_eq!(kinds(preview.matches()), ["possible"]);

        let result = ledger.commit_import(&preview, "b.csv");
        assert!(
            matches!(&result, Err(Error::MalformedFingerprint { fingerprint }) if fingerprint == "costa"),
            "{result:?}"
        );
        assert_eq!(import_rows(&ledger), 1);

        // Left out, it needs no index, so the commit goes through.
        preview.set_left_out(0, true).unwrap();
        ledger.commit_import(&preview, "b.csv").unwrap();
    }

    #[test]
    fn splits_a_fingerprint_at_its_last_separator() {
        let split = |text: &str| {
            split_occurrence(&Fingerprint::from_text(text.to_owned()))
                .map(|(stem, n)| (stem.to_owned(), n))
        };
        assert_eq!(
            split("2026-12-12|-4.50|costa coffee|12"),
            Some(("2026-12-12|-4.50|costa coffee".to_owned(), 12))
        );
        assert_eq!(
            split("2026-12-12|-4.50|a\\|b\\\\|0"),
            Some(("2026-12-12|-4.50|a\\|b\\\\".to_owned(), 0))
        );
        for bad in [
            "",
            "costa",
            "x|",
            "x|1a",
            "x|-1",
            "x| 1",
            "x|99999999999999999999999",
        ] {
            assert_eq!(split(bad), None, "{bad:?}");
        }
    }

    /// The ticket's bound: a large commit spends its write matching and
    /// inserting, not preparing. 10,000 lines, half already stored and the
    /// rest new, in a ledger that already holds 20,000 transactions.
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
            .preview_import(account, statement(lines(0, 10_000)))
            .unwrap();
        assert_eq!(preview.new_count(), 5_000);

        // Matching, numbering and inserting happen inside the write; the rest
        // is prepared before it. So the commit's whole time bounds how long
        // it holds the lock that other processes wait on.
        let started = Instant::now();
        let outcome = ledger.commit_import(&preview, "big.csv").unwrap();
        let elapsed = started.elapsed();

        assert_eq!(outcome.added(), 5_000);
        assert_eq!(outcome.skipped(), 5_000);
        // Debug builds of SQLite are several times slower than release ones;
        // the bound still leaves the 5 s busy timeout far behind.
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
