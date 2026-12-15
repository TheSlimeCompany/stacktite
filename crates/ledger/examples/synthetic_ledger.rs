//! Fills a new database with synthetic accounts and transactions, for
//! checking by hand how the app copes with a large ledger, such as scrolling
//! the Ledger place through 50,000 rows.
//!
//! ```sh
//! dir="$(mktemp -d)"
//! cargo run -p stacktite-ledger --example synthetic_ledger -- "$dir/stacktite/stacktite.db" 50000
//! XDG_DATA_HOME="$dir" cargo run
//! ```
//!
//! It refuses a path that already exists, so it can never write to a real
//! ledger. Every account, payee and amount is made up, and the same count
//! always gives the same data. The accounts are in GBP, EUR, JPY and KWD, so
//! currencies with two, none and three decimal places all appear, and the
//! dates run back about three years from 15 December 2026.

use std::path::PathBuf;
use std::process::ExitCode;

use stacktite_core::{
    Account, AccountKind, Currency, Date, Fingerprint, Money, Statement, StatementAccount,
    StatementLine,
};
use stacktite_ledger::Ledger;

/// Made-up payees, in the bank's capitals.
const PAYEES: [&str; 16] = [
    "GREENWAY SUPERMARKET 112",
    "LANTERN COFFEE",
    "RIVERSIDE NOODLE BAR",
    "CITY GYM MEMBERSHIP",
    "WESTGATE RAIL",
    "HARBOUR ENERGY DD",
    "MERIDIAN OUTDOOR",
    "PAPERBACK BOOKS LTD",
    "STREAMLINE TV",
    "OAKWOOD PHARMACY",
    "CORNER FUEL STATION",
    "THE COPPER KETTLE",
    "HILLSIDE PHARMACY",
    "NORTHGATE DESIGN LTD SALARY",
    "TRANSFER TO HARBOUR SAVINGS",
    "A VERY LONG PAYEE NAME THAT RUNS ON PAST THE DESCRIPTION COLUMN TO TEST TRUNCATION",
];

/// Days counted back from the newest date. 1,092 is three years of 364 days.
const SPAN_DAYS: u32 = 1_092;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("synthetic_ledger: {message}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    let path = PathBuf::from(
        args.next()
            .ok_or("usage: synthetic_ledger <new database path> [count]")?,
    );
    let count: u32 = match args.next() {
        Some(count) => count
            .parse()
            .map_err(|_| format!("{count:?} is not a count"))?,
        None => 50_000,
    };
    if path.exists() {
        return Err(format!(
            "{} already exists; give a path for a new database",
            path.display()
        ));
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("creating {}: {e}", parent.display()))?;
    }
    let ledger = Ledger::open(&path).map_err(|e| e.to_string())?;

    let accounts = [
        ("Everyday", AccountKind::Current, "GBP", 70),
        ("Meridian card", AccountKind::CreditCard, "GBP", 20),
        ("Euro account", AccountKind::Current, "EUR", 6),
        ("Tokyo saver", AccountKind::Savings, "JPY", 3),
        ("Kuwait current", AccountKind::Current, "KWD", 1),
    ];
    let mut random = Random(0x5EED);
    let mut written = 0;
    for (index, (name, kind, code, share)) in accounts.into_iter().enumerate() {
        let currency = Currency::new(code).map_err(|e| e.to_string())?;
        let account = Account::new(name, kind, currency, None).map_err(|e| e.to_string())?;
        let id = ledger.create_account(&account).map_err(|e| e.to_string())?;
        let lines = if index + 1 == accounts.len() {
            count - written
        } else {
            count * share / 100
        };
        written += lines;
        let statement = statement(&mut random, currency, index, lines)?;
        let preview = ledger
            .preview_import(id, statement)
            .map_err(|e| e.to_string())?;
        let outcome = ledger
            .commit_import(&preview, "synthetic.csv")
            .map_err(|e| e.to_string())?;
        eprintln!("{name}: {} transactions", outcome.added());
    }
    eprintln!("wrote {written} transactions to {}", path.display());
    Ok(())
}

/// `lines` made-up transactions in `currency`, spread over [`SPAN_DAYS`].
fn statement(
    random: &mut Random,
    currency: Currency,
    account: usize,
    lines: u32,
) -> Result<Statement, String> {
    let newest = days_from_civil(2026, 12, 15);
    let scale = 10_i64.pow(u32::from(currency.minor_exponent()));
    let mut statement_lines = Vec::new();
    let mut prints = Vec::new();
    for line in 0..lines {
        let posted = civil_from_days(newest - i64::from(random.below(SPAN_DAYS)))?;
        let payee = PAYEES[random.below(16) as usize];
        // Money in about one time in ten, from 1 to 3,000 units; money out
        // from 0.01 to 150 units.
        let minor = if random.below(10) == 0 {
            i64::from(random.below(3_000) + 1) * scale
        } else {
            -(i64::from(random.below(15_000) + 1) * scale / 100).max(1)
        };
        statement_lines.push(StatementLine {
            posted,
            amount: Money::from_minor(minor, currency),
            payee: payee.to_owned(),
            memo: None,
            bank_transaction_id: None,
        });
        prints.push(Fingerprint::from_text(format!(
            "synthetic|{account}|{line}"
        )));
    }
    Statement::new(StatementAccount::default(), statement_lines, prints).map_err(|e| e.to_string())
}

/// A small deterministic generator, so the same count gives the same ledger.
struct Random(u64);

impl Random {
    /// A number from 0 up to, but not including, `bound`.
    fn below(&mut self, bound: u32) -> u32 {
        // Knuth's MMIX linear congruential generator; the high bits are the
        // good ones.
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        u32::try_from((self.0 >> 33) % u64::from(bound)).expect("below a u32 bound")
    }
}

/// Days from 1 January 1970 to the given date (Howard Hinnant's
/// `days_from_civil`).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let month_from_march = (month + 9) % 12;
    let day_of_year = (153 * month_from_march + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// The date `days` after 1 January 1970 (Howard Hinnant's `civil_from_days`).
fn civil_from_days(days: i64) -> Result<Date, String> {
    let days = days + 719_468;
    let era = days.div_euclid(146_097);
    let day_of_era = days - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_from_march = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_from_march + 2) / 5 + 1;
    let month = if month_from_march < 10 {
        month_from_march + 3
    } else {
        month_from_march - 9
    };
    let year = era * 400 + year_of_era + i64::from(month <= 2);
    let narrow = |n: i64| u8::try_from(n).map_err(|e| e.to_string());
    Date::new(
        u16::try_from(year).map_err(|e| e.to_string())?,
        narrow(month)?,
        narrow(day)?,
    )
    .map_err(|e| e.to_string())
}
