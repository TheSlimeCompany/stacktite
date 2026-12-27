use stacktite_core::{
    Account, AccountKind, Currency, Date, Fingerprint, Money, Statement, StatementAccount,
    StatementLine,
};
use stacktite_ledger::{AccountId, ImportTarget, Ledger};

pub(crate) fn account(ledger: &Ledger, name: &str) -> AccountId {
    account_in(ledger, name, "GBP")
}

pub(crate) fn account_in(ledger: &Ledger, name: &str, code: &str) -> AccountId {
    let currency = Currency::new(code).unwrap();
    ledger
        .create_account(&Account::new(name, AccountKind::Current, currency, None).unwrap())
        .unwrap()
}

pub(crate) fn import_on(ledger: &Ledger, account: AccountId, posted: &[&str]) {
    let lines: Vec<_> = posted
        .iter()
        .map(|posted| (*posted, -100, "Corner Shop"))
        .collect();
    import_lines(ledger, account, &lines);
}

pub(crate) fn import_lines(ledger: &Ledger, account: AccountId, lines: &[(&str, i64, &str)]) {
    let (_, accounts) = ledger.list_accounts().unwrap();
    let stored = accounts.iter().find(|stored| stored.id == account).unwrap();
    let currency = stored.account.currency();
    let prints = lines
        .iter()
        .enumerate()
        .map(|(index, (posted, minor, payee))| {
            Fingerprint::from_text(format!("synthetic|{posted}|{minor}|{payee}|{index}"))
        })
        .collect();
    let lines = lines
        .iter()
        .map(|&(posted, minor, payee)| StatementLine {
            posted: Date::from_iso(posted).unwrap(),
            amount: Money::from_minor(minor, currency),
            payee: payee.to_owned(),
            memo: None,
            bank_transaction_id: None,
        })
        .collect();
    let statement = Statement::new(StatementAccount::default(), lines, prints).unwrap();
    let preview = ledger
        .preview_import(ImportTarget::Account(account), statement, "synthetic.csv")
        .unwrap();
    ledger.commit_import(&preview).unwrap();
}
