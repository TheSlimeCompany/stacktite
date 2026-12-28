use std::rc::Rc;

use gpui::{
    App, ClickEvent, Context, Div, Entity, FocusHandle, MouseButton, Pixels, SharedString,
    Stateful, Window, div, prelude::*, px,
};
use stacktite_ledger::RuleMatches;

use super::{Offer, Phase, RuleOffer, form};
use crate::button;
use crate::focus;
use crate::icon::Icon;
use crate::money;
use crate::popover::{ring, top_highlight};
use crate::sheet::focus_ring;
use crate::theme;
use crate::undo_slot::{undo_button, undo_slot};

const ICON: Pixels = px(14.);
const BUTTON: Pixels = theme::SPACING_6;
const LONG_WORDS: usize = 6;
const WORDS_AT_LEAST: Pixels = px(40.);
const GIVES_WAY_FIRST: f32 = 1_000.;

pub(crate) fn foot(view: &Entity<RuleOffer>, keys_work: bool, cx: &App) -> Option<Div> {
    let offer = view.read(cx);
    let Phase::Shown(shown) = &offer.phase else {
        return None;
    };
    Some(match &shown.form {
        Some(form) => form::render(view, &shown.offer, form),
        None => strip(view, offer, &shown.offer, keys_work),
    })
}

pub(crate) fn made(view: &Entity<RuleOffer>, cx: &App) -> Option<Div> {
    let offer = view.read(cx);
    let Phase::Made = offer.phase else {
        return None;
    };
    let done = offer.changes.read(cx).last()?.clone();
    let undo = undo_button(
        "rule-undo",
        &offer.undo_focus,
        press(view, |offer, _, cx| offer.undo(cx)),
    );
    Some(
        ground()
            .h(theme::SPACING_12)
            .flex()
            .items_center()
            .bg(theme::COLOR_SHEET_FOOTER)
            .child(undo_slot(done, Some(undo))),
    )
}

pub(super) fn ground() -> Div {
    div()
        .flex_none()
        .pl(theme::SPACING_8)
        .pr(theme::SPACING_6)
        .bg(theme::COLOR_SURFACE_HOVER)
        .border_t_1()
        .border_color(theme::COLOR_HAIRLINE)
        .text_size(theme::TEXT_LABEL)
        .line_height(theme::LEADING_LABEL)
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
}

fn strip(view: &Entity<RuleOffer>, state: &RuleOffer, offer: &Offer, keys_work: bool) -> Div {
    let key = |key: &'static str| keys_work.then_some(key);
    let name = offer.category_name(offer.rule.category);
    let words = SharedString::from(offer.rule.words.as_str().to_owned());
    let is_long = words.chars().count() > LONG_WORDS;
    let question = div()
        .flex_1()
        .min_w_0()
        .flex()
        .gap(theme::SPACING_1)
        .whitespace_nowrap()
        .text_color(theme::COLOR_INK)
        .child(div().flex_none().child("Always put"))
        .child(
            div()
                .min_w_0()
                .when(is_long, |words| words.min_w(WORDS_AT_LEAST))
                .map(|mut words| {
                    words.style().flex_shrink = Some(GIVES_WAY_FIRST);
                    words
                })
                .truncate()
                .font_weight(theme::FONT_WEIGHT_MEDIUM)
                .child(words),
        )
        .child(div().min_w_0().truncate().child(format!("in {name}?")))
        .children(others(offer.rule.others, offer.rule.matches).map(|others| {
            div()
                .flex_none()
                .text_color(theme::COLOR_MUTED)
                .child(others)
        }));
    ground()
        .h(theme::SPACING_ROW_CHECKLIST)
        .flex()
        .items_center()
        .gap(theme::SPACING_3)
        .child(Icon::Rule.render(ICON, theme::COLOR_ACCENT_TEXT))
        .child(question)
        .child(small_button(
            "rule-not-now",
            Look::Bare,
            "Not now",
            key("esc"),
            &state.not_now_focus,
            press(view, RuleOffer::leave),
        ))
        .child(small_button(
            "rule-edit",
            Look::Outlined,
            "Edit\u{2026}",
            key("E"),
            &state.edit_focus,
            press(view, RuleOffer::edit),
        ))
        .child(small_button(
            "rule-make",
            Look::Raised,
            "Make the rule",
            key("M"),
            &state.make_focus,
            press(view, RuleOffer::make),
        ))
}

pub(super) fn earlier_rows(count: usize) -> String {
    let noun = if count == 1 { "row" } else { "rows" };
    format!("{} earlier {noun}", money::group(&count.to_string()))
}

fn others(others: usize, matches: RuleMatches) -> Option<SharedString> {
    if others == 0 {
        return None;
    }
    let rows = earlier_rows(others);
    let said = match matches.to_set {
        all if all == others && others == 1 => format!("{rows} matches."),
        all if all == others => format!("{rows} match."),
        0 => format!("Sets none of {rows}."),
        some => format!("Sets {} of {rows}.", money::group(&some.to_string())),
    };
    Some(said.into())
}

pub(super) fn press(
    view: &Entity<RuleOffer>,
    act: fn(&mut RuleOffer, &mut Window, &mut Context<RuleOffer>),
) -> button::Handler {
    let view = view.clone();
    Rc::new(move |window, cx| view.update(cx, |offer, cx| act(offer, window, cx)))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Look {
    Bare,
    Outlined,
    Raised,
}

pub(super) fn small_button(
    id: &'static str,
    look: Look,
    label: &'static str,
    key: Option<&'static str>,
    focus: &FocusHandle,
    press: button::Handler,
) -> Stateful<Div> {
    let on_key = press.clone();
    let colour = match look {
        Look::Bare => theme::COLOR_MUTED,
        Look::Outlined => theme::COLOR_INK_2,
        Look::Raised => theme::COLOR_INK,
    };
    let edge = || ring(theme::COLOR_HAIRLINE_STRONG, 1., true);
    let shadow = match look {
        Look::Bare => Vec::new(),
        Look::Outlined => vec![edge()],
        Look::Raised => vec![top_highlight(), edge()],
    };
    div()
        .id(id)
        .key_context(button::KEY_CONTEXT)
        .track_focus(focus::control(focus, false))
        .h(BUTTON)
        .flex_none()
        .flex()
        .items_center()
        .gap(theme::SPACING_1_5)
        .px(theme::SPACING_2)
        .rounded(theme::RADIUS_SM)
        .cursor_pointer()
        .text_size(theme::TEXT_META)
        .whitespace_nowrap()
        .text_color(colour)
        .shadow(shadow)
        .when(look == Look::Raised, |button| {
            button
                .bg(theme::COLOR_SURFACE)
                .font_weight(theme::FONT_WEIGHT_MEDIUM)
        })
        .hover(|style| style.bg(theme::COLOR_WELL))
        .focus_visible(|style| style.shadow(vec![focus_ring()]))
        .on_click(move |event: &ClickEvent, window, cx| {
            if event.click_count() < 2 {
                press(window, cx);
            }
        })
        .on_action(move |_: &button::Press, window, cx| on_key(window, cx))
        .child(label)
        .children(key.map(|key| {
            div()
                .font_weight(theme::FONT_WEIGHT_REGULAR)
                .text_color(theme::COLOR_FAINT)
                .child(key)
        }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_strip_promises_only_the_rows_the_rule_would_set() {
        let said = |count, to_set| {
            let matches = RuleMatches {
                matching: count + 1,
                to_set,
            };
            others(count, matches).map(|said| said.to_string())
        };
        assert_eq!(said(7, 7).unwrap(), "7 earlier rows match.");
        assert_eq!(said(1, 1).unwrap(), "1 earlier row matches.");
        assert_eq!(said(1_200, 2).unwrap(), "Sets 2 of 1,200 earlier rows.");
        assert_eq!(said(3, 0).unwrap(), "Sets none of 3 earlier rows.");
        assert_eq!(said(0, 0), None);
    }
}
