use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, ErrorCode, InterruptHandle, OpenFlags};

use crate::{Error, InClosure, Ledger, Reads, Result, lock, open_reader};

const COMPANIONS: [&str; 3] = ["-wal", "-shm", "-journal"];

const STOP_AGAIN: Duration = Duration::from_millis(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExistingFile {
    Refuse,
    Replace,
}

impl Ledger {
    pub fn back_up(&self, to: &Path, existing: ExistingFile) -> Result<()> {
        let _closure = InClosure::enter("back_up");
        let to = std::path::absolute(to).map_err(|source| cannot_write(to, source))?;
        match &self.shared.reads {
            Reads::Pool { path, .. } => {
                refuse_destination(&to, Some(path), existing)?;
                self.copy(&open_reader(path)?, &to, Some(path), existing)?;
            }
            Reads::Writer => {
                refuse_destination(&to, None, existing)?;
                self.copy(&lock(&self.shared.writer), &to, None, existing)?;
            }
        }
        flush_directory_of(&to);
        Ok(())
    }

    fn copy(
        &self,
        conn: &Connection,
        to: &Path,
        ledger: Option<&Path>,
        existing: ExistingFile,
    ) -> Result<()> {
        let running = self.shared.backups.start(conn)?;
        let partial = Partial::beside(to).map_err(|source| cannot_write(to, source))?;
        conn.execute(
            "VACUUM INTO CAST(?1 AS TEXT)",
            [partial.path.as_os_str().as_encoded_bytes()],
        )
        .map_err(|error| vacuum_error(error, to))?;
        self.refuse_newer_schema(&open_copy(&partial.path)?)?;
        partial
            .file
            .sync_all()
            .map_err(|source| cannot_write(to, source))?;

        running.refuse_if_stopping()?;
        refuse_destination(to, ledger, existing)?;
        partial
            .put_in_place(to, existing)
            .map_err(|source| match source.kind() {
                io::ErrorKind::AlreadyExists => Error::BackupFileExists {
                    path: to.to_owned(),
                },
                _ => cannot_write(to, source),
            })
    }

    pub fn stop_backups(&self) {
        let backups = &self.shared.backups;
        backups.stopping.store(true, Ordering::Release);
        loop {
            let running = lock(&backups.running);
            if running.is_empty() {
                return;
            }
            running.values().for_each(InterruptHandle::interrupt);
            drop(running);
            std::thread::sleep(STOP_AGAIN);
        }
    }

    pub fn backup_file_name(&self) -> Result<String> {
        self.read(|conn| {
            let today: String =
                conn.query_row("SELECT date('now', 'localtime')", [], |row| row.get(0))?;
            Ok(format!("stacktite-{today}.db"))
        })
    }
}

#[derive(Default)]
pub(crate) struct Backups {
    stopping: AtomicBool,
    started: AtomicU64,
    running: Mutex<BTreeMap<u64, InterruptHandle>>,
}

impl Backups {
    fn start(&self, conn: &Connection) -> Result<Running<'_>> {
        let mut running = lock(&self.running);
        if self.stopping.load(Ordering::Acquire) {
            return Err(Error::BackupStopped);
        }
        let id = self.started.fetch_add(1, Ordering::Relaxed);
        running.insert(id, conn.get_interrupt_handle());
        Ok(Running { backups: self, id })
    }
}

struct Running<'b> {
    backups: &'b Backups,
    id: u64,
}

impl Running<'_> {
    fn refuse_if_stopping(&self) -> Result<()> {
        if self.backups.stopping.load(Ordering::Acquire) {
            return Err(Error::BackupStopped);
        }
        Ok(())
    }
}

impl Drop for Running<'_> {
    fn drop(&mut self) {
        lock(&self.backups.running).remove(&self.id);
    }
}

struct Partial {
    path: PathBuf,
    file: File,
}

impl Partial {
    fn beside(to: &Path) -> io::Result<Self> {
        static CREATED: AtomicU64 = AtomicU64::new(0);
        let since_epoch = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_nanos());
        let name = format!(
            "stacktite-copy-{}-{since_epoch}-{}.partial",
            std::process::id(),
            CREATED.fetch_add(1, Ordering::Relaxed),
        );
        let path = to.with_file_name(name);
        let file = create_private_file(&path)?;
        Ok(Self { path, file })
    }

    fn put_in_place(&self, to: &Path, existing: ExistingFile) -> io::Result<()> {
        match existing {
            ExistingFile::Replace => fs::rename(&self.path, to),
            ExistingFile::Refuse => match fs::hard_link(&self.path, to) {
                Err(error) if error.kind() != io::ErrorKind::AlreadyExists => {
                    claim_then_rename(&self.path, to)
                }
                linked => linked,
            },
        }
    }
}

impl Drop for Partial {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
        let _ = fs::remove_file(with_suffix(&self.path, "-journal"));
    }
}

fn claim_then_rename(partial: &Path, to: &Path) -> io::Result<()> {
    create_private_file(to)?;
    fs::rename(partial, to).inspect_err(|_| {
        let _ = fs::remove_file(to);
    })
}

fn create_private_file(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)
}

fn open_copy(path: &Path) -> Result<Connection> {
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    Ok(Connection::open_with_flags(path, flags)?)
}

fn flush_directory_of(path: &Path) {
    #[cfg(unix)]
    if let Some(directory) = path.parent().and_then(|parent| File::open(parent).ok()) {
        let _ = directory.sync_all();
    }
    #[cfg(not(unix))]
    let _ = path;
}

fn refuse_destination(to: &Path, ledger: Option<&Path>, existing: ExistingFile) -> Result<()> {
    if ledger.is_some_and(|ledger| is_part_of(ledger, to)) {
        return Err(Error::BackupOntoLedger {
            path: to.to_owned(),
        });
    }
    if fs::metadata(to).is_ok_and(|found| !found.is_file()) || to.file_name().is_none() {
        return Err(Error::BackupNotAFile {
            path: to.to_owned(),
        });
    }
    for companion in COMPANIONS {
        let beside = with_suffix(to, companion);
        if fs::symlink_metadata(&beside).is_ok() {
            return Err(Error::BackupNameInUse { beside });
        }
    }
    if existing == ExistingFile::Refuse && fs::symlink_metadata(to).is_ok() {
        return Err(Error::BackupFileExists {
            path: to.to_owned(),
        });
    }
    Ok(())
}

fn is_part_of(ledger: &Path, to: &Path) -> bool {
    let ledger = fs::canonicalize(ledger).unwrap_or_else(|_| ledger.to_owned());
    let in_its_directory = match (to.parent(), ledger.parent()) {
        (Some(chosen), Some(live)) => is_same_file(chosen, live),
        _ => false,
    };
    [""].into_iter().chain(COMPANIONS).any(|suffix| {
        let live = with_suffix(&ledger, suffix);
        let same_name = match (to.file_name(), live.file_name()) {
            (Some(chosen), Some(live)) => chosen.eq_ignore_ascii_case(live),
            _ => false,
        };
        in_its_directory && same_name || is_same_file(to, &live)
    })
}

#[cfg(unix)]
fn is_same_file(one: &Path, other: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;

    match (fs::metadata(one), fs::metadata(other)) {
        (Ok(one), Ok(other)) => one.dev() == other.dev() && one.ino() == other.ino(),
        _ => false,
    }
}

#[cfg(not(unix))]
fn is_same_file(one: &Path, other: &Path) -> bool {
    match (fs::canonicalize(one), fs::canonicalize(other)) {
        (Ok(one), Ok(other)) => one == other,
        _ => false,
    }
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut path = OsString::from(path);
    path.push(suffix);
    PathBuf::from(path)
}

fn cannot_write(to: &Path, source: io::Error) -> Error {
    Error::BackupWrite {
        path: to.to_owned(),
        source,
    }
}

fn vacuum_error(error: rusqlite::Error, to: &Path) -> Error {
    match error.sqlite_error_code() {
        Some(ErrorCode::OperationInterrupted) => Error::BackupStopped,
        Some(ErrorCode::DiskFull) => cannot_write(to, io::ErrorKind::StorageFull.into()),
        _ => Error::Sqlite(error),
    }
}

#[cfg(test)]
mod tests {
    use std::thread;
    use std::time::Instant;

    use rusqlite::params;
    use stacktite_core::{Account, AccountKind, Currency};

    use super::*;
    use crate::{AccountId, TempLedger, TransactionFilter, migrations};

    struct Case {
        app: TempLedger,
        folder: tempfile::TempDir,
    }

    impl Case {
        fn new() -> Self {
            Case {
                app: TempLedger::new(),
                folder: tempfile::tempdir().unwrap(),
            }
        }

        fn to(&self, name: &str) -> PathBuf {
            self.folder.path().join(name)
        }

        fn back_up(&self, to: &Path) -> Result<()> {
            self.app.ledger.back_up(to, ExistingFile::Refuse)
        }

        fn replace(&self, to: &Path) -> Result<()> {
            self.app.ledger.back_up(to, ExistingFile::Replace)
        }

        fn copies(&self) -> Vec<String> {
            names_in(self.folder.path())
        }
    }

    fn names_in(directory: &Path) -> Vec<String> {
        let mut names: Vec<_> = fs::read_dir(directory)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    fn create_account(ledger: &Ledger, name: &str) -> AccountId {
        let currency = Currency::new("GBP").unwrap();
        let account = Account::new(name, AccountKind::Current, currency, None).unwrap();
        ledger.create_account(&account).unwrap()
    }

    fn add_transactions(ledger: &Ledger, account: AccountId, named: &str, count: usize) {
        ledger
            .write(|tx| {
                let mut insert = tx.prepare(
                    "INSERT INTO transactions
                         (account_id, posted, amount_minor, payee, fingerprint)
                     VALUES (?1, '2026-12-25', -450, 'Costa Coffee', ?2)",
                )?;
                for line in 0..count {
                    insert.execute(params![account.0, format!("{named}|{line}")])?;
                }
                Ok(())
            })
            .unwrap();
    }

    fn account_names(ledger: &Ledger) -> Vec<String> {
        let (_, accounts) = ledger.list_accounts().unwrap();
        accounts
            .iter()
            .map(|stored| stored.account.name().to_owned())
            .collect()
    }

    fn assert_sound(path: &Path) {
        let conn = open_copy(path).unwrap();
        let verdict: String = conn
            .query_row("PRAGMA integrity_check", [], |row| row.get(0))
            .unwrap();
        assert_eq!(verdict, "ok");
    }

    #[test]
    fn the_copy_is_one_file_that_opens_as_a_ledger_with_every_transaction() {
        let case = Case::new();
        let account = create_account(&case.app.ledger, "Everyday");
        add_transactions(&case.app.ledger, account, "first", 3);
        let to = case.to("copy.db");

        case.back_up(&to).unwrap();

        assert_eq!(case.copies(), ["copy.db"]);
        assert_sound(&to);
        let copy = Ledger::open(&to).unwrap();
        let everything = TransactionFilter::everything();
        let (_, original) = case
            .app
            .ledger
            .list_transactions(&everything, None, 10)
            .unwrap();
        let (_, copied) = copy.list_transactions(&everything, None, 10).unwrap();
        assert_eq!(copied.transactions.len(), 3);
        assert_eq!(copied.transactions, original.transactions);
        assert_eq!(account_names(&copy), ["Everyday"]);
    }

    #[test]
    fn a_commit_still_in_the_wal_is_in_the_copy() {
        let case = Case::new();
        let held = open_reader(&case.app.path).unwrap();
        held.execute_batch("BEGIN; SELECT count(*) FROM accounts;")
            .unwrap();
        create_account(&case.app.ledger, "Everyday");
        let wal = with_suffix(&case.app.path, "-wal");
        assert!(fs::metadata(wal).unwrap().len() > 0);

        case.back_up(&case.to("copy.db")).unwrap();

        let copy = Ledger::open(&case.to("copy.db")).unwrap();
        assert_eq!(account_names(&copy), ["Everyday"]);
    }

    #[test]
    fn a_deleted_id_is_not_given_out_again_by_the_copy() {
        let case = Case::new();
        create_account(&case.app.ledger, "Everyday");
        let last = create_account(&case.app.ledger, "Savings");
        let contents = case.app.ledger.account_details(last).unwrap().1.contents;
        case.app.ledger.delete_account(last, &contents).unwrap();

        case.back_up(&case.to("copy.db")).unwrap();

        let copy = Ledger::open(&case.to("copy.db")).unwrap();
        assert!(create_account(&copy, "Wallet").0 > last.0);
    }

    #[test]
    fn a_copy_taken_while_another_connection_writes_holds_only_whole_writes() {
        const PER_WRITE: usize = 7;
        let case = Case::new();
        let account = create_account(&case.app.ledger, "Everyday");
        add_transactions(&case.app.ledger, account, "before", PER_WRITE * 2_000);
        let mcp = Ledger::open(&case.app.path).unwrap();
        let writing = AtomicBool::new(true);
        let committed = AtomicU64::new(0);

        thread::scope(|scope| {
            scope.spawn(|| {
                while writing.load(Ordering::Acquire) {
                    let write = committed.load(Ordering::Acquire);
                    add_transactions(&mcp, account, &format!("during {write}"), PER_WRITE);
                    committed.fetch_add(1, Ordering::Release);
                }
            });
            for round in 0..10 {
                let to = case.to(&format!("copy-{round}.db"));
                let before = committed.load(Ordering::Acquire);
                while committed.load(Ordering::Acquire) == before {
                    thread::yield_now();
                }
                let started = committed.load(Ordering::Acquire);
                case.back_up(&to).unwrap();
                let finished = committed.load(Ordering::Acquire);

                assert_sound(&to);
                let copied: i64 = open_copy(&to)
                    .unwrap()
                    .query_row("SELECT count(*) FROM transactions", [], |row| row.get(0))
                    .unwrap();
                let copied = usize::try_from(copied).unwrap();
                assert_eq!(copied % PER_WRITE, 0);
                let writes = (copied / PER_WRITE - 2_000) as u64;
                assert!(
                    (started..=finished + 1).contains(&writes),
                    "{writes} writes copied, between {started} and {finished} committed"
                );
            }
            writing.store(false, Ordering::Release);
        });
        assert_eq!(case.copies().len(), 10);
    }

    #[test]
    fn a_ledger_in_memory_can_be_copied_to_a_file() {
        let folder = tempfile::tempdir().unwrap();
        let ledger = Ledger::open_in_memory().unwrap();
        create_account(&ledger, "Everyday");
        let to = folder.path().join("copy.db");

        ledger.back_up(&to, ExistingFile::Refuse).unwrap();

        create_account(&ledger, "Savings");
        assert_eq!(account_names(&Ledger::open(&to).unwrap()), ["Everyday"]);
    }

    #[test]
    fn names_that_look_like_uris_or_sql_are_plain_file_names() {
        let case = Case::new();
        for name in [
            "file:copy.db?mode=memory",
            "it's \"mine\".db",
            "Kopie – Ü.db",
        ] {
            case.back_up(&case.to(name)).unwrap();
            assert_sound(&case.to(name));
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_folder_whose_name_is_not_unicode_can_hold_the_copy() {
        use std::os::unix::ffi::OsStrExt;

        let case = Case::new();
        let folder = case
            .folder
            .path()
            .join(std::ffi::OsStr::from_bytes(b"\xff"));
        fs::create_dir(&folder).unwrap();

        case.back_up(&folder.join("copy.db")).unwrap();

        assert_eq!(names_in(&folder), ["copy.db"]);
        assert_sound(&folder.join("copy.db"));
    }

    #[cfg(unix)]
    #[test]
    fn only_the_user_can_read_the_copy() {
        use std::os::unix::fs::PermissionsExt;

        let case = Case::new();
        let to = case.to("copy.db");
        let mode = || fs::metadata(&to).unwrap().permissions().mode() & 0o7777;

        case.back_up(&to).unwrap();
        assert_eq!(mode(), 0o600);

        fs::set_permissions(&to, fs::Permissions::from_mode(0o644)).unwrap();
        case.replace(&to).unwrap();
        assert_eq!(mode(), 0o600);
    }

    #[test]
    fn an_existing_file_is_kept_unless_the_caller_says_to_replace_it() {
        let case = Case::new();
        create_account(&case.app.ledger, "Everyday");
        let to = case.to("copy.db");
        fs::write(&to, "holiday photos").unwrap();

        let refused = case.back_up(&to);

        assert!(matches!(refused, Err(Error::BackupFileExists { path }) if path == to));
        assert_eq!(fs::read_to_string(&to).unwrap(), "holiday photos");
        assert_eq!(case.copies(), ["copy.db"]);

        case.replace(&to).unwrap();

        assert_eq!(case.copies(), ["copy.db"]);
        assert_eq!(account_names(&Ledger::open(&to).unwrap()), ["Everyday"]);
    }

    #[test]
    fn a_file_that_appears_before_the_copy_is_in_place_is_kept() {
        let case = Case::new();
        let to = case.to("copy.db");
        for put in [
            (|partial, to| partial.put_in_place(to, ExistingFile::Refuse))
                as fn(&Partial, &Path) -> io::Result<()>,
            |partial, to| claim_then_rename(&partial.path, to),
        ] {
            let partial = Partial::beside(&to).unwrap();
            fs::write(&to, "holiday photos").unwrap();

            let refused = put(&partial, &to).unwrap_err();

            assert_eq!(refused.kind(), io::ErrorKind::AlreadyExists);
            drop(partial);
            assert_eq!(fs::read_to_string(&to).unwrap(), "holiday photos");
            assert_eq!(case.copies(), ["copy.db"]);
            fs::remove_file(&to).unwrap();
        }
    }

    #[test]
    fn a_folder_without_hard_links_gets_the_copy_by_renaming() {
        let case = Case::new();
        let to = case.to("copy.db");
        let partial = Partial::beside(&to).unwrap();
        fs::write(&partial.path, "a finished copy").unwrap();

        claim_then_rename(&partial.path, &to).unwrap();

        drop(partial);
        assert_eq!(fs::read_to_string(&to).unwrap(), "a finished copy");
        assert_eq!(case.copies(), ["copy.db"]);

        fs::remove_file(&to).unwrap();
        claim_then_rename(&case.to("gone.partial"), &to).unwrap_err();
        assert!(case.copies().is_empty());
    }

    fn assert_onto_ledger(case: &Case, to: &Path) {
        for refused in [case.back_up(to), case.replace(to)] {
            assert!(
                matches!(refused, Err(Error::BackupOntoLedger { .. })),
                "{}: {refused:?}",
                to.display()
            );
        }
    }

    #[test]
    fn the_ledger_and_the_files_beside_it_are_never_a_destination() {
        let case = Case::new();
        create_account(&case.app.ledger, "Everyday");
        let folder = case.app.path.parent().unwrap();
        fs::create_dir(folder.join("inside")).unwrap();
        let before = names_in(folder);

        for name in [
            "stacktite.db",
            "stacktite.db-wal",
            "stacktite.db-shm",
            "stacktite.db-journal",
            "STACKTITE.DB-WAL",
            "inside/../stacktite.db",
            "./stacktite.db",
        ] {
            assert_onto_ledger(&case, &folder.join(name));
        }

        assert_eq!(names_in(folder), before);
        assert_eq!(account_names(&case.app.ledger), ["Everyday"]);
    }

    #[cfg(unix)]
    #[test]
    fn the_ledger_is_recognised_through_links_and_relative_paths() {
        use std::os::unix::fs::symlink;

        let case = Case::new();
        let live = &case.app.path;
        symlink(live, case.to("symlink.db")).unwrap();
        fs::hard_link(live, case.to("hardlink.db")).unwrap();
        symlink(live.parent().unwrap(), case.to("folder")).unwrap();
        symlink(with_suffix(live, "-wal"), case.to("wal")).unwrap();

        let up_to_root = std::env::current_dir()
            .unwrap()
            .components()
            .skip(1)
            .count();
        let relative = PathBuf::from("../".repeat(up_to_root))
            .join(fs::canonicalize(live).unwrap().strip_prefix("/").unwrap());
        assert!(relative.is_relative() && relative.exists());

        for to in [
            case.to("symlink.db"),
            case.to("hardlink.db"),
            case.to("folder/stacktite.db"),
            case.to("folder/stacktite.db-journal"),
            case.to("wal"),
            relative,
        ] {
            assert_onto_ledger(&case, &to);
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_ledger_opened_through_a_symlink_still_recognises_its_own_files() {
        let case = Case::new();
        let link = case.to("link.db");
        std::os::unix::fs::symlink(&case.app.path, &link).unwrap();
        let linked = Ledger::open(&link).unwrap();

        for to in [&link, &case.app.path, &with_suffix(&case.app.path, "-wal")] {
            let refused = linked.back_up(to, ExistingFile::Replace);
            assert!(matches!(refused, Err(Error::BackupOntoLedger { .. })));
        }
    }

    #[test]
    fn a_folder_is_refused_whatever_the_caller_says() {
        let case = Case::new();
        for refused in [
            case.back_up(case.folder.path()),
            case.replace(case.folder.path()),
        ] {
            assert!(matches!(refused, Err(Error::BackupNotAFile { .. })));
        }
        assert!(case.copies().is_empty());
    }

    #[test]
    fn a_name_whose_wal_or_journal_is_there_already_is_refused() {
        let case = Case::new();
        for companion in COMPANIONS {
            let beside = with_suffix(&case.to("copy.db"), companion);
            fs::write(&beside, "another database's changes").unwrap();

            for refused in [
                case.back_up(&case.to("copy.db")),
                case.replace(&case.to("copy.db")),
            ] {
                assert!(
                    matches!(&refused, Err(Error::BackupNameInUse { beside: found }) if *found == beside),
                    "{refused:?}"
                );
            }

            fs::remove_file(&beside).unwrap();
            assert!(case.copies().is_empty());
        }
    }

    #[test]
    fn a_missing_folder_is_reported_and_not_created() {
        let case = Case::new();

        let failed = case.back_up(&case.to("missing/copy.db"));

        assert!(matches!(
            failed,
            Err(Error::BackupWrite { source, .. }) if source.kind() == io::ErrorKind::NotFound
        ));
        assert!(case.copies().is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_that_cannot_be_written_to_keeps_the_file_it_had() {
        use std::os::unix::fs::PermissionsExt;

        let case = Case::new();
        let to = case.to("copy.db");
        fs::write(&to, "holiday photos").unwrap();
        let set_mode = |mode| {
            fs::set_permissions(case.folder.path(), fs::Permissions::from_mode(mode)).unwrap();
        };
        set_mode(0o500);
        let running_as_root = File::create(case.to("probe")).is_ok();

        let failed = case.replace(&to);

        set_mode(0o700);
        if running_as_root {
            return;
        }
        assert!(matches!(
            failed,
            Err(Error::BackupWrite { source, .. })
                if source.kind() == io::ErrorKind::PermissionDenied
        ));
        assert_eq!(case.copies(), ["copy.db"]);
        assert_eq!(fs::read_to_string(&to).unwrap(), "holiday photos");
    }

    #[test]
    fn a_copy_that_fails_part_way_leaves_nothing_and_keeps_the_old_file() {
        let case = Case::new();
        create_account(&case.app.ledger, "Everyday");
        let to = case.to("copy.db");
        fs::write(&to, "an older copy").unwrap();
        Connection::open(&case.app.path)
            .unwrap()
            .execute_batch(
                "PRAGMA writable_schema = ON;
                 INSERT INTO sqlite_schema (type, name, tbl_name, rootpage, sql)
                 VALUES ('table', 'broken', 'broken', 999999, 'CREATE TABLE broken (x)');",
            )
            .unwrap();

        case.replace(&to).unwrap_err();

        assert_eq!(case.copies(), ["copy.db"]);
        assert_eq!(fs::read_to_string(&to).unwrap(), "an older copy");
    }

    #[test]
    fn a_full_disk_is_reported_as_no_space() {
        let full = rusqlite::Error::SqliteFailure(rusqlite::ffi::Error::new(13), None);
        let Error::BackupWrite { source, .. } = vacuum_error(full, Path::new("/copy.db")) else {
            panic!("a full disk is a failure to write");
        };
        assert_eq!(source.kind(), io::ErrorKind::StorageFull);
    }

    #[test]
    fn an_outdated_ledger_makes_no_copy() {
        let folder = tempfile::tempdir().unwrap();
        let file = TempLedger::new();
        for app in [Ledger::open_in_memory().unwrap(), file.ledger.clone()] {
            app.upgrade_as_a_newer_build_would().unwrap();
            assert!(!app.is_outdated());

            let refused = app.back_up(&folder.path().join("copy.db"), ExistingFile::Refuse);

            let known = migrations::MIGRATIONS.len();
            assert!(
                matches!(refused, Err(Error::SchemaTooNew { found, .. }) if found == known + 1),
                "{refused:?}"
            );
            assert!(app.is_outdated());
            assert!(names_in(folder.path()).is_empty());
        }
    }

    #[test]
    fn stopping_ends_a_running_copy_and_cleans_up_before_it_returns() {
        let case = Case::new();
        case.app
            .ledger
            .write(|tx| {
                Ok(tx.execute_batch(
                    "CREATE TABLE scratch (x BLOB);
                     INSERT INTO scratch
                     WITH RECURSIVE counted (value) AS (
                         SELECT 1 UNION ALL SELECT value + 1 FROM counted WHERE value < 400000
                     ) SELECT randomblob(100) FROM counted;",
                )?)
            })
            .unwrap();
        let whole = case.to("whole.db");
        let began = Instant::now();
        case.back_up(&whole).unwrap();
        let whole_copy = began.elapsed();
        fs::remove_file(&whole).unwrap();
        let ledger = case.app.ledger.clone();
        let to = case.to("copy.db");
        let copying = thread::spawn(move || ledger.back_up(&to, ExistingFile::Refuse));
        while case.copies().is_empty() && !copying.is_finished() {
            thread::yield_now();
        }

        let began = Instant::now();
        case.app.ledger.stop_backups();
        let stopping = began.elapsed();

        assert!(case.copies().is_empty());
        assert!(
            stopping < whole_copy / 2,
            "stopping took {stopping:?}, and a whole copy {whole_copy:?}"
        );
        let stopped = copying.join().unwrap();
        assert!(matches!(stopped, Err(Error::BackupStopped)), "{stopped:?}");
        let refused = case.back_up(&case.to("copy.db"));
        assert!(matches!(refused, Err(Error::BackupStopped)));
        assert!(case.copies().is_empty());
    }

    #[test]
    fn the_suggested_name_carries_the_day() {
        let name = Ledger::open_in_memory()
            .unwrap()
            .backup_file_name()
            .unwrap();
        let day = name
            .strip_prefix("stacktite-")
            .and_then(|rest| rest.strip_suffix(".db"))
            .unwrap();
        assert!(stacktite_core::Date::from_iso(day).is_ok(), "{name}");
    }
}
