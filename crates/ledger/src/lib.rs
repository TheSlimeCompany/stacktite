mod accounts;
mod app_settings;
mod backup;
mod categories;
mod changes;
mod csv_mappings;
mod filter;
mod import;
mod migrations;
mod month_ends;
mod open_failure;
mod recurring;
mod review;
mod rules;
mod spending;
mod storage;
mod text_form;
mod today;
mod transactions;
mod transfers;

pub use accounts::{
    AccountBalance, AccountBalances, AccountContents, AccountDetails, AccountFigures, AccountId,
    CurrencyTotal, Figure, StoredAccount,
};
pub use app_settings::{ChosenPeriod, LedgerPeriod};
pub use backup::ExistingFile;
pub use categories::{CategoryId, CategoryRows, CategoryUse, StoredCategory, same_category_name};
pub use changes::Change;
pub use filter::{
    CategoryFilter, Flow, MAX_SEARCH_LENGTH, Period, PeriodEndsBeforeItStarts, Search,
    SearchTooLong, TransactionFilter, TransactionTotal, TransactionTotals,
};
pub use import::{
    AccountImports, ImportId, ImportOutcome, ImportPreview, ImportSource, ImportStart,
    ImportTarget, ImportTime, LineMatch, LineOutcome, SetCounts, StoredImport, UndoEffect,
};
pub use month_ends::{AccountMonthEnds, CurrencyMonthEnds, MonthEndBalances, TotalAtMonthEnd};
pub use open_failure::OpenFailure;
pub use recurring::{
    Cadence, NextDue, PaymentHistory, PaymentPattern, PaymentState, PriceChange, RecurringPayment,
    RecurringPaymentId, SuggestedPayment,
};
pub use review::{Review, ToReview};
pub use rules::{
    MAX_RULE_LENGTH, Rule, RuleAction, RuleEdit, RuleId, RuleMatches, RuleToOffer, RuleWords,
    RuleWordsError, SetBy, StoredRule,
};
pub use spending::{
    CashFlow, CategoryMonths, CategorySpending, CurrencyMonths, CurrencySpending, LikelyPairs,
    MonthlySpending, SpendingFigure, SpendingReport, Spent, UncategorisedSpending,
};
pub use storage::Storage;
pub use text_form::{TextFormError, TextPart};
pub use today::today;
pub use transactions::{
    MAX_PAGE_SIZE, StoredTransaction, TransactionCursor, TransactionId, TransactionPage,
};
pub use transfers::{SuggestedTransfer, TransferId, TransferSide};

use std::cell::Cell;
use std::ops::{Deref, DerefMut};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use rusqlite::{Connection, OpenFlags, Transaction, TransactionBehavior};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("could not create the data directory {path}")]
    CreateDir {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error(
        "database schema version {found} is newer than this build supports ({supported}); \
         update Stacktite"
    )]
    SchemaTooNew { found: usize, supported: usize },
    #[error("SQLite could not switch to WAL mode (journal mode is {0:?})")]
    NotWal(String),
    #[error("an account named {existing:?} already exists, so {name:?} can't be used")]
    DuplicateAccountName { name: String, existing: String },
    #[error("there is no account with id {0}")]
    UnknownAccount(AccountId),
    #[error("the account is in {account}, and its currency can't be changed to {given}")]
    AccountCurrencyFixed {
        account: stacktite_core::Currency,
        given: stacktite_core::Currency,
    },
    #[error("the account changed after its details were shown; check them again")]
    AccountChanged,
    #[error("the account's transactions or imports changed after they were counted; check again")]
    AccountContentsChanged,
    #[error("a category named {existing:?} already exists, so {name:?} can't be used")]
    DuplicateCategoryName { name: String, existing: String },
    #[error("there is no category with id {0}")]
    UnknownCategory(CategoryId),
    #[error(
        "the category {name:?} is used by {}, so it can't be deleted until {}",
        categories::users(*.transactions, *.rules),
        categories::until_free(*.transactions, *.rules)
    )]
    CategoryInUse {
        name: String,
        transactions: usize,
        rules: usize,
    },
    #[error("the category {name:?} is being deleted, so its transactions can't be moved to it")]
    MovedToDeletedCategory { name: String },
    #[error("the category's transactions or rules changed after they were counted; check again")]
    CategoryUseChanged,
    #[error("there is no rule with id {0}")]
    UnknownRule(RuleId),
    #[error("there is already a rule for {words:?}")]
    DuplicateRule { words: String },
    #[error("the transactions this rule would set changed after they were counted; check again")]
    RuleMatchesChanged,
    #[error("there is no transaction with id {0}")]
    UnknownTransaction(TransactionId),
    #[error(
        "transaction {index} of the batch is in {transaction}, \
         but its account is in {account}"
    )]
    TransactionCurrency {
        index: usize,
        account: stacktite_core::Currency,
        transaction: stacktite_core::Currency,
    },
    #[error(
        "transaction {index} of the batch has fingerprint {fingerprint:?}, \
         which the account already has"
    )]
    DuplicateFingerprint { index: usize, fingerprint: String },
    #[error("a transaction has an empty fingerprint")]
    EmptyFingerprint,
    #[error("the statement is in {statement}, but its account is in {account}")]
    StatementCurrency {
        account: stacktite_core::Currency,
        statement: stacktite_core::Currency,
    },
    #[error("line {line} of the statement is not a possible duplicate, so it can't be left out")]
    NotAPossibleDuplicate { line: usize },
    #[error("the account changed after this import was previewed; preview it again")]
    ImportPreviewOutdated,
    #[error("this import goes into an account that already exists, so it can't create one")]
    NotANewAccountImport,
    #[error("this import creates an account, but the account's details were never given")]
    NewAccountNotGiven,
    #[error("fingerprint {fingerprint:?} does not end in an occurrence index")]
    MalformedFingerprint { fingerprint: String },
    #[error("{path} is part of the ledger being copied, so the copy can't go there")]
    BackupOntoLedger { path: PathBuf },
    #[error("{path} already exists")]
    BackupFileExists { path: PathBuf },
    #[error("{path} is not a file, so the copy can't take its place")]
    BackupNotAFile { path: PathBuf },
    #[error("{beside} belongs to another database, so the copy can't go beside it")]
    BackupNameInUse { beside: PathBuf },
    #[error("could not write the copy {path}")]
    BackupWrite {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("the copy was stopped before it finished")]
    BackupStopped,
    #[error("there is no import with id {0}")]
    UnknownImport(ImportId),
    #[error("what undoing the import takes back changed after it was counted; check again")]
    UndoEffectChanged,
    #[error("this transaction isn't marked as a transfer")]
    NotATransfer,
    #[error("this transfer already has both its sides; take the transfer mark off first")]
    TransferAlreadyLinked,
    #[error("both transactions are in the same account, so no money moved between accounts")]
    TransferWithinOneAccount,
    #[error("a transfer needs money out of one account and into another, not two the same way")]
    TransferOneWay,
    #[error("a transaction with a zero amount can't be linked to another: no money moved")]
    TransferOfNothing,
    #[error("a transfer can't name the account it is in as the other account")]
    TransferNamesItsOwnAccount,
    #[error("a transfer has no category; take the transfer mark off before choosing one")]
    TransferHasNoCategory,
    #[error("these two transactions are no longer a likely transfer; check again")]
    SuggestedChanged,
    #[error("this payment no longer repeats the way it did; check again")]
    PaymentPatternChanged,
    #[error("there is no recurring payment with id {0}")]
    UnknownRecurringPayment(RecurringPaymentId),
    #[error("something has changed since, so this can't be undone")]
    ChangeOutdated,
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
}

pub type Result<T> = std::result::Result<T, Error>;

const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

const MAX_IDLE_READERS: usize = 4;

#[derive(Clone)]
pub struct Ledger {
    shared: Arc<Shared>,
}

struct Shared {
    reads: Reads,
    writer: Mutex<Connection>,
    own_commits: AtomicU64,
    outdated: AtomicBool,
    backups: backup::Backups,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Revision {
    data_version: i64,
    own_commits: u64,
}

enum Reads {
    Pool {
        path: PathBuf,
        idle: Mutex<Vec<Connection>>,
        watch: Mutex<Connection>,
    },
    Writer,
}

const _: () = {
    const fn shareable<T: Clone + Send + Sync + 'static>() {}
    shareable::<Ledger>();
};

impl Ledger {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(dir) = path.parent() {
            create_data_dir(dir).map_err(|source| Error::CreateDir {
                path: dir.to_owned(),
                source,
            })?;
        }
        let conn = Connection::open(path)?;
        conn.busy_timeout(BUSY_TIMEOUT)?;
        migrations::supported_version(&conn, migrations::MIGRATIONS)?;
        enable_wal(&conn)?;
        let reads = Reads::Pool {
            path: path.to_owned(),
            idle: Mutex::new(Vec::new()),
            watch: Mutex::new(open_reader(path)?),
        };
        Self::configure(conn, reads)
    }

    pub fn open_in_memory() -> Result<Self> {
        Self::configure(Connection::open_in_memory()?, Reads::Writer)
    }

    fn configure(mut writer: Connection, reads: Reads) -> Result<Self> {
        writer.busy_timeout(BUSY_TIMEOUT)?;
        writer.pragma_update(None, "foreign_keys", "ON")?;
        writer.pragma_update(None, "synchronous", "FULL")?;
        writer.pragma_update(None, "fullfsync", "ON")?;
        writer.pragma_update(None, "wal_autocheckpoint", 1)?;
        filter::register_search(&writer)?;
        migrations::migrate(&mut writer, migrations::MIGRATIONS)?;
        Ok(Self {
            shared: Arc::new(Shared {
                reads,
                writer: Mutex::new(writer),
                own_commits: AtomicU64::new(0),
                outdated: AtomicBool::new(false),
                backups: backup::Backups::default(),
            }),
        })
    }

    pub fn schema_version(&self) -> Result<usize> {
        self.read(migrations::user_version)
    }

    pub fn is_outdated(&self) -> bool {
        self.shared.outdated.load(Ordering::Acquire)
    }

    pub fn revision(&self) -> Result<Revision> {
        let own_commits = self.shared.own_commits.load(Ordering::Acquire);
        let data_version = match &self.shared.reads {
            Reads::Pool { watch, .. } => {
                let watch = lock(watch);
                let data_version =
                    watch.pragma_query_value(None, "data_version", |row| row.get(0))?;
                self.refuse_newer_schema(&watch)?;
                data_version
            }
            Reads::Writer => 0,
        };
        Ok(Revision {
            data_version,
            own_commits,
        })
    }

    pub(crate) fn write<T>(&self, write: impl FnOnce(&Transaction<'_>) -> Result<T>) -> Result<T> {
        let _closure = InClosure::enter("write");
        let mut writer = lock(&self.shared.writer);
        let tx = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        self.refuse_newer_schema(&tx)?;
        let value = write(&tx)?;
        tx.commit()?;
        self.shared.own_commits.fetch_add(1, Ordering::Release);
        Ok(value)
    }

    pub(crate) fn read_with_revision<T>(
        &self,
        read: impl FnOnce(&Connection) -> Result<T>,
    ) -> Result<(Revision, T)> {
        let revision = self.revision()?;
        let value = self.read(read)?;
        Ok((revision, value))
    }

    pub(crate) fn read<T>(&self, read: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        let _closure = InClosure::enter("read");
        let read = |conn: &Connection| {
            self.refuse_newer_schema(conn)?;
            read(conn)
        };
        match &self.shared.reads {
            Reads::Pool { path, idle, .. } => {
                let pooled = lock(idle).pop();
                let mut conn = match pooled {
                    Some(conn) => conn,
                    None => open_reader(path)?,
                };
                let result = in_snapshot(&mut conn, read);
                let mut idle = lock(idle);
                if idle.len() < MAX_IDLE_READERS {
                    idle.push(conn);
                }
                result
            }
            Reads::Writer => {
                let mut writer = lock(&self.shared.writer);
                let mut conn = QueryOnly::new(&mut writer)?;
                in_snapshot(&mut conn, read)
            }
        }
    }

    fn refuse_newer_schema(&self, conn: &Connection) -> Result<()> {
        let checked = migrations::supported_version(conn, migrations::MIGRATIONS);
        if matches!(checked, Err(Error::SchemaTooNew { .. })) {
            self.shared.outdated.store(true, Ordering::Release);
        }
        checked.map(drop)
    }
}

fn create_data_dir(dir: &Path) -> std::io::Result<()> {
    if dir.as_os_str().is_empty() {
        return Ok(());
    }
    if let Some(parent) = dir.parent() {
        std::fs::create_dir_all(parent)?;
    }
    match create_private_dir(dir) {
        Err(_) if dir.is_dir() => Ok(()),
        result => result,
    }
}

#[cfg(unix)]
fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;

    std::fs::DirBuilder::new().mode(0o700).create(dir)
}

#[cfg(not(unix))]
fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir(dir)
}

fn enable_wal(conn: &Connection) -> Result<()> {
    let mode: String = conn.pragma_query_value(None, "journal_mode", |row| row.get(0))?;
    if mode.eq_ignore_ascii_case("wal") {
        return Ok(());
    }
    let deadline = Instant::now() + BUSY_TIMEOUT;
    let mode: String = loop {
        match conn.pragma_update_and_check(None, "journal_mode", "WAL", |row| row.get(0)) {
            Err(rusqlite::Error::SqliteFailure(failure, _))
                if failure.code == rusqlite::ErrorCode::DatabaseBusy
                    && Instant::now() < deadline =>
            {
                std::thread::sleep(Duration::from_millis(5));
            }
            result => break result?,
        }
    };
    if !mode.eq_ignore_ascii_case("wal") {
        return Err(Error::NotWal(mode));
    }
    Ok(())
}

fn open_reader(path: &Path) -> Result<Connection> {
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY
        | OpenFlags::SQLITE_OPEN_URI
        | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let conn = Connection::open_with_flags(path, flags)?;
    conn.busy_timeout(BUSY_TIMEOUT)?;
    filter::register_search(&conn)?;
    Ok(conn)
}

fn in_snapshot<T>(conn: &mut Connection, read: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Deferred)?;
    let value = read(&tx)?;
    tx.finish()?;
    Ok(value)
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

thread_local! {
    static IN_CLOSURE: Cell<bool> = const { Cell::new(false) };
}

struct InClosure;

impl InClosure {
    fn enter(method: &str) -> Self {
        let nested = IN_CLOSURE.replace(true);
        assert!(
            !nested,
            "Ledger::{method} was called inside a read or write closure, which would \
             deadlock; pass the closure's connection to helpers instead"
        );
        Self
    }
}

impl Drop for InClosure {
    fn drop(&mut self) {
        IN_CLOSURE.set(false);
    }
}

struct QueryOnly<'c>(&'c mut Connection);

impl<'c> QueryOnly<'c> {
    fn new(conn: &'c mut Connection) -> Result<Self> {
        conn.pragma_update(None, "query_only", true)?;
        Ok(Self(conn))
    }
}

impl Drop for QueryOnly<'_> {
    fn drop(&mut self) {
        let _ = self.0.pragma_update(None, "query_only", false);
    }
}

impl Deref for QueryOnly<'_> {
    type Target = Connection;

    fn deref(&self) -> &Connection {
        self.0
    }
}

impl DerefMut for QueryOnly<'_> {
    fn deref_mut(&mut self) -> &mut Connection {
        self.0
    }
}

#[cfg(any(test, feature = "test-support"))]
impl Ledger {
    pub fn upgrade_as_a_newer_build_would(&self) -> Result<()> {
        self.write(|tx| {
            let newer = migrations::MIGRATIONS.len() + 1;
            let newer = i64::try_from(newer).expect("migration count fits in i64");
            Ok(tx.pragma_update(None, "user_version", newer)?)
        })
    }
}

#[cfg(test)]
pub(crate) struct TempLedger {
    pub ledger: Ledger,
    pub path: PathBuf,
    _dir: tempfile::TempDir,
}

#[cfg(test)]
impl TempLedger {
    pub fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("stacktite.db");
        let ledger = Ledger::open(&path).unwrap();
        Self {
            ledger,
            path,
            _dir: dir,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::sync::mpsc;
    use std::thread;

    use super::*;

    #[test]
    fn error_messages_never_show_rust_type_names() {
        let currency = stacktite_core::Currency::new("GBP").unwrap();
        let errors = [
            Error::CreateDir {
                path: PathBuf::from("/data"),
                source: std::io::Error::other("denied"),
            },
            Error::SchemaTooNew {
                found: 9,
                supported: 2,
            },
            Error::NotWal("delete".to_owned()),
            Error::DuplicateAccountName {
                name: "everyday".to_owned(),
                existing: "Everyday".to_owned(),
            },
            Error::UnknownAccount(AccountId(42)),
            Error::AccountCurrencyFixed {
                account: currency,
                given: currency,
            },
            Error::AccountChanged,
            Error::AccountContentsChanged,
            Error::DuplicateCategoryName {
                name: "groceries".to_owned(),
                existing: "Groceries".to_owned(),
            },
            Error::UnknownCategory(CategoryId(7)),
            Error::CategoryInUse {
                name: "Groceries".to_owned(),
                transactions: 3,
                rules: 1,
            },
            Error::UnknownRule(RuleId(5)),
            Error::DuplicateRule {
                words: "LANTERN COFFEE".to_owned(),
            },
            Error::RuleMatchesChanged,
            Error::MovedToDeletedCategory {
                name: "Groceries".to_owned(),
            },
            Error::UnknownTransaction(TransactionId(9)),
            Error::TransactionCurrency {
                index: 3,
                account: currency,
                transaction: currency,
            },
            Error::DuplicateFingerprint {
                index: 1,
                fingerprint: "print".to_owned(),
            },
            Error::EmptyFingerprint,
            Error::StatementCurrency {
                account: currency,
                statement: currency,
            },
            Error::NotAPossibleDuplicate { line: 3 },
            Error::ImportPreviewOutdated,
            Error::NotANewAccountImport,
            Error::NewAccountNotGiven,
            Error::MalformedFingerprint {
                fingerprint: "print".to_owned(),
            },
            Error::BackupOntoLedger {
                path: PathBuf::from("/data/stacktite.db"),
            },
            Error::BackupFileExists {
                path: PathBuf::from("/copies/stacktite.db"),
            },
            Error::BackupNotAFile {
                path: PathBuf::from("/copies"),
            },
            Error::BackupNameInUse {
                beside: PathBuf::from("/copies/stacktite.db-wal"),
            },
            Error::BackupWrite {
                path: PathBuf::from("/copies/stacktite.db"),
                source: std::io::Error::other("denied"),
            },
            Error::BackupStopped,
            Error::UnknownImport(ImportId(5)),
            Error::UndoEffectChanged,
            Error::NotATransfer,
            Error::TransferAlreadyLinked,
            Error::TransferWithinOneAccount,
            Error::TransferOneWay,
            Error::TransferOfNothing,
            Error::TransferNamesItsOwnAccount,
            Error::TransferHasNoCategory,
            Error::SuggestedChanged,
            Error::PaymentPatternChanged,
            Error::UnknownRecurringPayment(RecurringPaymentId(4)),
            Error::ChangeOutdated,
            Error::Sqlite(rusqlite::Error::QueryReturnedNoRows),
        ];

        for error in errors {
            let message = error.to_string();
            for pattern in [
                "AccountId(",
                "CategoryId(",
                "Currency(",
                "ImportId(",
                "RecurringPaymentId(",
                "TransactionId(",
                "TransferId(",
                "Some(",
                "None",
            ] {
                assert!(!message.contains(pattern), "{message}");
            }
        }
    }

    fn create_scratch(ledger: &Ledger) {
        ledger
            .write(|tx| Ok(tx.execute_batch("CREATE TABLE scratch (x INTEGER)")?))
            .unwrap();
    }

    fn insert(tx: &Transaction<'_>, x: i64) -> Result<()> {
        tx.execute("INSERT INTO scratch VALUES (?1)", [x])?;
        Ok(())
    }

    struct OpenWrite {
        release: mpsc::Sender<()>,
        thread: thread::JoinHandle<Result<()>>,
    }

    impl OpenWrite {
        fn start(ledger: &Ledger) -> Self {
            let (opened, wait_opened) = mpsc::channel();
            let (release, wait_release) = mpsc::channel::<()>();
            let ledger = ledger.clone();
            let thread = thread::spawn(move || {
                ledger.write(|tx| {
                    insert(tx, 1)?;
                    opened.send(()).unwrap();
                    wait_release.recv().unwrap();
                    Ok(())
                })
            });
            wait_opened.recv().unwrap();
            Self { release, thread }
        }

        fn commit(self) {
            self.release.send(()).unwrap();
            self.thread.join().unwrap().unwrap();
        }
    }

    fn scratch_rows(ledger: &Ledger) -> i64 {
        ledger
            .read(|conn| Ok(conn.query_row("SELECT count(*) FROM scratch", [], |row| row.get(0))?))
            .unwrap()
    }

    #[test]
    fn opens_file_in_wal_mode_and_creates_directory() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested/stacktite.db");

        let ledger = Ledger::open(&path).unwrap();

        assert!(path.exists());
        let mode: String = ledger
            .read(|conn| Ok(conn.pragma_query_value(None, "journal_mode", |row| row.get(0))?))
            .unwrap();
        assert_eq!(mode, "wal");
        assert_eq!(
            ledger.schema_version().unwrap(),
            migrations::MIGRATIONS.len()
        );
    }

    #[cfg(unix)]
    fn mode(dir: &Path) -> u32 {
        use std::os::unix::fs::PermissionsExt;

        std::fs::metadata(dir).unwrap().permissions().mode() & 0o7777
    }

    #[cfg(unix)]
    #[test]
    fn only_the_data_directory_itself_is_created_private() {
        let dir = tempfile::tempdir().unwrap();
        let usual = dir.path().join("usual");
        std::fs::create_dir(&usual).unwrap();
        let data = dir.path().join("missing/share/stacktite");

        Ledger::open(&data.join("stacktite.db")).unwrap();

        assert_eq!(mode(&data), 0o700);
        for above in ["missing", "missing/share"] {
            assert_eq!(mode(&dir.path().join(above)), mode(&usual), "{above}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_data_directory_that_already_exists_keeps_its_permissions() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("stacktite");
        std::fs::create_dir(&data).unwrap();
        std::fs::set_permissions(&data, std::fs::Permissions::from_mode(0o755)).unwrap();

        Ledger::open(&data.join("stacktite.db")).unwrap();

        assert_eq!(mode(&data), 0o755);
    }

    #[test]
    fn creating_one_data_directory_from_several_threads_always_succeeds() {
        for _ in 0..200 {
            let dir = tempfile::tempdir().unwrap();
            let data = dir.path().join("missing/share/stacktite");
            let barrier = std::sync::Barrier::new(4);
            thread::scope(|scope| {
                for _ in 0..4 {
                    scope.spawn(|| {
                        barrier.wait();
                        create_data_dir(&data).unwrap();
                    });
                }
            });
            assert!(data.is_dir());
        }
    }

    #[test]
    fn a_file_where_the_data_directory_belongs_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("stacktite");
        std::fs::write(&data, "").unwrap();

        let result = Ledger::open(&data.join("stacktite.db"));

        assert!(matches!(result, Err(Error::CreateDir { path, .. }) if path == data));
    }

    #[test]
    fn a_path_with_no_directory_needs_none_created() {
        create_data_dir(Path::new("stacktite.db").parent().unwrap()).unwrap();
    }

    #[test]
    fn the_writer_flushes_every_commit_to_disk() {
        const FULL: i64 = 2;
        let file = TempLedger::new();

        let synchronous: i64 = file
            .ledger
            .write(|tx| Ok(tx.pragma_query_value(None, "synchronous", |row| row.get(0))?))
            .unwrap();

        assert_eq!(synchronous, FULL);
    }

    #[test]
    fn the_writer_asks_for_a_flush_past_the_drives_cache() {
        let file = TempLedger::new();

        let fullfsync: bool = file
            .ledger
            .write(|tx| Ok(tx.pragma_query_value(None, "fullfsync", |row| row.get(0))?))
            .unwrap();

        assert!(fullfsync);
    }

    fn copied_accounts(path: &Path) -> Vec<String> {
        let dir = tempfile::tempdir().unwrap();
        let copy = dir.path().join("copy.db");
        std::fs::copy(path, &copy).unwrap();
        let conn = Connection::open(&copy).unwrap();
        let mut statement = conn
            .prepare("SELECT name FROM accounts ORDER BY id")
            .unwrap();
        let names = statement.query_map([], |row| row.get(0)).unwrap();
        names.collect::<rusqlite::Result<_>>().unwrap()
    }

    fn create_account(ledger: &Ledger, name: &str) {
        let currency = stacktite_core::Currency::new("GBP").unwrap();
        let kind = stacktite_core::AccountKind::Cash;
        let account = stacktite_core::Account::new(name, kind, currency, None).unwrap();
        ledger.create_account(&account).unwrap();
    }

    #[test]
    fn a_copy_of_the_one_file_holds_every_commit_while_the_ledger_is_open() {
        let app = TempLedger::new();
        let mcp = Ledger::open(&app.path).unwrap();
        assert!(copied_accounts(&app.path).is_empty());

        create_account(&app.ledger, "Everyday");
        assert_eq!(copied_accounts(&app.path), ["Everyday"]);

        create_account(&mcp, "Savings");
        app.ledger.list_accounts().unwrap();
        create_account(&app.ledger, "Wallet");
        assert_eq!(
            copied_accounts(&app.path),
            ["Everyday", "Savings", "Wallet"]
        );
    }

    #[test]
    fn closing_the_ledger_folds_the_wal_into_the_one_file() {
        let TempLedger { ledger, path, _dir } = TempLedger::new();
        let wal = PathBuf::from(format!("{}-wal", path.display()));
        let mut reader = open_reader(&path).unwrap();
        let snapshot = reader.transaction().unwrap();
        snapshot
            .query_row("SELECT count(*) FROM accounts", [], |row| {
                row.get::<_, i64>(0)
            })
            .unwrap();
        create_account(&ledger, "Everyday");
        assert!(
            copied_accounts(&path).is_empty(),
            "the open snapshot should hold the commit in the WAL"
        );
        drop(snapshot);
        drop(reader);
        ledger.list_accounts().unwrap();

        drop(ledger);

        assert!(!wal.exists());
        assert_eq!(copied_accounts(&path), ["Everyday"]);
    }

    #[test]
    fn revision_changes_when_another_process_commits() {
        let app = TempLedger::new();
        let before = app.ledger.revision().unwrap();

        let mcp = Ledger::open(&app.path).unwrap();
        create_scratch(&mcp);

        assert_ne!(app.ledger.revision().unwrap(), before);
    }

    #[test]
    fn revision_changes_when_this_process_commits() {
        let file = TempLedger::new();
        for app in [file.ledger.clone(), Ledger::open_in_memory().unwrap()] {
            let before = app.revision().unwrap();
            create_scratch(&app.clone());
            assert_ne!(app.revision().unwrap(), before);
        }
    }

    #[test]
    fn revision_is_stable_without_commits() {
        let file = TempLedger::new();
        for app in [file.ledger.clone(), Ledger::open_in_memory().unwrap()] {
            create_scratch(&app);
            let before = app.revision().unwrap();

            scratch_rows(&app);
            let failed: Result<()> = app.write(|tx| {
                insert(tx, 1)?;
                Err(rusqlite::Error::QueryReturnedNoRows.into())
            });

            assert!(failed.is_err());
            assert_eq!(app.revision().unwrap(), before);
        }
    }

    #[test]
    fn clones_share_one_database() {
        let ledger = Ledger::open_in_memory().unwrap();
        let other = ledger.clone();
        create_scratch(&ledger);
        other.write(|tx| insert(tx, 1)).unwrap();
        assert_eq!(scratch_rows(&ledger), 1);
    }

    #[test]
    fn failed_write_rolls_back() {
        let ledger = Ledger::open_in_memory().unwrap();
        create_scratch(&ledger);

        let result: Result<()> = ledger.write(|tx| {
            insert(tx, 1)?;
            Err(rusqlite::Error::QueryReturnedNoRows.into())
        });

        assert!(result.is_err());
        assert_eq!(scratch_rows(&ledger), 0);
    }

    #[test]
    fn panicking_write_rolls_back_and_the_ledger_stays_usable() {
        let ledger = Ledger::open_in_memory().unwrap();
        create_scratch(&ledger);

        let panicked = catch_unwind(AssertUnwindSafe(|| {
            ledger.write(|tx| -> Result<()> {
                insert(tx, 1)?;
                panic!("bug in a use case");
            })
        }));

        assert!(panicked.is_err());
        assert_eq!(scratch_rows(&ledger), 0);
        ledger.write(|tx| insert(tx, 2)).unwrap();
        assert_eq!(scratch_rows(&ledger), 1);
    }

    #[test]
    fn reads_cannot_write() {
        let file = TempLedger::new();
        for ledger in [file.ledger.clone(), Ledger::open_in_memory().unwrap()] {
            create_scratch(&ledger);

            let result =
                ledger.read(|conn| Ok(conn.execute("INSERT INTO scratch VALUES (1)", [])?));

            assert!(matches!(result, Err(Error::Sqlite(_))), "{result:?}");
            ledger.write(|tx| insert(tx, 1)).unwrap();
            assert_eq!(scratch_rows(&ledger), 1);
        }
    }

    #[test]
    fn reads_see_the_last_commit_while_a_write_is_open() {
        let file = TempLedger::new();
        create_scratch(&file.ledger);
        let write = OpenWrite::start(&file.ledger);

        assert_eq!(scratch_rows(&file.ledger), 0);

        write.commit();
        assert_eq!(scratch_rows(&file.ledger), 1);
    }

    #[test]
    fn revision_does_not_wait_for_an_open_write() {
        let file = TempLedger::new();
        for ledger in [file.ledger.clone(), Ledger::open_in_memory().unwrap()] {
            create_scratch(&ledger);
            let before = ledger.revision().unwrap();
            let write = OpenWrite::start(&ledger);

            let (done, wait_done) = mpsc::channel();
            let poller = ledger.clone();
            thread::spawn(move || done.send(poller.revision()).unwrap());
            let during = wait_done.recv_timeout(Duration::from_secs(2));

            write.commit();
            let during = during.expect("revision() waited for the open write");
            assert_eq!(during.unwrap(), before, "an uncommitted write changed it");
            assert_ne!(ledger.revision().unwrap(), before);
        }
    }

    #[test]
    fn read_with_revision_pairs_the_value_with_the_revision_before_it() {
        let file = TempLedger::new();
        for ledger in [file.ledger.clone(), Ledger::open_in_memory().unwrap()] {
            create_scratch(&ledger);

            let (revision, rows) = ledger
                .read_with_revision(|conn| {
                    Ok(conn.query_row("SELECT count(*) FROM scratch", [], |row| {
                        row.get::<_, i64>(0)
                    })?)
                })
                .unwrap();

            assert_eq!(rows, 0);
            assert_eq!(revision, ledger.revision().unwrap());
            ledger.write(|tx| insert(tx, 1)).unwrap();
            assert_ne!(revision, ledger.revision().unwrap());
        }
    }

    fn upgrade_to_a_newer_build(path: &Path) {
        let mut conn = Connection::open(path).unwrap();
        let mut newer = migrations::MIGRATIONS.to_vec();
        newer.push("CREATE TABLE from_a_newer_build (id INTEGER PRIMARY KEY);");
        migrations::migrate(&mut conn, &newer).unwrap();
    }

    fn assert_too_new<T: std::fmt::Debug>(result: Result<T>) {
        let known = migrations::MIGRATIONS.len();
        assert!(
            matches!(
                result,
                Err(Error::SchemaTooNew { found, supported })
                    if found == known + 1 && supported == known
            ),
            "{result:?}"
        );
    }

    #[test]
    fn a_write_after_a_newer_migration_is_refused_and_stores_nothing() {
        let app = TempLedger::new();
        create_scratch(&app.ledger);
        app.ledger.write(|tx| insert(tx, 1)).unwrap();

        upgrade_to_a_newer_build(&app.path);

        assert_too_new(app.ledger.write(|tx| insert(tx, 2)));
        let stored: i64 = Connection::open(&app.path)
            .unwrap()
            .query_row("SELECT count(*) FROM scratch", [], |row| row.get(0))
            .unwrap();
        assert_eq!(stored, 1);
    }

    #[test]
    fn a_read_after_a_newer_migration_is_refused_on_pooled_and_new_connections() {
        let app = TempLedger::new();
        app.ledger.list_accounts().unwrap();

        upgrade_to_a_newer_build(&app.path);

        assert_too_new(app.ledger.read(|_| Ok(())));
        let Reads::Pool { idle, .. } = &app.ledger.shared.reads else {
            panic!("a ledger on a file reads through a pool");
        };
        lock(idle).clear();
        assert_too_new(app.ledger.read(|_| Ok(())));
    }

    #[test]
    fn a_read_that_passed_the_check_never_sees_a_migration_that_lands_during_it() {
        let app = TempLedger::new();

        let seen = app.ledger.read(|conn| {
            upgrade_to_a_newer_build(&app.path);
            migrations::user_version(conn)
        });

        assert_eq!(seen.unwrap(), migrations::MIGRATIONS.len());
        assert_too_new(app.ledger.read(|_| Ok(())));
    }

    #[test]
    fn a_ledger_in_memory_refuses_a_newer_schema_too() {
        let ledger = Ledger::open_in_memory().unwrap();
        ledger.upgrade_as_a_newer_build_would().unwrap();

        assert_too_new(ledger.read(|_| Ok(())));
        assert_too_new(ledger.write(|_| Ok(())));
    }

    #[test]
    fn the_revision_reports_a_newer_schema_without_a_use_case_running() {
        let app = TempLedger::new();
        app.ledger.revision().unwrap();
        assert!(!app.ledger.is_outdated());

        upgrade_to_a_newer_build(&app.path);

        assert_too_new(app.ledger.revision());
        assert!(app.ledger.is_outdated());
    }

    #[test]
    fn every_clone_knows_it_is_outdated_as_soon_as_one_call_is_refused() {
        let calls: [fn(&Ledger); 2] = [
            |ledger| assert_too_new(ledger.read(|_| Ok(()))),
            |ledger| assert_too_new(ledger.write(|_| Ok(()))),
        ];
        for call in calls {
            let app = TempLedger::new();
            let clone = app.ledger.clone();
            upgrade_to_a_newer_build(&app.path);
            assert!(!clone.is_outdated());

            call(&app.ledger);

            assert!(clone.is_outdated());
        }
    }

    #[test]
    fn a_call_that_fails_for_another_reason_does_not_make_the_ledger_outdated() {
        let app = TempLedger::new();
        let failed: Result<()> = app
            .ledger
            .write(|_| Err(rusqlite::Error::QueryReturnedNoRows.into()));
        assert!(failed.is_err());
        assert!(!app.ledger.is_outdated());
    }

    #[test]
    fn nested_calls_panic_instead_of_deadlocking() {
        let file = TempLedger::new();
        for ledger in [file.ledger.clone(), Ledger::open_in_memory().unwrap()] {
            create_scratch(&ledger);
            let nested: [(&str, &dyn Fn() -> Result<()>); 4] = [
                ("write in write", &|| {
                    ledger.write(|_| ledger.write(|_| Ok(())))
                }),
                ("read in write", &|| {
                    ledger.write(|_| ledger.read(|_| Ok(())))
                }),
                ("read in read", &|| ledger.read(|_| ledger.read(|_| Ok(())))),
                ("write in read", &|| {
                    ledger.read(|_| ledger.write(|_| Ok(())))
                }),
            ];

            for (case, call) in nested {
                let panic = catch_unwind(AssertUnwindSafe(call)).expect_err(case);
                let message = panic.downcast_ref::<String>().map_or("", String::as_str);
                assert!(
                    message.contains("inside a read or write closure"),
                    "{case}: {message}"
                );
            }

            ledger
                .write(|tx| {
                    ledger.revision()?;
                    insert(tx, 1)
                })
                .unwrap();
            assert_eq!(scratch_rows(&ledger), 1);
        }
    }

    #[test]
    fn concurrent_writes_from_clones_all_land() {
        let file = TempLedger::new();
        create_scratch(&file.ledger);

        let threads: Vec<_> = (0..4)
            .map(|t| {
                let ledger = file.ledger.clone();
                thread::spawn(move || {
                    for i in 0..25 {
                        ledger.write(|tx| insert(tx, t * 100 + i)).unwrap();
                        scratch_rows(&ledger);
                    }
                })
            })
            .collect();
        for thread in threads {
            thread.join().unwrap();
        }

        assert_eq!(scratch_rows(&file.ledger), 100);
    }
}
