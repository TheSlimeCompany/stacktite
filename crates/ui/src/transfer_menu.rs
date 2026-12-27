use gpui::{
    App, Context, Div, ElementId, EventEmitter, FocusHandle, Focusable, IntoElement, KeyBinding,
    MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, Point, ScrollHandle, SharedString,
    Stateful, Subscription, Window, actions, div, prelude::*, px,
};
use stacktite_ledger::AccountId;

use crate::focus;
use crate::icon::Icon;
use crate::input::TextInput;
use crate::popover::{self, FieldSize, Placement};
use crate::theme;

pub const KEY_CONTEXT: &str = "TransferMenu";

const LIST_HEIGHT: Pixels = px(225.);
const ICON: Pixels = px(12.);
const ENTER: &str = "\u{21b5}";

actions!(transfer_menu, [Previous, Next, Pick, Cancel,]);

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys(key_bindings());
}

fn key_bindings() -> [KeyBinding; 5] {
    let context = Some(KEY_CONTEXT);
    [
        KeyBinding::new("up", Previous, context),
        KeyBinding::new("down", Next, context),
        KeyBinding::new("enter", Pick, context),
        KeyBinding::new("space", Pick, context),
        KeyBinding::new("escape", Cancel, context),
    ]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    To,
    From,
    Either,
}

impl Direction {
    pub fn of(minor: i64) -> Self {
        match minor {
            ..0 => Direction::To,
            0 => Direction::Either,
            1.. => Direction::From,
        }
    }

    pub fn and(self, other: Self) -> Self {
        if self == other {
            self
        } else {
            Direction::Either
        }
    }
}

pub fn label(direction: Direction, account: Option<&str>) -> SharedString {
    let Some(account) = account else {
        return "Transfer".into();
    };
    match direction {
        Direction::To => format!("Transfer to {account}"),
        Direction::From => format!("Transfer from {account}"),
        Direction::Either => format!("Transfer with {account}"),
    }
    .into()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Marking {
    As(Option<AccountId>),
    Off,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offer {
    shown: SharedString,
    options: Vec<(Marking, SharedString)>,
    current: Option<usize>,
}

impl Offer {
    pub fn new(
        accounts: Option<&[(AccountId, SharedString)]>,
        direction: Direction,
        can_take_off: bool,
        current: Option<Marking>,
    ) -> Self {
        let marks = accounts.into_iter().flat_map(|accounts| {
            let named = accounts
                .iter()
                .map(|(id, name)| (Marking::As(Some(*id)), label(direction, Some(name))));
            std::iter::once((Marking::As(None), label(direction, None))).chain(named)
        });
        let off = can_take_off.then(|| (Marking::Off, "Not a transfer".into()));
        let options: Vec<_> = marks.chain(off).collect();
        let current =
            current.and_then(|current| options.iter().position(|(marking, _)| *marking == current));
        let shown = current
            .and_then(|current| options.get(current))
            .map_or_else(|| label(direction, None), |(_, text)| text.clone());
        Offer {
            shown,
            options,
            current,
        }
    }

    pub fn shown_as(mut self, text: SharedString) -> Self {
        self.shown = text;
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransferMenuEvent {
    Chosen(Marking),
    Cancelled,
}

pub struct TransferMenu {
    focus: FocusHandle,
    size: FieldSize,
    offer: Offer,
    highlighted: usize,
    pointer: Point<Pixels>,
    scroll: ScrollHandle,
    placement: Placement,
    done: bool,
    _blur: Subscription,
}

impl EventEmitter<TransferMenuEvent> for TransferMenu {}

impl Focusable for TransferMenu {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl TransferMenu {
    pub fn new(size: FieldSize, offer: Offer, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        let blur = cx.on_blur(&focus, window, |menu: &mut Self, window, cx| {
            if !menu.focus.is_focused(window) {
                menu.finish(TransferMenuEvent::Cancelled, cx);
            }
        });
        window.focus(&focus, cx);
        let highlighted = offer.current.unwrap_or(0);
        let scroll = ScrollHandle::new();
        scroll.scroll_to_item(highlighted);
        TransferMenu {
            focus,
            size,
            offer,
            highlighted,
            pointer: window.mouse_position(),
            scroll,
            placement: Placement::default(),
            done: false,
            _blur: blur,
        }
    }

    fn finish(&mut self, event: TransferMenuEvent, cx: &mut Context<Self>) {
        if !std::mem::replace(&mut self.done, true) {
            cx.emit(event);
        }
    }

    fn pick(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some((marking, _)) = self.offer.options.get(index) {
            self.finish(TransferMenuEvent::Chosen(*marking), cx);
        }
    }

    fn step(&mut self, forward: bool, cx: &mut Context<Self>) {
        let next = focus::cycle(Some(self.highlighted), self.offer.options.len(), forward);
        self.highlight(next, cx);
        self.scroll.scroll_to_item(next);
    }

    fn highlight(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.highlighted != index {
            self.highlighted = index;
            cx.notify();
        }
    }

    fn point_at(&mut self, index: usize, pointer: Point<Pixels>, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.pointer, pointer) != pointer {
            self.highlight(index, cx);
        }
    }

    fn pressed_outside(&mut self, event: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let on_field = |field: gpui::Bounds<Pixels>| field.contains(&event.position);
        if !self.placement.field().is_some_and(on_field) {
            self.finish(TransferMenuEvent::Cancelled, cx);
        }
    }

    fn render_option(
        &self,
        index: usize,
        marking: Marking,
        text: &SharedString,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let active = index == self.highlighted;
        let icon = match marking {
            Marking::As(_) => Icon::Transfer,
            Marking::Off => Icon::Close,
        };
        let colour = if active {
            theme::COLOR_INK
        } else {
            theme::COLOR_INK_2
        };
        popover::option(ElementId::from(("transfer-option", index)), active)
            .on_mouse_move(cx.listener(move |menu, event: &MouseMoveEvent, _, cx| {
                menu.point_at(index, event.position, cx);
            }))
            .on_click(cx.listener(move |menu, _, _, cx| menu.pick(index, cx)))
            .child(icon.render(ICON, theme::COLOR_MUTED))
            .child(popover::label(colour).child(text.clone()))
            .when(active, |option| {
                option.child(popover::detail().child(ENTER))
            })
    }

    fn render_popover(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let (marks, off): (Vec<_>, Vec<_>) = self
            .offer
            .options
            .iter()
            .enumerate()
            .partition(|(_, (marking, _))| *marking != Marking::Off);
        let list = (!marks.is_empty()).then(|| {
            div()
                .id("transfer-options")
                .flex()
                .flex_col()
                .max_h(LIST_HEIGHT)
                .overflow_y_scroll()
                .track_scroll(&self.scroll)
                .children(
                    marks
                        .iter()
                        .map(|(index, (marking, text))| {
                            self.render_option(*index, *marking, text, cx)
                        })
                        .collect::<Vec<_>>(),
                )
        });
        let separated = list.is_some() && !off.is_empty();
        let off: Vec<_> = off
            .iter()
            .map(|(index, (marking, text))| self.render_option(*index, *marking, text, cx))
            .collect();
        popover::panel("transfer-popover")
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .on_mouse_down_out(cx.listener(Self::pressed_outside))
            .children(list)
            .children(separated.then(popover::separator))
            .children(off)
            .child(
                popover::hint(["\u{21b5} choose", "esc"])
                    .mt(theme::SPACING_1)
                    .flex_none(),
            )
    }
}

impl Render for TransferMenu {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus)
            .relative()
            .w_full()
            .h(self.size.height())
            .flex()
            .items_center()
            .gap(theme::SPACING_2)
            .px(self.size.padding())
            .rounded(self.size.radius())
            .bg(theme::COLOR_GROUND)
            .shadow(TextInput::edge(true, false))
            .on_action(cx.listener(|menu, _: &Previous, _, cx| menu.step(false, cx)))
            .on_action(cx.listener(|menu, _: &Next, _, cx| menu.step(true, cx)))
            .on_action(cx.listener(|menu, _: &Pick, _, cx| menu.pick(menu.highlighted, cx)))
            .on_action(cx.listener(|menu, _: &Cancel, _, cx| {
                menu.finish(TransferMenuEvent::Cancelled, cx);
            }))
            .child(self.placement.follow_field(cx))
            .child(Icon::Transfer.render(theme::SPACING_2_5, theme::COLOR_MUTED))
            .child(popover::label(theme::COLOR_INK).child(self.offer.shown.clone()))
            .child(
                self.placement
                    .beside_field(self.size, self.render_popover(cx)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_label_says_which_way_the_money_went() {
        assert_eq!(
            label(Direction::of(-1), Some("Savings")),
            "Transfer to Savings"
        );
        assert_eq!(
            label(Direction::of(1), Some("Current")),
            "Transfer from Current"
        );
        assert_eq!(
            label(Direction::of(0), Some("Savings")),
            "Transfer with Savings"
        );
        assert_eq!(label(Direction::of(-1), None), "Transfer");
    }

    #[test]
    fn rows_that_went_both_ways_share_the_neutral_wording() {
        assert_eq!(Direction::To.and(Direction::To), Direction::To);
        assert_eq!(Direction::To.and(Direction::From), Direction::Either);
    }

    fn texts(offer: &Offer) -> Vec<&str> {
        offer.options.iter().map(|(_, text)| &**text).collect()
    }

    #[test]
    fn an_offer_lists_the_mark_alone_first_and_taking_it_off_last() {
        let ledger = stacktite_ledger::Ledger::open_in_memory().unwrap();
        let gbp = stacktite_core::Currency::new("GBP").unwrap();
        let kind = stacktite_core::AccountKind::Savings;
        let account = stacktite_core::Account::new("Savings", kind, gbp, None).unwrap();
        let savings = ledger.create_account(&account).unwrap();
        let accounts = [(savings, "Savings".into())];

        let unmarked = Offer::new(Some(&accounts), Direction::To, false, None);
        assert_eq!(texts(&unmarked), ["Transfer", "Transfer to Savings"]);
        assert_eq!(unmarked.current, None);

        let current = Some(Marking::As(Some(savings)));
        let marked = Offer::new(Some(&accounts), Direction::To, true, current);
        assert_eq!(
            texts(&marked),
            ["Transfer", "Transfer to Savings", "Not a transfer"]
        );
        assert_eq!(marked.current, Some(1));
    }

    #[test]
    fn a_transfer_with_both_its_sides_offers_only_to_take_the_mark_off() {
        let offer = Offer::new(None, Direction::To, true, None);
        assert_eq!(texts(&offer), ["Not a transfer"]);
    }

    #[test]
    fn every_key_binding_parses() {
        assert_eq!(key_bindings().len(), 5);
    }
}
