use gpui::{
    App, Bounds, Context, Entity, Window, WindowBounds, WindowOptions, div, prelude::*, px, size,
};
use stacktite_core::{
    Account, AccountKind, Currency, Date, Fingerprint, Money, MonthlyTarget, Statement,
    StatementAccount, StatementLine,
};
use stacktite_ledger::{CategoryFilter, CategoryId, ImportTarget, Ledger, TransactionFilter};
use stacktite_ui::changes::Changes;
use stacktite_ui::period::AppPeriod;
use stacktite_ui::period_picker::PeriodPicker;
use stacktite_ui::places::Place;
use stacktite_ui::places::ledger::{Drill, LedgerView};
use stacktite_ui::theme;
use stacktite_ui::watch::LedgerWatch;

const CATEGORY: &str = "Groceries";
const TARGET: i64 = 45_000;
const YEAR: u16 = 2026;
const SHOPS: [(&str, i64); 4] = [
    ("GREENWAY SUPERMARKET 112", -5_218),
    ("FIELDHOUSE FARM SHOP", -1_460),
    ("NORTH STREET BAKERY", -640),
    ("CORNER SHOP 24", -435),
];

struct Demo {
    view: Entity<LedgerView>,
}

impl Render for Demo {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .key_context(stacktite_ui::places::KEY_CONTEXT)
            .flex()
            .flex_col()
            .px(theme::SPACING_8)
            .bg(theme::COLOR_GROUND)
            .text_color(theme::COLOR_INK)
            .font_family(theme::FONT_SANS)
            .font_features(theme::font_features())
            .text_size(theme::TEXT_BODY)
            .line_height(theme::LEADING_BODY)
            .child(self.view.clone())
    }
}

fn import(ledger: &Ledger, name: &str, first_day: u8) -> Result<(), Box<dyn std::error::Error>> {
    let gbp = Currency::new("GBP")?;
    let account = Account::new(name, AccountKind::Current, gbp, None)?;
    let account = ledger.create_account(&account)?;
    let mut lines = Vec::new();
    let mut prints = Vec::new();
    for month in 5..=11 {
        for day in (first_day..=28).step_by(2) {
            let (payee, minor) = SHOPS[usize::from(day + month) % SHOPS.len()];
            let posted = Date::new(YEAR, month, day)?;
            lines.push(StatementLine {
                posted,
                amount: Money::from_minor(minor - i64::from(month) * 10, gbp),
                payee: payee.to_owned(),
                memo: None,
                bank_transaction_id: None,
            });
            prints.push(Fingerprint::from_text(format!("synthetic|{posted}")));
        }
    }
    let statement = Statement::new(StatementAccount::default(), lines, prints)?;
    let target = ImportTarget::Account(account);
    let preview = ledger.preview_import(target, statement, "synthetic.csv")?;
    ledger.commit_import(&preview)?;
    Ok(())
}

fn fill(ledger: &Ledger) -> Result<CategoryId, Box<dyn std::error::Error>> {
    import(ledger, "Credit card", 1)?;
    import(ledger, "Current", 2)?;
    let (_, categories) = ledger.list_categories()?;
    let category = categories
        .iter()
        .find(|stored| stored.category.name.as_str() == CATEGORY)
        .ok_or("the starter categories have changed")?
        .id;
    let everything = TransactionFilter::everything();
    let (_, page) = ledger.list_transactions(&everything, None, 500)?;
    let ids: Vec<_> = page.transactions.iter().map(|stored| stored.id).collect();
    ledger.set_category(&ids, Some(category))?;
    let target = Money::from_minor(TARGET, Currency::new("GBP")?);
    ledger.set_category_target(category, Some(MonthlyTarget::new(target)?))?;
    Ok(category)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let ledger = Ledger::open_in_memory()?;
    let category = fill(&ledger)?;
    gpui_platform::application().run(move |cx: &mut App| {
        if let Err(err) = theme::load_fonts(cx) {
            eprintln!("ledger_drill: could not load the embedded fonts: {err:#}");
        }
        stacktite_ui::bind_all_keys(cx);
        let bounds = Bounds::centered(None, size(px(1056.), px(800.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            move |window, cx| {
                let watch = cx.new(|cx| LedgerWatch::new(ledger, cx));
                let period = cx.new(|cx| AppPeriod::new(watch.clone(), cx));
                let picker = cx.new(|cx| PeriodPicker::new(period.clone(), window, cx));
                let changes = cx.new(|_| Changes::new(watch.clone()));
                let drill =
                    Drill::into_category(CategoryFilter::In(category), CATEGORY, Place::Home);
                let view = cx.new(|cx| {
                    LedgerView::drilled(watch, period, picker, changes, drill, window, cx)
                });
                cx.new(|_| Demo { view })
            },
        )
        .detach_and_log_err(cx);
        cx.on_window_closed(|cx, _| cx.quit()).detach();
        cx.activate(true);
    });
    Ok(())
}
