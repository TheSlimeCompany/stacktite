//! The ledger: Stacktite's only data API.
//!
//! The GUI, the MCP server and the CLI all go through [`Ledger`]; SQL never leaks
//! out of this crate. It owns the SQLite schema and its migrations. Several
//! processes may open the same file at once (the app and one MCP server per AI
//! client), which SQLite's WAL mode allows. See `docs/adr/0001`.
//!
//! Inside one process, [`Ledger`] is a cheap, cloneable handle that any thread may
//! use. Its connections and the locking between them stay behind it, so frontends
//! never choose a concurrency policy of their own.

mod accounts;
mod categories;
mod csv_mappings;
mod import;
mod migrations;
mod transactions;

pub use accounts::{AccountBalance, AccountBalances, AccountId, CurrencyTotal, StoredAccount};
pub use categories::{CategoryId, StoredCategory};
pub use import::{ImportId, ImportOutcome, ImportPreview, ImportSource, LineMatch, LineOutcome};
pub use transactions::{
    MAX_PAGE_SIZE, StoredTransaction, TransactionCursor, TransactionId, TransactionPage,
};

use std::cell::Cell;
use std::ops::{Deref, DerefMut};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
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
    /// Account names are unique ignoring case, accent encoding, compatibility
    /// forms and whitespace (see `Ledger::create_account`). `existing` is the
    /// stored account's name as it was typed.
    #[error("an account named {existing:?} already exists, so {name:?} can't be used")]
    DuplicateAccountName { name: String, existing: String },
    /// No account has this id.
    #[error("there is no account with id {0}")]
    UnknownAccount(AccountId),
    /// Category names are unique by the same rule as account names (see
    /// `Ledger::create_category`). `existing` is the stored category's name
    /// as it was typed.
    #[error("a category named {existing:?} already exists, so {name:?} can't be used")]
    DuplicateCategoryName { name: String, existing: String },
    /// No category has this id, perhaps because it was deleted.
    #[error("there is no category with id {0}")]
    UnknownCategory(CategoryId),
    /// A category can't be deleted while transactions use it. `transactions`
    /// is how many do, so the app can offer to move them first.
    #[error(
        "the category {name:?} is used by {transactions} {}, so it can't be deleted \
         until {} moved to another category",
        if *.transactions == 1 { "transaction" } else { "transactions" },
        if *.transactions == 1 { "it is" } else { "they are" }
    )]
    CategoryInUse { name: String, transactions: usize },
    /// No transaction has this id.
    #[error("there is no transaction with id {0}")]
    UnknownTransaction(TransactionId),
    /// An account's balance, or the total of every account in one currency,
    /// is too large to hold in minor units.
    #[error("a balance in {0} is too large to hold")]
    BalanceOverflow(stacktite_core::Currency),
    /// An account holds one currency, so every transaction in it must be in
    /// that currency. `index` is the zero-based position, in the slice given
    /// to `insert_transactions`, of the first transaction in another currency.
    #[error(
        "transaction {index} of the batch is in {transaction}, \
         but its account is in {account}"
    )]
    TransactionCurrency {
        index: usize,
        account: stacktite_core::Currency,
        transaction: stacktite_core::Currency,
    },
    /// The account already has a transaction with this fingerprint, which
    /// must be unique within an account (ADR-0003). `index` is the zero-based
    /// position, in the slice given to `insert_transactions`, of the
    /// transaction whose insert failed: for a fingerprint repeated within the
    /// slice, the later of the two.
    #[error(
        "transaction {index} of the batch has fingerprint {fingerprint:?}, \
         which the account already has"
    )]
    DuplicateFingerprint { index: usize, fingerprint: String },
    /// A transaction has an empty fingerprint. Every transaction needs one,
    /// because it is what stops a re-imported file from storing it twice.
    #[error("a transaction has an empty fingerprint")]
    EmptyFingerprint,
    /// A statement can only be imported into an account in its own
    /// currency. Nothing is converted.
    #[error("the statement is in {statement}, but its account is in {account}")]
    StatementCurrency {
        account: stacktite_core::Currency,
        statement: stacktite_core::Currency,
    },
    /// Only a line the preview marked as a possible duplicate can be left out
    /// of an import. `line` is the line's zero-based position in the file.
    #[error("line {line} of the statement is not a possible duplicate, so it can't be left out")]
    NotAPossibleDuplicate { line: usize },
    /// Since the import was previewed, a line has come to match the account's
    /// transactions differently, other than by being imported meanwhile.
    /// Nothing was written; preview the import again so the user sees it as
    /// it now stands.
    #[error("the account changed after this import was previewed; preview it again")]
    ImportPreviewOutdated,
    /// A possible duplicate's fingerprint doesn't end in an occurrence index
    /// (ADR-0003), so it can't be given the next free one.
    #[error("fingerprint {fingerprint:?} does not end in an occurrence index")]
    MalformedFingerprint { fingerprint: String },
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
}

pub type Result<T> = std::result::Result<T, Error>;

/// How long a write waits for another process's write to finish before failing.
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

/// Read connections kept open for reuse once their read finishes. More may be
/// open at once while many threads read; the extras close when they finish.
const MAX_IDLE_READERS: usize = 4;

/// A handle to the ledger. Cloning is cheap (one reference count), and every
/// clone shares the same connections, so hand a clone to each thread or task.
///
/// Behind the handle there is one write connection and, for a file, a pool of
/// read-only connections plus one more that only watches for commits:
///
/// - Writes run one at a time per process, each in an `IMMEDIATE` transaction
///   that exists only for the duration of a synchronous closure. A write can't
///   be held open across an `await` or a frame, which keeps it short, as
///   ADR-0001 requires: other processes wait on the same lock.
/// - Reads run in their own snapshot on a read-only connection, so they never
///   wait for a write in progress and never see half of one.
/// - [`revision`](Self::revision) never waits for a write, so polling it stays cheap.
///
/// Calls block the calling thread on SQLite, so the UI makes them from the
/// background executor, not from the main thread.
///
/// Code inside a `read` or `write` closure must not call `read` or `write` on any
/// ledger: that would deadlock, so it panics instead. Helpers that a use case
/// composes take the closure's `&Connection` or `&Transaction`, never `&Ledger`.
#[derive(Clone)]
pub struct Ledger {
    shared: Arc<Shared>,
}

struct Shared {
    /// The only connection that writes. Holding this lock owns the write transaction.
    writer: Mutex<Connection>,
    /// Commits made through `writer`, counted once each has committed.
    own_commits: AtomicU64,
    reads: Reads,
}

/// Where a ledger's database stood at one moment. Two revisions from the same
/// ledger (or its clones) are equal only if no commit landed between them, from
/// this process or any other. Revisions from different ledgers don't compare.
///
/// Revisions only compare for equality: they say *that* the data changed, not
/// how or in which order. Use cases that load data for a view return the
/// revision they read at, so the view can poll [`Ledger::revision`] and reload
/// when it differs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Revision {
    /// SQLite's `data_version` on the watch connection, which moves whenever any
    /// other connection commits. Always 0 in memory, where no other can exist.
    data_version: i64,
    /// Covers this process's commits in memory. In a file the watch connection
    /// already sees them; counting them anyway keeps both backends alike.
    own_commits: u64,
}

enum Reads {
    /// Read-only connections to the database file, opened on demand.
    Pool {
        path: PathBuf,
        idle: Mutex<Vec<Connection>>,
        /// A read-only connection used only to ask for `data_version`, so
        /// [`Ledger::revision`] never waits for the writer or a reader.
        watch: Mutex<Connection>,
    },
    /// An in-memory database lives in a single connection, so reads take turns
    /// with writes on it, with writing switched off while they run.
    Writer,
}

// Frontends rely on this: the UI moves clones onto background threads and the
// MCP server may serve tool calls concurrently.
const _: () = {
    const fn shareable<T: Clone + Send + Sync + 'static>() {}
    shareable::<Ledger>();
};

impl Ledger {
    /// Opens the ledger at `path`, creating the file and its directory if needed,
    /// and brings the schema up to date.
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|source| Error::CreateDir {
                path: dir.to_owned(),
                source,
            })?;
        }
        let conn = Connection::open(path)?;
        conn.busy_timeout(BUSY_TIMEOUT)?;
        enable_wal(&conn)?;
        let reads = Reads::Pool {
            path: path.to_owned(),
            idle: Mutex::new(Vec::new()),
            watch: Mutex::new(open_reader(path)?),
        };
        Self::configure(conn, reads)
    }

    /// An in-memory ledger for tests and previews. Nothing is persisted.
    pub fn open_in_memory() -> Result<Self> {
        Self::configure(Connection::open_in_memory()?, Reads::Writer)
    }

    fn configure(mut writer: Connection, reads: Reads) -> Result<Self> {
        writer.busy_timeout(BUSY_TIMEOUT)?;
        writer.pragma_update(None, "foreign_keys", "ON")?;
        // NORMAL is durable in WAL mode except for the last commits before a power loss.
        writer.pragma_update(None, "synchronous", "NORMAL")?;
        migrations::migrate(&mut writer, migrations::MIGRATIONS)?;
        Ok(Self {
            shared: Arc::new(Shared {
                writer: Mutex::new(writer),
                own_commits: AtomicU64::new(0),
                reads,
            }),
        })
    }

    /// The schema version this database is at.
    pub fn schema_version(&self) -> Result<usize> {
        self.read(migrations::user_version)
    }

    /// The database's current [`Revision`]. It changes with every commit, whether
    /// it came through this ledger's handles or from another process (such as an
    /// MCP server). The GUI polls this to know when to refresh. It doesn't wait
    /// for writes in progress, here or in other processes.
    pub fn revision(&self) -> Result<Revision> {
        // Neither half needs to be read together with the other: each only moves
        // after a commit is visible, so the worst a race can do is report a commit
        // one poll late, never claim one a later read can't see.
        let own_commits = self.shared.own_commits.load(Ordering::Acquire);
        let data_version = match &self.shared.reads {
            Reads::Pool { watch, .. } => {
                lock(watch).pragma_query_value(None, "data_version", |row| row.get(0))?
            }
            Reads::Writer => 0,
        };
        Ok(Revision {
            data_version,
            own_commits,
        })
    }

    /// Runs `write` in one write transaction, committing if it returns `Ok` and
    /// rolling back if it returns `Err` or panics. Other writes from this process
    /// wait their turn; a write from another process makes this one wait up to
    /// [`BUSY_TIMEOUT`] to start.
    ///
    /// Do only database work inside `write`: anything slow holds the lock that
    /// every other process is waiting on.
    pub(crate) fn write<T>(&self, write: impl FnOnce(&Transaction<'_>) -> Result<T>) -> Result<T> {
        let _closure = InClosure::enter("write");
        let mut writer = lock(&self.shared.writer);
        // IMMEDIATE takes the write lock up front, where the busy timeout applies,
        // instead of failing at once when a read upgrades to a write mid-transaction.
        let tx = writer.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let value = write(&tx)?;
        tx.commit()?;
        // Only after the commit is visible, so a revision that counts it never
        // runs ahead of what a read can see.
        self.shared.own_commits.fetch_add(1, Ordering::Release);
        Ok(value)
    }

    /// Runs `read` like [`read`](Self::read) and returns the [`Revision`] taken
    /// just before it. Every commit after that revision changes the next one, so
    /// a view holding both never misses a change made during the read.
    pub(crate) fn read_with_revision<T>(
        &self,
        read: impl FnOnce(&Connection) -> Result<T>,
    ) -> Result<(Revision, T)> {
        let revision = self.revision()?;
        let value = self.read(read)?;
        Ok((revision, value))
    }

    /// Runs `read` against one consistent snapshot of the database. The
    /// connection can't write: statements that try fail with an error.
    pub(crate) fn read<T>(&self, read: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        let _closure = InClosure::enter("read");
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
}

/// Puts the database file in WAL mode, which every process sharing it relies
/// on (ADR-0001), or fails with [`Error::NotWal`].
///
/// WAL mode is stored in the file, so after the first open this is a single
/// read. Switching a new file can meet another process switching it at the
/// same moment. SQLite then answers `SQLITE_BUSY` at once instead of calling
/// the busy handler, because each side holds a lock the other needs, so the
/// switch is retried here until [`BUSY_TIMEOUT`] has passed.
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
    // URI and NO_MUTEX match what `Connection::open` uses for the writer, so a
    // path is resolved to the same file by every connection.
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY
        | OpenFlags::SQLITE_OPEN_URI
        | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let conn = Connection::open_with_flags(path, flags)?;
    // WAL readers rarely wait, but can while another process recovers the WAL.
    conn.busy_timeout(BUSY_TIMEOUT)?;
    Ok(conn)
}

fn in_snapshot<T>(conn: &mut Connection, read: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Deferred)?;
    let value = read(&tx)?;
    tx.finish()?;
    Ok(value)
}

/// Locks `mutex`, recovering it if a thread panicked while holding it. That is
/// sound for connections: a panic inside a transaction rolls it back on unwind,
/// so the connection is left as it was before.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

thread_local! {
    /// Whether this thread is running a `read` or `write` closure.
    static IN_CLOSURE: Cell<bool> = const { Cell::new(false) };
}

/// Marks this thread as inside a ledger closure for as long as it lives, and
/// panics if it already was. A nested `read` or `write` would wait on a lock
/// its own thread holds (always for a write, for a read in memory), so it is
/// refused on both backends rather than deadlocking on one.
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

/// Switches a connection to read-only for as long as this guard lives, even if
/// the read panics.
struct QueryOnly<'c>(&'c mut Connection);

impl<'c> QueryOnly<'c> {
    fn new(conn: &'c mut Connection) -> Result<Self> {
        conn.pragma_update(None, "query_only", true)?;
        Ok(Self(conn))
    }
}

impl Drop for QueryOnly<'_> {
    fn drop(&mut self) {
        // Can't fail on an open connection; if it somehow did, later writes would
        // fail loudly with "attempt to write a readonly database".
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

/// A ledger backed by a real file in a temporary directory, for tests that need
/// what an in-memory ledger can't give: WAL, several connections, other processes.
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
            Error::DuplicateCategoryName {
                name: "groceries".to_owned(),
                existing: "Groceries".to_owned(),
            },
            Error::UnknownCategory(CategoryId(7)),
            Error::CategoryInUse {
                name: "Groceries".to_owned(),
                transactions: 3,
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
            Error::MalformedFingerprint {
                fingerprint: "print".to_owned(),
            },
            Error::Sqlite(rusqlite::Error::QueryReturnedNoRows),
        ];

        for error in errors {
            let message = error.to_string();
            for pattern in [
                "AccountId(",
                "CategoryId(",
                "Currency(",
                "TransactionId(",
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

    /// A write that inserts one row and stays open on another thread until
    /// [`commit`](Self::commit) is called.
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

    #[test]
    fn revision_changes_when_another_process_commits() {
        let app = TempLedger::new();
        let before = app.ledger.revision().unwrap();

        // A second ledger on the same file stands in for an MCP server process.
        let mcp = Ledger::open(&app.path).unwrap();
        create_scratch(&mcp);

        assert_ne!(app.ledger.revision().unwrap(), before);
    }

    #[test]
    fn revision_changes_when_this_process_commits() {
        let file = TempLedger::new();
        for app in [file.ledger.clone(), Ledger::open_in_memory().unwrap()] {
            let before = app.revision().unwrap();
            // Through a clone: every handle shares one revision.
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
            // Writes still work after a read, including a read that failed.
            ledger.write(|tx| insert(tx, 1)).unwrap();
            assert_eq!(scratch_rows(&ledger), 1);
        }
    }

    #[test]
    fn reads_see_the_last_commit_while_a_write_is_open() {
        let file = TempLedger::new();
        create_scratch(&file.ledger);
        let write = OpenWrite::start(&file.ledger);

        // Doesn't wait for the open write, and doesn't see its uncommitted row.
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

            // Commit before asserting, so a failure doesn't leave the write hanging.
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

            // Revision is safe inside a closure, and the ledger still works after.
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
