use gpui::{
    App, Bounds, Context, Entity, Focusable, Window, WindowBounds, WindowOptions, div, prelude::*,
    px, size,
};
use stacktite_core::{
    Account, AccountKind, Currency, Date, Fingerprint, Money, Statement, StatementAccount,
    StatementLine,
};
use stacktite_ledger::{ImportTarget, Ledger};
use stacktite_ui::period::AppPeriod;
use stacktite_ui::period_picker::PeriodPicker;
use stacktite_ui::theme;
use stacktite_ui::watch::LedgerWatch;

const POSTED: [(u16, u8, u8); 4] = [(2024, 3, 9), (2025, 7, 21), (2026, 9, 30), (2026, 12, 12)];

struct Demo {
    picker: Entity<PeriodPicker>,
}

impl Render for Demo {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .p(theme::SPACING_8)
            .flex()
            .flex_col()
            .items_start()
            .gap(theme::SPACING_3)
            .bg(theme::COLOR_GROUND)
            .text_color(theme::COLOR_MUTED)
            .font_family(theme::FONT_SANS)
            .font_features(theme::font_features())
            .text_size(theme::TEXT_LABEL)
            .line_height(theme::LEADING_LABEL)
            .child("← → step, ↵ or ↓ opens")
            .child(self.picker.clone())
    }
}

fn import(ledger: &Ledger) -> Result<(), Box<dyn std::error::Error>> {
    let gbp = Currency::new("GBP")?;
    let account = Account::new("Everyday", AccountKind::Current, gbp, None)?;
    let account = ledger.create_account(&account)?;
    let mut lines = Vec::new();
    let mut prints = Vec::new();
    for (year, month, day) in POSTED {
        let posted = Date::new(year, month, day)?;
        lines.push(StatementLine {
            posted,
            amount: Money::from_minor(-340, gbp),
            payee: "LANTERN COFFEE".to_owned(),
            memo: None,
            bank_transaction_id: None,
        });
        prints.push(Fingerprint::from_text(format!("synthetic|{posted}")));
    }
    let statement = Statement::new(StatementAccount::default(), lines, prints)?;
    let target = ImportTarget::Account(account);
    let preview = ledger.preview_import(target, statement, "synthetic.csv")?;
    ledger.commit_import(&preview)?;
    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let ledger = Ledger::open_in_memory()?;
    if !std::env::args().any(|arg| arg == "--empty") {
        import(&ledger)?;
    }
    gpui_platform::application().run(move |cx: &mut App| {
        if let Err(err) = theme::load_fonts(cx) {
            eprintln!("period_picker: could not load the embedded fonts: {err:#}");
        }
        stacktite_ui::bind_all_keys(cx);
        let bounds = Bounds::centered(None, size(px(480.), px(440.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            move |window, cx| {
                let watch = cx.new(|cx| LedgerWatch::new(ledger, cx));
                let period = cx.new(|cx| AppPeriod::new(watch, cx));
                let picker = cx.new(|cx| PeriodPicker::new(period, window, cx));
                window.focus(&picker.focus_handle(cx), cx);
                cx.new(|_| Demo { picker })
            },
        )
        .detach_and_log_err(cx);
        cx.on_window_closed(|cx, _| cx.quit()).detach();
        cx.activate(true);
    });
    Ok(())
}
