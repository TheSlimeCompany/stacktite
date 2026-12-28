use std::path::{Path, PathBuf};
use std::process::ExitCode;

use stacktite_core::{
    Account, AccountKind, Currency, Date, Fingerprint, Money, Statement, StatementAccount,
    StatementLine,
};
use stacktite_ledger::{ImportTarget, Ledger};

const PAYEES: [&str; 19] = [
    "GREENWAY SUPERMARKET 112",
    "LANTERN COFFEE",
    "RIVERSIDE NOODLE BAR",
    "PARKSIDE BAKERY",
    "WESTGATE RAIL",
    "HARBOUR ENERGY DD",
    "MERIDIAN OUTDOOR",
    "PAPERBACK BOOKS LTD",
    "HARBOUR CINEMA",
    "OAKWOOD PHARMACY",
    "CORNER FUEL STATION",
    "THE COPPER KETTLE",
    "HILLSIDE PHARMACY",
    "NORTHGATE DESIGN LTD SALARY",
    TO_AN_ACCOUNT_NOT_HERE,
    "A VERY LONG PAYEE NAME THAT RUNS ON PAST THE DESCRIPTION COLUMN TO TEST TRUNCATION",
    "CAFÉ LUMIÈRE",
    "STRAßENBAHN KÖLN",
    "7 ELEVEN 2231",
];

const CATEGORIES: [(&str, &str); 8] = [
    ("GREENWAY SUPERMARKET 112", "Groceries"),
    ("LANTERN COFFEE", "Eating out"),
    ("RIVERSIDE NOODLE BAR", "Eating out"),
    ("CAFÉ LUMIÈRE", "Eating out"),
    ("WESTGATE RAIL", "Transport"),
    ("HARBOUR ENERGY DD", "Bills"),
    ("MERIDIAN OUTDOOR", "Shopping"),
    ("NORTHGATE DESIGN LTD SALARY", "Income"),
];

const SPAN_DAYS: u32 = 1_092;

const NEWEST_DAY: (i64, i64, i64) = (2026, 12, 15);

const EVERYDAY: usize = 0;

const CARD: usize = 1;

const PAYMENT_SENT: &str = "MERIDIAN CARD PAYMENT";

const PAYMENT_RECEIVED: &str = "PAYMENT RECEIVED THANK YOU";

const TO_AN_ACCOUNT_NOT_HERE: &str = "TRANSFER TO HARBOUR SAVINGS";

struct Repeats {
    payee: &'static str,
    reference_changes: bool,
    account: usize,
    first: (i64, i64, i64),
    every: Every,
    pence: i64,
    rise: Option<((i64, i64, i64), i64)>,
    stopped_after: Option<(i64, i64, i64)>,
}

#[derive(Clone, Copy)]
enum Every {
    Week,
    Months(i64),
}

const REPEATING: [Repeats; 7] = [
    Repeats {
        payee: "HILLSIDE LETTINGS RENT",
        reference_changes: false,
        account: EVERYDAY,
        first: (2024, 1, 31),
        every: Every::Months(1),
        pence: 92_500,
        rise: Some(((2025, 9, 1), 95_000)),
        stopped_after: None,
    },
    Repeats {
        payee: "CITY GYM MEMBERSHIP",
        reference_changes: false,
        account: EVERYDAY,
        first: (2025, 2, 1),
        every: Every::Months(1),
        pence: 3_200,
        rise: None,
        stopped_after: None,
    },
    Repeats {
        payee: "BROOKSIDE WATER",
        reference_changes: false,
        account: EVERYDAY,
        first: (2024, 2, 12),
        every: Every::Months(3),
        pence: 9_840,
        rise: None,
        stopped_after: None,
    },
    Repeats {
        payee: "MEADOW VEG BOX",
        reference_changes: false,
        account: EVERYDAY,
        first: (2026, 3, 5),
        every: Every::Week,
        pence: 1_450,
        rise: None,
        stopped_after: None,
    },
    Repeats {
        payee: "STREAMLINE TV",
        reference_changes: true,
        account: CARD,
        first: (2024, 3, 18),
        every: Every::Months(1),
        pence: 1_099,
        rise: Some(((2026, 10, 1), 1_299)),
        stopped_after: None,
    },
    Repeats {
        payee: "CLOUDBOX STORAGE",
        reference_changes: false,
        account: CARD,
        first: (2025, 3, 4),
        every: Every::Months(12),
        pence: 5_999,
        rise: None,
        stopped_after: None,
    },
    Repeats {
        payee: "PAPERBACK CLUB",
        reference_changes: false,
        account: CARD,
        first: (2025, 6, 3),
        every: Every::Months(1),
        pence: 850,
        rise: None,
        stopped_after: Some((2026, 9, 30)),
    },
];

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
    let payments = card_payments(count * accounts[CARD].3 / 100);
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
        let statement = statement(&mut random, currency, index, lines, &payments)?;
        let preview = ledger
            .preview_import(ImportTarget::Account(id), statement, "synthetic.csv")
            .map_err(|e| e.to_string())?;
        let outcome = ledger.commit_import(&preview).map_err(|e| e.to_string())?;
        eprintln!("{name}: {} transactions", outcome.added());
    }
    drop(ledger);
    let categorised = categorise(&path).map_err(|e| e.to_string())?;
    let transfers = mark_transfers(&path, &payments).map_err(|e| e.to_string())?;
    eprintln!(
        "wrote {written} transactions, {categorised} of them categorised and {transfers} in \
         transfers, to {}",
        path.display()
    );
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Payment {
    Linked,
    Likely,
    CardSideMissing,
}

struct CardPayment {
    kind: Payment,
    sent_on: i64,
    received_on: i64,
    pence: i64,
    memo: String,
}

fn card_payments(card_lines: u32) -> Vec<CardPayment> {
    let mut random = Random(0xCA2D);
    let newest = days_from_civil(NEWEST_DAY) - 4;
    let payments = (card_lines / 50).max(4).min(card_lines);
    (0..payments)
        .map(|n| {
            let sent_on = newest - i64::from(n * (SPAN_DAYS - 10) / payments);
            CardPayment {
                kind: match n % 4 {
                    0 | 1 => Payment::Linked,
                    2 => Payment::Likely,
                    _ => Payment::CardSideMissing,
                },
                sent_on,
                received_on: sent_on + i64::from(random.below(5)),
                pence: i64::from(5_000 + random.below(85_000)),
                memo: format!("Meridian reference {}", 40_000 + n),
            }
        })
        .collect()
}

fn card_payment_line(
    payment: &CardPayment,
    account: usize,
    currency: Currency,
) -> Option<Result<StatementLine, String>> {
    let (day, minor, payee) = match (account, payment.kind) {
        (EVERYDAY, _) => (payment.sent_on, -payment.pence, PAYMENT_SENT),
        (CARD, Payment::Linked | Payment::Likely) => {
            (payment.received_on, payment.pence, PAYMENT_RECEIVED)
        }
        _ => return None,
    };
    Some(civil_from_days(day).map(|posted| StatementLine {
        posted,
        amount: Money::from_minor(minor, currency),
        payee: payee.to_owned(),
        memo: Some(payment.memo.clone()),
        bank_transaction_id: None,
    }))
}

fn repeating_lines(
    account: usize,
    currency: Currency,
    most: u32,
) -> Result<Vec<StatementLine>, String> {
    let mut lines = Vec::new();
    for repeats in REPEATING.iter().filter(|each| each.account == account) {
        let last = days_from_civil(repeats.stopped_after.unwrap_or(NEWEST_DAY));
        for (n, due) in (0..).map(|n| (n, due_on(repeats, n))) {
            let day = match (due + 3).rem_euclid(7) {
                5 => due + 2,
                6 => due + 1,
                _ => due,
            };
            if day > last {
                break;
            }
            let pence = match repeats.rise {
                Some((from, risen)) if day >= days_from_civil(from) => risen,
                _ => repeats.pence,
            };
            lines.push(StatementLine {
                posted: civil_from_days(day)?,
                amount: Money::from_minor(-pence, currency),
                payee: if repeats.reference_changes {
                    format!("{} {}", repeats.payee, 8_841 + n * 37)
                } else {
                    repeats.payee.to_owned()
                },
                memo: None,
                bank_transaction_id: None,
            });
        }
    }
    lines.sort_by_key(|line| std::cmp::Reverse(line.posted));
    lines.truncate(usize::try_from(most).map_err(|e| e.to_string())?);
    Ok(lines)
}

fn due_on(repeats: &Repeats, times: i64) -> i64 {
    let (year, month, day) = repeats.first;
    match repeats.every {
        Every::Week => days_from_civil(repeats.first) + 7 * times,
        Every::Months(months) => {
            let month = year * 12 + month - 1 + months * times;
            let starts = |month: i64| days_from_civil((month.div_euclid(12), month % 12 + 1, 1));
            (starts(month) + day - 1).min(starts(month + 1) - 1)
        }
    }
}

fn mark_transfers(path: &Path, payments: &[CardPayment]) -> rusqlite::Result<usize> {
    let mut conn = rusqlite::Connection::open(path)?;
    let tx = conn.transaction()?;
    let transfer = |named: Option<&str>| {
        tx.execute(
            "INSERT INTO transfers (other_account_id)
             VALUES ((SELECT id FROM accounts WHERE name = ?1))",
            [named],
        )?;
        Ok::<_, rusqlite::Error>(tx.last_insert_rowid())
    };
    let mut sides = 0;
    for payment in payments {
        let named = match payment.kind {
            Payment::Linked => None,
            Payment::Likely => continue,
            Payment::CardSideMissing => Some("Meridian card"),
        };
        sides += tx.execute(
            "UPDATE transactions SET category_id = NULL, transfer_id = ?1, set_by = 'hand'
             WHERE memo = ?2 AND payee IN (?3, ?4)",
            rusqlite::params![
                transfer(named)?,
                payment.memo,
                PAYMENT_SENT,
                PAYMENT_RECEIVED
            ],
        )?;
    }
    let one_sided: Vec<i64> = tx
        .prepare(
            "SELECT id FROM transactions
             WHERE payee = ?1 AND amount_minor < 0 AND id % 10 <> 0",
        )?
        .query_map([TO_AN_ACCOUNT_NOT_HERE], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    for id in one_sided {
        sides += tx.execute(
            "UPDATE transactions SET category_id = NULL, transfer_id = ?1, set_by = 'hand'
             WHERE id = ?2",
            [transfer(None)?, id],
        )?;
    }
    tx.commit()?;
    Ok(sides)
}

fn categorise(path: &Path) -> rusqlite::Result<usize> {
    let mut conn = rusqlite::Connection::open(path)?;
    let tx = conn.transaction()?;
    let mut changed = 0;
    for (payee, category) in CATEGORIES {
        changed += tx.execute(
            "UPDATE transactions
             SET category_id = (SELECT id FROM categories WHERE name = ?2), set_by = 'hand'
             WHERE payee = ?1 AND id % 10 <> 0",
            [payee, category],
        )?;
    }
    tx.commit()?;
    Ok(changed)
}

fn statement(
    random: &mut Random,
    currency: Currency,
    account: usize,
    lines: u32,
    payments: &[CardPayment],
) -> Result<Statement, String> {
    let newest = days_from_civil(NEWEST_DAY);
    let scale = 10_i64.pow(u32::from(currency.minor_exponent()));
    let mut statement_lines = Vec::new();
    let mut prints = Vec::new();
    let mut card_payments = payments
        .iter()
        .filter_map(|payment| card_payment_line(payment, account, currency));
    let mut repeating = repeating_lines(account, currency, lines / 4)?.into_iter();
    for line in 0..lines {
        prints.push(Fingerprint::from_text(format!(
            "synthetic|{account}|{line}"
        )));
        if let Some(payment) = card_payments.next() {
            statement_lines.push(payment?);
            continue;
        }
        if let Some(repeating) = repeating.next() {
            statement_lines.push(repeating);
            continue;
        }
        let posted = civil_from_days(newest - i64::from(random.below(SPAN_DAYS)))?;
        let payee = PAYEES[random.below(PAYEES.len() as u32) as usize];
        let minor = if random.below(10) == 0 {
            i64::from(random.below(3_000) + 1) * scale
        } else {
            -(i64::from(random.below(15_000) + 1) * scale / 100).max(1)
        };
        statement_lines.push(StatementLine {
            posted,
            amount: Money::from_minor(minor, currency),
            payee: payee.to_owned(),
            memo: (line % 4 == 0).then(|| format!("Card payment {}", 1_000 + line % 9_000)),
            bank_transaction_id: None,
        });
    }
    Statement::new(StatementAccount::default(), statement_lines, prints).map_err(|e| e.to_string())
}

struct Random(u64);

impl Random {
    fn below(&mut self, bound: u32) -> u32 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        u32::try_from((self.0 >> 33) % u64::from(bound)).expect("below a u32 bound")
    }
}

fn days_from_civil((year, month, day): (i64, i64, i64)) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let month_from_march = (month + 9) % 12;
    let day_of_year = (153 * month_from_march + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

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
