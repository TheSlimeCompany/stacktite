use std::time::Duration;

use gpui::{
    App, Bounds, Context, Div, Entity, Focusable, Pixels, SharedString, Window, WindowBounds,
    WindowOptions, div, prelude::*, px, size,
};
use stacktite_core::{Category, CategoryName, Swatch};
use stacktite_ui::category_combobox::{CategoryCombobox, CategoryComboboxEvent, Choice, FieldSize};
use stacktite_ui::theme;

const FEW: [&str; 10] = [
    "Bills",
    "Eating out",
    "Entertainment",
    "Groceries",
    "Income",
    "Other",
    "Rent or mortgage",
    "Shopping",
    "Transfers",
    "Transport",
];

const MORE: [&str; 6] = [
    "Café",
    "Greater London travel",
    "Presents for birthdays, weddings and everyone’s new babies",
    "Straßenbahn",
    "Treats",
    "Über-long-single-word-that-has-nowhere-to-break-at-all",
];

struct Row {
    text: &'static str,
    amount: &'static str,
    field: Entity<CategoryCombobox<usize>>,
    choices: Vec<Choice<usize>>,
}

struct Demo {
    rows: Vec<Row>,
    status: SharedString,
}

fn choice(id: usize, name: &str) -> Option<Choice<usize>> {
    let number = u8::try_from(id % usize::from(Swatch::COUNT)).ok()? + 1;
    Some(Choice {
        id,
        category: Category {
            name: CategoryName::new(name).ok()?,
            swatch: Swatch::new(number)?,
        },
    })
}

fn choices(names: impl IntoIterator<Item = String>) -> Vec<Choice<usize>> {
    let mut names: Vec<String> = names.into_iter().collect();
    names.sort_by_key(|name| name.to_lowercase());
    names
        .iter()
        .enumerate()
        .filter_map(|(id, name)| choice(id, name))
        .collect()
}

impl Demo {
    fn new(changing: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let few = choices(FEW.map(String::from));
        let many = choices(
            FEW.iter()
                .chain(&MORE)
                .map(|name| (*name).to_owned())
                .chain((1..=2000).map(|number| format!("Project {number:04}"))),
        );
        let rows = [
            (
                "RIVERSIDE NOODLE BAR",
                "−£27.50",
                FieldSize::LedgerCell,
                few.clone(),
                Some(1),
            ),
            (
                "CITY GYM MEMBERSHIP",
                "−£32.00",
                FieldSize::LedgerCell,
                many.clone(),
                None,
            ),
            (
                "TOWN HALL CAR PARK",
                "−£4.50",
                FieldSize::ReviewField,
                many,
                None,
            ),
            (
                "HOMESTEAD HARDWARE",
                "−£221.38",
                FieldSize::ReviewField,
                Vec::new(),
                None,
            ),
            (
                "PAPERBACK BOOKS LTD",
                "−£18.99",
                FieldSize::ReviewField,
                few,
                None,
            ),
        ]
        .into_iter()
        .enumerate()
        .map(|(index, (text, amount, field_size, choices, current))| {
            let offered = choices.clone();
            let field =
                cx.new(|cx| CategoryCombobox::new(field_size, offered, current, window, cx));
            cx.subscribe_in(&field, window, move |demo, _, event, window, cx| {
                demo.reported(index, event, window, cx);
            })
            .detach();
            Row {
                text,
                amount,
                field,
                choices,
            }
        })
        .collect();
        let demo = Demo {
            rows,
            status: "Press ↵ or click a field.".into(),
        };
        window.focus(&demo.rows[0].field.focus_handle(cx), cx);
        if changing {
            cx.spawn(async move |demo, cx| {
                for number in 1.. {
                    cx.background_executor().timer(Duration::from_secs(3)).await;
                    let name = format!("Eaten elsewhere {number}");
                    if demo.update(cx, |demo, cx| demo.add(0, &name, cx)).is_err() {
                        break;
                    }
                }
            })
            .detach();
        }
        demo
    }

    fn add(&mut self, index: usize, name: &str, cx: &mut Context<Self>) -> Option<usize> {
        let row = &mut self.rows[index];
        let id = row.choices.len();
        row.choices.push(choice(id, name)?);
        let choices = row.choices.clone();
        row.field
            .update(cx, |field, cx| field.set_choices(choices, cx));
        Some(id)
    }

    fn reported(
        &mut self,
        index: usize,
        event: &CategoryComboboxEvent<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        println!("{}: {event:?}", self.rows[index].text);
        self.status = format!("{}: {event:?}", self.rows[index].text).into();
        let chosen = match event {
            CategoryComboboxEvent::Chosen(id) => Some(*id),
            CategoryComboboxEvent::New(name) => self.add(index, name.as_str(), cx),
            CategoryComboboxEvent::NextUncategorised => {
                self.open_after(index, window, cx);
                None
            }
            CategoryComboboxEvent::Transfer | CategoryComboboxEvent::Cancelled => None,
        };
        if chosen.is_some() {
            self.rows[index]
                .field
                .update(cx, |field, cx| field.set_current(chosen, cx));
        }
        cx.notify();
    }

    fn open_after(&self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let next = (1..self.rows.len())
            .map(|step| (index + step) % self.rows.len())
            .find(|&other| self.rows[other].field.read(cx).current().is_none());
        if let Some(next) = next {
            self.rows[next]
                .field
                .update(cx, |field, cx| field.open(window, cx));
        }
    }

    fn render_row(row: &Row, height: Pixels, width: Pixels) -> Div {
        div()
            .h(height)
            .px(theme::SPACING_6)
            .flex()
            .items_center()
            .gap(theme::SPACING_4)
            .border_b_1()
            .border_color(theme::COLOR_HAIRLINE_SOFT)
            .child(div().flex_1().child(row.text))
            .child(div().w(width).flex_none().child(row.field.clone()))
            .child(
                div()
                    .w(theme::CONTAINER_COLUMN_AMOUNT)
                    .flex_none()
                    .text_right()
                    .child(row.amount),
            )
    }
}

fn caption(text: &'static str) -> Div {
    div()
        .px(theme::SPACING_6)
        .pt(theme::SPACING_5)
        .pb(theme::SPACING_2)
        .text_size(theme::TEXT_META)
        .text_color(theme::COLOR_MUTED)
        .child(text)
}

impl Render for Demo {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let cell =
            |row| Self::render_row(row, theme::SPACING_ROW, theme::CONTAINER_COLUMN_CATEGORY);
        let field =
            |row| Self::render_row(row, theme::SPACING_REVIEW_ROW, theme::CONTAINER_FIELD_SHORT);
        div()
            .size_full()
            .relative()
            .bg(theme::COLOR_GROUND)
            .text_color(theme::COLOR_INK)
            .font_family(theme::FONT_SANS)
            .font_features(theme::font_features())
            .text_size(theme::TEXT_LABEL)
            .line_height(theme::LEADING_LABEL)
            .flex()
            .flex_col()
            .child(caption("Ledger rows: a few categories, then two thousand"))
            .children(self.rows[..2].iter().map(cell))
            .child(caption("Review rows: two thousand categories, then none"))
            .children(self.rows[2..4].iter().map(field))
            .child(
                div()
                    .px(theme::SPACING_6)
                    .pt(theme::SPACING_5)
                    .text_color(theme::COLOR_FAINT)
                    .child(self.status.clone()),
            )
            .child(
                div()
                    .absolute()
                    .right(theme::SPACING_2)
                    .bottom(theme::SPACING_3)
                    .w(theme::CONTAINER_FIELD_SHORT)
                    .child(self.rows[4].field.clone()),
            )
    }
}

fn main() {
    let changing = std::env::args().any(|arg| arg == "--changing");
    gpui_platform::application().run(move |cx: &mut App| {
        if let Err(err) = theme::load_fonts(cx) {
            eprintln!("category_combobox: could not load the embedded fonts: {err:#}");
        }
        stacktite_ui::bind_all_keys(cx);
        let bounds = Bounds::centered(None, size(px(960.), px(640.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            move |window, cx| cx.new(|cx| Demo::new(changing, window, cx)),
        )
        .detach_and_log_err(cx);
        cx.on_window_closed(|cx, _| cx.quit()).detach();
        cx.activate(true);
    });
}
