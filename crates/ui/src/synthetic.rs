use stacktite_core::{
    Account, AccountKind, Currency, Date, Fingerprint, Money, Statement, StatementAccount,
    StatementLine,
};
use stacktite_ledger::{AccountId, ImportTarget, Ledger};

pub(crate) fn account(ledger: &Ledger, name: &str) -> AccountId {
    let gbp = Currency::new("GBP").unwrap();
    ledger
        .create_account(&Account::new(name, AccountKind::Current, gbp, None).unwrap())
        .unwrap()
}

pub(crate) fn import_on(ledger: &Ledger, account: AccountId, posted: &[&str]) {
    let gbp = Currency::new("GBP").unwrap();
    let lines = posted
        .iter()
        .map(|posted| StatementLine {
            posted: Date::from_iso(posted).unwrap(),
            amount: Money::from_minor(-100, gbp),
            payee: "Corner Shop".to_owned(),
            memo: None,
            bank_transaction_id: None,
        })
        .collect();
    let prints = posted
        .iter()
        .enumerate()
        .map(|(index, posted)| Fingerprint::from_text(format!("synthetic|{posted}|{index}")))
        .collect();
    let statement = Statement::new(StatementAccount::default(), lines, prints).unwrap();
    let preview = ledger
        .preview_import(ImportTarget::Account(account), statement, "synthetic.csv")
        .unwrap();
    ledger.commit_import(&preview).unwrap();
}
