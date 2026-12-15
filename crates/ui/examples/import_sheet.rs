//! The import sheet in a window of its own, over an in-memory ledger, for
//! checking it by hand until the app can open it (SLI-252).
//!
//! Run it with `cargo run -p stacktite-ui --example import_sheet -- [FILE]
//! [--empty]`. With no file it opens the system's file picker. The file is
//! read with a fixed mapping for a plain CSV: the date (day first) in the
//! first column, the payee in the third, a signed amount in the fourth and
//! one header row, as in `crates/import/src/csv/fixtures/uk_current.csv`.
//! That mapping lives here, never in the app: until the mapping step
//! exists, nothing the app runs can read a CSV file.
//!
//! The ledger starts with two synthetic accounts, one of them imported into
//! once, so the sheet starts on it; `--empty` starts with no accounts, as a
//! first import does. Nothing touches a database on disk.

use std::path::PathBuf;

use gpui::{
    App, Bounds, Context, Entity, SharedString, Window, WindowBounds, WindowOptions, div,
    prelude::*, px, size,
};
use stacktite_core::{
    Account, AccountKind, AmountColumns, CsvDelimiter, CsvMapping, Currency, Date, DateOrder,
    DecimalSeparator, Money, MoneyOut, Statement, StatementAccount, StatementLine,
};
use stacktite_ledger::Ledger;
use stacktite_ui::import_sheet::{self, ImportSheet, ImportSheetEvent};
use stacktite_ui::theme;
use stacktite_ui::watch::LedgerWatch;

/// The fixed mapping described above.
fn mapping() -> CsvMapping {
    CsvMapping {
        delimiter: CsvDelimiter::Comma,
        header_rows: 1,
        date_column: 0,
        date_order: DateOrder::DayMonthYear,
        amount: AmountColumns::Signed(3),
        money_out: MoneyOut::Negative,
        decimal_separator: DecimalSeparator::Point,
        payee_column: 2,
        memo_column: Some(1),
        pending: None,
        transaction_id_column: None,
    }
}

/// An in-memory ledger with synthetic accounts, unless `empty`.
fn ledger(empty: bool) -> Ledger {
    let ledger = Ledger::open_in_memory().expect("an in-memory ledger opens");
    if empty {
        return ledger;
    }
    let gbp = Currency::new("GBP").expect("GBP is a currency");
    let everyday = Account::new("Everyday", AccountKind::Current, gbp, None).expect("valid");
    let saver = Account::new("Rainy day", AccountKind::Savings, gbp, None).expect("valid");
    let everyday = ledger.create_account(&everyday).expect("created");
    ledger.create_account(&saver).expect("created");
    // One line the fixture also holds, so re-reading it shows one skipped.
    let line = StatementLine {
        posted: Date::new(2026, 12, 10).expect("a day"),
        amount: Money::from_minor(-8_520, gbp),
        payee: "OCTOPUS \"ENERGY\"".to_owned(),
        memo: Some("DD".to_owned()),
        bank_transaction_id: None,
    };
    let statement = stacktite_import::build_statement(StatementAccount::default(), vec![line])
        .expect("one line makes a statement");
    import(&ledger, everyday, statement);
    ledger
}

fn import(ledger: &Ledger, account: stacktite_ledger::AccountId, statement: Statement) {
    let preview = ledger.preview_import(account, statement).expect("preview");
    ledger
        .commit_import(&preview, "earlier.csv")
        .expect("commit");
}

/// A window with the sheet over an empty ground, and a line saying what
/// the sheet last did.
struct Demo {
    watch: Entity<LedgerWatch>,
    sheet: Option<Entity<ImportSheet>>,
    status: SharedString,
}

impl Demo {
    /// Opens the sheet on `path`, or on the file the user picks.
    fn new(
        watch: Entity<LedgerWatch>,
        path: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let chosen = match path {
            Some(path) => gpui::Task::ready(Ok(Some(path))),
            None => import_sheet::choose_file(cx),
        };
        cx.spawn_in(window, async move |this, cx| match chosen.await {
            Ok(Some(path)) => {
                this.update_in(cx, |demo, window, cx| demo.open(path, window, cx))
                    .ok();
            }
            Ok(None) => eprintln!("no file chosen"),
            Err(message) => eprintln!("{message}"),
        })
        .detach();
        Demo {
            watch,
            sheet: None,
            status: "The sheet is closed.".into(),
        }
    }

    fn open(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let watch = self.watch.clone();
        let sheet = cx.new(|cx| ImportSheet::new(path, mapping(), watch, window, cx));
        cx.subscribe(&sheet, |demo, _sheet, event, cx| {
            match event {
                ImportSheetEvent::Imported(committed) => {
                    demo.status = format!("Added {} rows.", committed.added).into();
                }
                ImportSheetEvent::Closed => demo.sheet = None,
            }
            cx.notify();
        })
        .detach();
        self.sheet = Some(sheet);
        cx.notify();
    }
}

impl Render for Demo {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .relative()
            .bg(theme::COLOR_GROUND)
            .text_color(theme::COLOR_INK)
            .font_family(theme::FONT_SANS)
            .font_features(theme::font_features())
            .text_size(theme::TEXT_BODY)
            .line_height(theme::LEADING_BODY)
            .child(
                div()
                    .p(theme::SPACING_8)
                    .text_color(theme::COLOR_MUTED)
                    .child(self.status.clone()),
            )
            .children(self.sheet.clone())
    }
}

fn main() {
    let mut path = None;
    let mut empty = false;
    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "--empty" => empty = true,
            _ => path = Some(PathBuf::from(arg)),
        }
    }
    let ledger = ledger(empty);

    gpui_platform::application().run(move |cx: &mut App| {
        if let Err(err) = theme::load_fonts(cx) {
            eprintln!("could not load the embedded fonts: {err:#}");
        }
        stacktite_ui::bind_all_keys(cx);
        let bounds = Bounds::centered(None, size(px(1200.), px(800.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            |window, cx| {
                let watch = cx.new(|cx| LedgerWatch::new(ledger, cx));
                cx.new(|cx| Demo::new(watch, path, window, cx))
            },
        )
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}
