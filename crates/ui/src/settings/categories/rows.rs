use std::rc::Rc;

use gpui::{
    AnyElement, App, ClickEvent, Context, Div, FocusHandle, IntoElement, MouseButton, Pixels,
    SharedString, Stateful, Window, div, list, prelude::*, px,
};
use stacktite_ledger::{CategoryId, CategoryRows, RuleAction, StoredRule};

use super::model::{Item, NONE, Shape, counted, number, takes_a_target};
use super::{
    At, CategoriesPage, DeleteRow, EditRow, EditTarget, Load, PutTargetBack, ROWS_CONTEXT,
    RowAbove, RowBelow, TARGET_CONTEXT, TargetEditor,
};
use crate::button;
use crate::dialog;
use crate::icon::Icon;
use crate::money;
use crate::places::accounts::{error_line, help};
use crate::places::ledger::editing::UndoLastChange;
use crate::popover::top_highlight;
use crate::swatch;
use crate::theme;
use crate::undo_slot::{undo_button, undo_slot};
use crate::{FocusNext, FocusPrevious};

const SECTION_GAP: Pixels = px(36.);
const FOOTER: Pixels = px(48.);
const TARGET_WIDTH: Pixels = px(120.);
const TRANSFER_ICON: Pixels = px(10.);
const EDGE: Pixels = px(1.);
const UNDER_NAME: Pixels = px(36.);

impl CategoriesPage {
    fn render_item(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (Some(item), Load::Loaded(shape)) = (self.items.get(index), &self.load) else {
            return div().into_any_element();
        };
        let last = !matches!(
            self.items.get(index + 1),
            Some(Item::Category(_) | Item::Rule(_))
        );
        let at = self.at(window);
        let row = match *item {
            Item::CategoriesHead => self.categories_head(shape, cx).into_any_element(),
            Item::NoCategories => note(
                "No categories",
                "Make one with New category\u{2026}, or name a new one as you set a row\u{2019}s \
                 category.",
            )
            .into_any_element(),
            Item::Category(id) => match shape.category(id) {
                Some(row) => self
                    .category_row(row, at == Some(At::Category(id)), last, cx)
                    .into_any_element(),
                None => div().into_any_element(),
            },
            Item::RulesHead => rules_head(shape).into_any_element(),
            Item::NoRules => note(
                "No rules yet",
                "Set a category in the Ledger or Review. When other rows have the same bank \
                 text, Stacktite offers to make a rule for it.",
            )
            .into_any_element(),
            Item::Rule(id) => match shape.rule(id) {
                Some(rule) => {
                    rule_row(rule, shape, at == Some(At::Rule(id)), last, cx).into_any_element()
                }
                None => div().into_any_element(),
            },
        };
        let is_end = index + 1 == self.items.len();
        div()
            .w_full()
            .flex()
            .justify_center()
            .px(theme::SPACING_12)
            .when(index == 0, |item| item.pt(theme::SPACING_8))
            .when(is_end, |item| item.pb(theme::SPACING_8))
            .child(div().w_full().max_w(theme::CONTAINER_DIALOG).child(row))
            .into_any_element()
    }

    fn categories_head(&self, shape: &Shape, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let click = cx.listener(|page, _: &ClickEvent, window, cx| page.new_category(window, cx));
        let press =
            cx.listener(|page, _: &button::Press, window, cx| page.new_category(window, cx));
        let new = button::link("new-category", "New category\u{2026}", &self.new_focus)
            .on_click(click)
            .on_action(press);
        let columns = (!shape.categories.is_empty()).then(|| {
            head()
                .child(div().w(theme::SPACING_SWATCH).flex_none())
                .child(name_column().child("Category"))
                .child(target_column().child("Monthly target"))
                .child(count_column().child("Rules"))
                .child(last_column().child("Rows this year"))
        });
        section(div().child(dialog::title("Categories")), new).children(columns)
    }

    fn category_row(
        &self,
        row: &CategoryRows,
        focused: bool,
        last: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let stored = &row.stored;
        let id = stored.id;
        let editor = self.target.as_ref().filter(|target| target.category == id);
        let target = match editor {
            Some(editor) => render_editor(editor, cx).into_any_element(),
            None => render_target(row, cx).into_any_element(),
        };
        let below = editor.and_then(|editor| self.below_editor(editor));
        let columns = columns()
            .child(swatch::filled(theme::swatch(stored.category.swatch)))
            .child(
                name_column()
                    .text_size(theme::TEXT_BODY)
                    .line_height(theme::LEADING_BODY)
                    .text_color(theme::COLOR_INK)
                    .child(stored.category.name.as_str().to_owned()),
            )
            .child(target_column().child(target))
            .child(
                count_column()
                    .child(number(row.rules))
                    .text_color(if row.rules == 0 {
                        theme::COLOR_FAINT
                    } else {
                        theme::COLOR_INK_2
                    }),
            )
            .child(
                last_column()
                    .text_color(theme::COLOR_MUTED)
                    .child(number(row.transactions)),
            );
        body(At::Category(id), focused, last, cx)
            .child(columns)
            .children(below)
    }

    fn below_editor(&self, editor: &TargetEditor) -> Option<Div> {
        let below = || {
            div()
                .pl(UNDER_NAME)
                .pr(theme::SPACING_4)
                .pb(theme::SPACING_2_5)
        };
        if let Some(why) = &editor.error {
            return Some(below().child(error_line(why.clone())));
        }
        let other = self.shape()?.another_currency(editor.shown_in)?;
        Some(below().child(help(format!(
            "For another currency, start with its code, such as {other}."
        ))))
    }

    fn render_footer(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let undo = cx.listener(|page, _: &(), window, cx| page.undo(window, cx));
        let undo = Rc::new(move |window: &mut Window, cx: &mut App| undo(&(), window, cx));
        let changes = self.changes.read(cx);
        let slot = changes.last_rule_change().cloned().map(|done| {
            undo_slot(
                done,
                Some(undo_button("settings-undo", &self.undo_focus, undo)),
            )
        });
        let problem = self.problem.as_ref().or(changes.problem());
        let aside = match problem {
            Some(problem) => div().min_w_0().child(error_line(problem.clone())),
            None => div()
                .flex_none()
                .flex()
                .gap(theme::SPACING_4)
                .text_color(theme::COLOR_FAINT)
                .children(self.hints(window).iter().map(|(key, what)| {
                    div()
                        .flex()
                        .gap(theme::SPACING_1)
                        .child(div().text_color(theme::COLOR_INK_2).child(*key))
                        .child(*what)
                })),
        };
        div()
            .h(FOOTER)
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .gap(theme::SPACING_5)
            .px(theme::SPACING_6)
            .rounded_br(theme::RADIUS_WINDOW)
            .bg(theme::COLOR_SHEET_FOOTER)
            .border_t_1()
            .border_color(theme::COLOR_HAIRLINE)
            .text_size(theme::TEXT_META)
            .line_height(theme::LEADING_LABEL)
            .child(div().min_w_0().children(slot))
            .child(aside)
    }

    pub(super) fn hints(&self, window: &Window) -> &'static [(&'static str, &'static str)] {
        const TARGET: &[(&str, &str)] = &[("\u{21b5}", "save"), ("esc", "put back")];
        const CATEGORY: &[(&str, &str)] = &[
            ("J K", "move"),
            ("\u{21b5}", "edit"),
            ("T", "target"),
            ("\u{232b}", "delete"),
        ];
        const OTHER: &[(&str, &str)] = &[
            ("J K", "move"),
            ("\u{21b5}", "edit"),
            ("\u{232b}", "delete"),
        ];
        if self.target.is_some() {
            return TARGET;
        }
        match self.at(window) {
            Some(At::Category(id)) => {
                let row = self.shape().and_then(|shape| shape.category(id));
                if row.is_some_and(takes_a_target) {
                    CATEGORY
                } else {
                    OTHER
                }
            }
            Some(At::Rule(_)) => OTHER,
            None => &[],
        }
    }
}

impl Render for CategoriesPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rows = match &self.load {
            Load::Loading => div().size_full().into_any_element(),
            Load::Failed(message) => div()
                .px(theme::SPACING_12)
                .py(theme::SPACING_8)
                .child(error_line(message.clone()))
                .into_any_element(),
            Load::Loaded(_) => list(
                self.list.clone(),
                cx.processor(|page, index, window, cx| page.render_item(index, window, cx)),
            )
            .size_full()
            .into_any_element(),
        };
        div()
            .id("settings-categories")
            .key_context(ROWS_CONTEXT)
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .on_action(cx.listener(|page, _: &RowAbove, window, cx| page.step(false, window, cx)))
            .on_action(cx.listener(|page, _: &RowBelow, window, cx| page.step(true, window, cx)))
            .on_action(cx.listener(|page, _: &EditRow, window, cx| {
                if let Some(at) = page.at(window) {
                    page.edit_at(at, window, cx);
                }
            }))
            .on_action(cx.listener(|page, _: &DeleteRow, window, cx| {
                if let Some(at) = page.at(window) {
                    page.ask_to_delete(at, window, cx);
                }
            }))
            .on_action(cx.listener(|page, _: &EditTarget, window, cx| {
                if let Some(At::Category(id)) = page.at(window) {
                    page.edit_target(id, window, cx);
                }
            }))
            .on_action(cx.listener(|page, _: &UndoLastChange, window, cx| page.undo(window, cx)))
            .child(
                tracked("settings-category-rows", &self.categories_focus)
                    .child(tracked("settings-rule-rows", &self.rules_focus).child(rows)),
            )
            .child(self.render_footer(window, cx))
    }
}

fn tracked(id: &'static str, focus: &FocusHandle) -> Stateful<Div> {
    div()
        .id(id)
        .track_focus(focus)
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
}

fn render_target(row: &CategoryRows, cx: &mut Context<CategoriesPage>) -> impl IntoElement + use<> {
    let id = row.stored.id;
    if !takes_a_target(row) {
        return div()
            .id("no-target")
            .text_color(theme::COLOR_FAINT)
            .child(NONE);
    }
    let (text, colour) = match row.stored.target {
        Some(target) => (
            SharedString::from(money::format(target.amount())),
            theme::COLOR_INK_2,
        ),
        None => ("No target".into(), theme::COLOR_FAINT),
    };
    div()
        .id("target")
        .h(theme::SPACING_CELL_EDITOR)
        .max_w_full()
        .flex()
        .items_center()
        .px(theme::SPACING_2)
        .ml(-theme::SPACING_2)
        .rounded(theme::RADIUS_SM)
        .cursor_pointer()
        .hover(|style| style.bg(theme::COLOR_WELL))
        .text_color(colour)
        .on_click(cx.listener(move |page, _, window, cx| {
            page.edit_target(id, window, cx);
            cx.stop_propagation();
        }))
        .child(div().min_w_0().truncate().child(text))
}

fn render_editor(
    editor: &TargetEditor,
    cx: &mut Context<CategoriesPage>,
) -> impl IntoElement + use<> {
    let id: CategoryId = editor.category;
    let leave = |page: &mut CategoriesPage, window: &mut Window, cx: &mut Context<_>| {
        if page.save_target(window, cx) {
            cx.propagate();
        }
    };
    div()
        .id("target-editor")
        .key_context(TARGET_CONTEXT)
        .w(TARGET_WIDTH)
        .on_mouse_down(MouseButton::Left, |_, window, cx| {
            window.prevent_default();
            cx.stop_propagation();
        })
        .on_mouse_down_out(cx.listener(move |page, _, window, cx| {
            if page
                .target
                .as_ref()
                .is_some_and(|target| target.category == id)
            {
                page.save_target(window, cx);
            }
        }))
        .on_click(|_, _, cx| cx.stop_propagation())
        .on_action(cx.listener(|page, _: &PutTargetBack, window, cx| {
            page.put_target_back(window, cx);
        }))
        .on_action(cx.listener(move |page, _: &FocusNext, window, cx| leave(page, window, cx)))
        .on_action(cx.listener(move |page, _: &FocusPrevious, window, cx| leave(page, window, cx)))
        .child(editor.input.clone())
}

fn rules_head(shape: &Shape) -> impl IntoElement + use<> {
    let rules = shape.rules.len();
    let title =
        div()
            .flex()
            .items_baseline()
            .gap(theme::SPACING_2_5)
            .child(dialog::title("Rules"))
            .children((rules > 0).then(|| {
                div().child("Made in the Ledger or Review. Your hand-set rows always win.")
            }));
    let count = (rules > 0).then(|| counted(rules, "rule"));
    let columns = (rules > 0).then(|| {
        head()
            .child(name_column().child("When bank text has"))
            .child(action_column().child("Put it in"))
            .child(count_column().child("Matched"))
            .child(last_column().child("Made"))
    });
    section(title, div().flex_none().children(count))
        .pt(SECTION_GAP)
        .children(columns)
}

fn rule_row(
    rule: &StoredRule,
    shape: &Shape,
    focused: bool,
    last: bool,
    cx: &mut Context<CategoriesPage>,
) -> impl IntoElement + use<> {
    let (mark, name, colour) = match rule.rule.action {
        RuleAction::Category(id) => {
            let swatch = shape
                .category(id)
                .map(|row| swatch::filled(theme::swatch(row.stored.category.swatch)));
            (
                swatch.map(IntoElement::into_any_element),
                shape.category_name(id),
                theme::COLOR_INK_2,
            )
        }
        RuleAction::Transfer(named) => {
            let icon = Icon::Transfer.render(TRANSFER_ICON, theme::COLOR_MUTED);
            (
                Some(icon.into_any_element()),
                shape.transfer(named),
                theme::COLOR_MUTED,
            )
        }
    };
    let columns = columns()
        .child(
            name_column()
                .text_color(theme::COLOR_INK)
                .child(rule.rule.words.as_str().to_owned()),
        )
        .child(
            action_column()
                .flex()
                .items_center()
                .gap(theme::SPACING_2)
                .children(mark)
                .child(div().min_w_0().truncate().text_color(colour).child(name)),
        )
        .child(
            count_column()
                .text_color(if rule.transactions == 0 {
                    theme::COLOR_FAINT
                } else {
                    theme::COLOR_INK_2
                })
                .child(number(rule.transactions)),
        )
        .child(
            last_column()
                .text_color(theme::COLOR_MUTED)
                .child(shape.made(rule.made_on)),
        );
    body(At::Rule(rule.id), focused, last, cx).child(columns)
}

fn section(title: Div, aside: impl IntoElement) -> Div {
    div().w_full().flex().flex_col().child(
        div()
            .flex()
            .items_baseline()
            .justify_between()
            .gap(theme::SPACING_4)
            .pb(theme::SPACING_3)
            .text_size(theme::TEXT_META)
            .line_height(theme::LEADING_LABEL)
            .text_color(theme::COLOR_FAINT)
            .child(title)
            .child(aside),
    )
}

fn columns() -> Div {
    div()
        .w_full()
        .h(theme::SPACING_ROW_CATEGORY - EDGE)
        .flex()
        .items_center()
        .gap(theme::SPACING_3)
        .px(theme::SPACING_4 - EDGE)
}

fn head() -> Div {
    columns()
        .h(theme::SPACING_ICON_BUTTON)
        .rounded_t(theme::RADIUS_LG)
        .border_1()
        .border_color(theme::COLOR_HAIRLINE)
        .bg(theme::COLOR_SURFACE)
        .shadow(vec![top_highlight()])
        .text_size(theme::TEXT_META)
        .line_height(theme::LEADING_LABEL)
        .text_color(theme::COLOR_FAINT)
}

fn focus_bar() -> Div {
    div()
        .absolute()
        .top_0()
        .bottom_0()
        .left_0()
        .w(theme::SPACING_0_5)
        .bg(theme::COLOR_ACCENT)
}

fn body(at: At, focused: bool, last: bool, cx: &mut Context<CategoriesPage>) -> Stateful<Div> {
    let (kind, id) = match at {
        At::Category(id) => ("settings-category", id.to_string()),
        At::Rule(id) => ("settings-rule", id.to_string()),
    };
    div()
        .id(SharedString::from(format!("{kind}-{id}")))
        .w_full()
        .flex()
        .flex_col()
        .border_x_1()
        .border_b_1()
        .border_color(if last {
            theme::COLOR_HAIRLINE
        } else {
            theme::COLOR_HAIRLINE_SOFT
        })
        .when(last, |row| row.rounded_b(theme::RADIUS_LG))
        .bg(theme::COLOR_SURFACE)
        .text_size(theme::TEXT_LABEL)
        .line_height(theme::LEADING_LABEL)
        .cursor_pointer()
        .hover(|style| style.bg(theme::COLOR_SURFACE_HOVER))
        .when(focused, |row| {
            row.bg(theme::COLOR_SURFACE_HOVER)
                .relative()
                .child(focus_bar())
        })
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |page, _, window, cx| page.point_to(at, window, cx)),
        )
        .on_click(cx.listener(move |page, _: &ClickEvent, window, cx| {
            page.edit_at(at, window, cx);
        }))
}

fn name_column() -> Div {
    div().flex_1().min_w_0().truncate()
}

fn target_column() -> Div {
    div().w(theme::CONTAINER_COLUMN_ACCOUNT).flex_none().flex()
}

fn action_column() -> Div {
    div().w(theme::CONTAINER_COLUMN_CATEGORY).flex_none()
}

fn count_column() -> Div {
    div()
        .w(theme::CONTAINER_COLUMN_FIGURE)
        .flex_none()
        .text_right()
}

fn last_column() -> Div {
    div()
        .w(theme::CONTAINER_COLUMN_AMOUNT)
        .flex_none()
        .text_right()
}

fn note(title: &'static str, text: &'static str) -> Div {
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(theme::SPACING_1)
        .px(theme::SPACING_4)
        .py(theme::SPACING_3_5)
        .rounded(theme::RADIUS_LG)
        .border_1()
        .border_color(theme::COLOR_HAIRLINE)
        .bg(theme::COLOR_SURFACE)
        .shadow(vec![top_highlight()])
        .child(
            div()
                .text_size(theme::TEXT_BODY)
                .line_height(theme::LEADING_BODY)
                .font_weight(theme::FONT_WEIGHT_MEDIUM)
                .child(title),
        )
        .child(help(text))
}
