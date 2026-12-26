use rusqlite::ErrorCode;
use rusqlite::ffi::SQLITE_IOERR_SHMSIZE;

use crate::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenFailure {
    NewerSchema,
    NoDirectory,
    NoAccess,
    InUse,
    DiskFull,
    Unreadable,
    UnusableDisk,
    Unexpected,
}

impl Error {
    pub fn open_failure(&self) -> OpenFailure {
        match self {
            Error::SchemaTooNew { .. } => OpenFailure::NewerSchema,
            Error::CreateDir { source, .. } if is_full(source) => OpenFailure::DiskFull,
            Error::CreateDir { .. } => OpenFailure::NoDirectory,
            Error::NotWal(_) => OpenFailure::UnusableDisk,
            Error::Sqlite(error) => sqlite_failure(error),
            _ => OpenFailure::Unexpected,
        }
    }
}

fn is_full(error: &std::io::Error) -> bool {
    use std::io::ErrorKind::{QuotaExceeded, StorageFull};

    matches!(error.kind(), StorageFull | QuotaExceeded)
}

fn sqlite_failure(error: &rusqlite::Error) -> OpenFailure {
    if error.sqlite_extended_error_code() == Some(SQLITE_IOERR_SHMSIZE) {
        return OpenFailure::DiskFull;
    }
    match error.sqlite_error_code() {
        Some(ErrorCode::DiskFull) => OpenFailure::DiskFull,
        Some(ErrorCode::CannotOpen | ErrorCode::PermissionDenied | ErrorCode::ReadOnly) => {
            OpenFailure::NoAccess
        }
        Some(
            ErrorCode::DatabaseBusy
            | ErrorCode::DatabaseLocked
            | ErrorCode::FileLockingProtocolFailed,
        ) => OpenFailure::InUse,
        Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase) => OpenFailure::Unreadable,
        Some(ErrorCode::SystemIoFailure) => OpenFailure::UnusableDisk,
        _ => OpenFailure::Unexpected,
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use rusqlite::Connection;
    use rusqlite::ffi;

    use super::*;
    use crate::{Ledger, migrations};

    fn refused(path: &Path) -> OpenFailure {
        match Ledger::open(path) {
            Ok(_) => panic!("{} opened", path.display()),
            Err(error) => error.open_failure(),
        }
    }

    fn refused_and_left_alone(path: &Path) -> OpenFailure {
        let before = std::fs::read(path).unwrap();
        let failure = refused(path);
        assert!(
            std::fs::read(path).unwrap() == before,
            "the file was changed"
        );
        failure
    }

    struct Folder {
        dir: tempfile::TempDir,
    }

    impl Folder {
        fn new() -> Self {
            Folder {
                dir: tempfile::tempdir().unwrap(),
            }
        }

        fn file(&self) -> PathBuf {
            self.dir.path().join("stacktite.db")
        }

        fn with_a_ledger() -> Self {
            let folder = Folder::new();
            Ledger::open(&folder.file()).unwrap();
            folder
        }
    }

    fn upgrade(path: &Path) {
        let newer = i64::try_from(migrations::MIGRATIONS.len() + 1).unwrap();
        let conn = Connection::open(path).unwrap();
        conn.pragma_update(None, "user_version", newer).unwrap();
    }

    #[test]
    fn a_newer_ledger_is_refused_and_left_alone() {
        let folder = Folder::with_a_ledger();
        upgrade(&folder.file());
        assert_eq!(
            refused_and_left_alone(&folder.file()),
            OpenFailure::NewerSchema
        );
    }

    #[test]
    fn a_copy_of_a_newer_ledger_put_in_its_place_is_refused_and_left_alone() {
        let folder = Folder::new();
        let elsewhere = Folder::with_a_ledger();
        Ledger::open(&elsewhere.file())
            .unwrap()
            .back_up(&folder.file(), crate::ExistingFile::Refuse)
            .unwrap();
        upgrade(&folder.file());

        assert_eq!(
            refused_and_left_alone(&folder.file()),
            OpenFailure::NewerSchema
        );
    }

    #[test]
    fn a_file_that_is_not_a_database_is_unreadable_and_left_alone() {
        let folder = Folder::new();
        for text in ["milk, eggs, bread", &"milk, eggs, bread\n".repeat(1_000)] {
            std::fs::write(folder.file(), text).unwrap();
            assert_eq!(
                refused_and_left_alone(&folder.file()),
                OpenFailure::Unreadable
            );
        }
    }

    #[test]
    fn a_ledger_cut_short_is_unreadable_and_left_alone() {
        let folder = Folder::with_a_ledger();
        let file = std::fs::File::options()
            .write(true)
            .open(folder.file())
            .unwrap();
        file.set_len(20_000).unwrap();
        drop(file);
        assert_eq!(
            refused_and_left_alone(&folder.file()),
            OpenFailure::Unreadable
        );
    }

    #[test]
    fn a_folder_where_the_file_should_be_is_no_access() {
        let folder = Folder::new();
        std::fs::create_dir(folder.file()).unwrap();
        assert_eq!(refused(&folder.file()), OpenFailure::NoAccess);
    }

    #[test]
    fn a_file_where_the_directory_should_be_is_no_directory() {
        let folder = Folder::new();
        std::fs::write(folder.file(), "in the way").unwrap();
        assert_eq!(
            refused(&folder.file().join("stacktite.db")),
            OpenFailure::NoDirectory
        );
    }

    #[test]
    fn a_ledger_locked_for_longer_than_the_wait_is_in_use() {
        let folder = Folder::with_a_ledger();
        let other = Connection::open(folder.file()).unwrap();
        other
            .execute_batch(
                "PRAGMA locking_mode = EXCLUSIVE; BEGIN EXCLUSIVE; SELECT * FROM accounts;",
            )
            .unwrap();
        assert_eq!(refused(&folder.file()), OpenFailure::InUse);
    }

    #[test]
    fn a_full_disk_is_told_apart_from_a_failing_one() {
        let sqlite =
            |code| Error::from(rusqlite::Error::SqliteFailure(ffi::Error::new(code), None));
        let create = |kind| Error::CreateDir {
            path: PathBuf::from("/data"),
            source: std::io::Error::from(kind),
        };
        for full in [
            sqlite(ffi::SQLITE_FULL),
            sqlite(ffi::SQLITE_IOERR_SHMSIZE),
            create(std::io::ErrorKind::StorageFull),
        ] {
            assert_eq!(full.open_failure(), OpenFailure::DiskFull, "{full:?}");
        }
        for failing in [
            sqlite(ffi::SQLITE_IOERR_READ),
            Error::NotWal("delete".to_owned()),
        ] {
            assert_eq!(
                failing.open_failure(),
                OpenFailure::UnusableDisk,
                "{failing:?}"
            );
        }
    }

    #[test]
    fn a_migration_that_fails_is_unexpected() {
        let folder = Folder::new();
        Connection::open(folder.file())
            .unwrap()
            .execute_batch("CREATE TABLE accounts (x)")
            .unwrap();
        assert_eq!(refused(&folder.file()), OpenFailure::Unexpected);
    }
}
