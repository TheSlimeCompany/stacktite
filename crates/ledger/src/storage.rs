use std::path::PathBuf;

use crate::{Ledger, Reads, Result, Revision};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Storage {
    pub file: Option<PathBuf>,
    pub bytes: u64,
    pub transactions: u64,
}

impl Ledger {
    pub fn storage(&self) -> Result<(Revision, Storage)> {
        let file = match &self.shared.reads {
            Reads::Pool { path, .. } => Some(path.clone()),
            Reads::Writer => None,
        };
        self.read_with_revision(|conn| {
            let whole = |sql: &str| -> Result<u64> {
                let value: i64 = conn.query_row(sql, [], |row| row.get(0))?;
                Ok(value.unsigned_abs())
            };
            Ok(Storage {
                file,
                bytes: whole("PRAGMA page_count")? * whole("PRAGMA page_size")?,
                transactions: whole("SELECT count(*) FROM transactions")?,
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use stacktite_core::{Account, AccountKind, Currency};

    use super::*;
    use crate::TempLedger;

    #[test]
    fn storage_gives_the_file_its_size_and_how_many_transactions_it_holds() {
        let app = TempLedger::new();
        let (before, empty) = app.ledger.storage().unwrap();
        assert_eq!(empty.file.as_deref(), Some(app.path.as_path()));
        assert_eq!(empty.transactions, 0);
        assert_eq!(empty.bytes, std::fs::metadata(&app.path).unwrap().len());

        let gbp = Currency::new("GBP").unwrap();
        let account = Account::new("Everyday", AccountKind::Current, gbp, None).unwrap();
        app.ledger.create_account(&account).unwrap();
        app.ledger
            .write(|tx| {
                Ok(tx.execute_batch(
                    "INSERT INTO transactions (account_id, posted, amount_minor, payee, fingerprint)
                     SELECT 1, '2026-12-25', -450, 'Costa Coffee', value
                     FROM (WITH RECURSIVE counted (value) AS (
                         SELECT 1 UNION ALL SELECT value + 1 FROM counted WHERE value < 500
                     ) SELECT value FROM counted)",
                )?)
            })
            .unwrap();

        let (after, filled) = app.ledger.storage().unwrap();
        assert_ne!(after, before);
        assert_eq!(filled.transactions, 500);
        assert_eq!(filled.bytes, std::fs::metadata(&app.path).unwrap().len());
        assert!(filled.bytes > empty.bytes);
    }

    #[test]
    fn a_ledger_in_memory_is_in_no_file() {
        let (_, storage) = Ledger::open_in_memory().unwrap().storage().unwrap();
        assert_eq!(storage.file, None);
        assert!(storage.bytes > 0);
    }
}
