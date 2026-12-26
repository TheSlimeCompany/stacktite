mod choices;
mod matching;

use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    Anchor, AnchoredPositionMode, App, Bounds, Context, Div, ElementId, Entity, EntityInputHandler,
    EventEmitter, FocusHandle, Focusable, HighlightStyle, IntoElement, KeyBinding, MouseButton,
    MouseDownEvent, MouseMoveEvent, Pixels, Point, Rgba, ScrollStrategy, SharedString, Stateful,
    StyledText, Subscription, Task, UniformListScrollHandle, Window, actions, anchored, canvas,
    deferred, div, point, prelude::*, px, size, uniform_list,
};
use stacktite_core::{CategoryError, CategoryName};
use stacktite_ledger::CategoryId;

use crate::focus;
use crate::icon::Icon;
use crate::input::{TextInput, TextInputEvent};
use crate::popover;
use crate::theme;
pub use choices::Choice;
use choices::{Choices, Match, Naming, Picked, Row};

pub const KEY_CONTEXT: &str = "CategoryField";
pub const OPEN_KEY_CONTEXT: &str = "CategoryCombobox";

const GAP: Pixels = theme::SPACING_1;
const LIST_HEIGHT: Pixels = px(225.);
const BESIDE_THE_LIST: Pixels = px(115.);
const ICON: Pixels = px(12.);
const ENTER: &str = "\u{21b5}";
const COMPOSITION_KEY: Duration = Duration::from_millis(40);

actions!(
    category_combobox,
    [OpenList, Previous, Next, SkipRow, Cancel,]
);

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys(key_bindings());
}

fn key_bindings() -> Vec<KeyBinding> {
    let closed = Some(KEY_CONTEXT);
    let open = Some(OPEN_KEY_CONTEXT);
    vec![
        KeyBinding::new("enter", OpenList, closed),
        KeyBinding::new("space", OpenList, closed),
        KeyBinding::new("down", OpenList, closed),
        KeyBinding::new("up", Previous, open),
        KeyBinding::new("down", Next, open),
        KeyBinding::new("tab", SkipRow, open),
        KeyBinding::new("escape", Cancel, open),
    ]
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CategoryComboboxEvent<Id> {
    Chosen(Id),
    New(CategoryName),
    Transfer,
    NextUncategorised,
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldSize {
    LedgerCell,
    ReviewField,
}

impl FieldSize {
    fn height(self) -> Pixels {
        match self {
            FieldSize::LedgerCell => theme::SPACING_CELL_EDITOR,
            FieldSize::ReviewField => theme::SPACING_CONTROL,
        }
    }

    fn padding(self) -> Pixels {
        match self {
            FieldSize::LedgerCell => theme::SPACING_2,
            FieldSize::ReviewField => theme::SPACING_2_5,
        }
    }

    fn radius(self) -> Pixels {
        match self {
            FieldSize::LedgerCell => theme::RADIUS_SM,
            FieldSize::ReviewField => theme::RADIUS_MD,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Side {
    Below,
    Above,
}

enum Composition {
    None,
    Marked,
    JustEnded { _forget: Task<()> },
}

struct Open<Id> {
    choices: Choices<Id>,
    scroll: UniformListScrollHandle,
    popover: Rc<Cell<Option<Bounds<Pixels>>>>,
    pointer: Point<Pixels>,
    composition: Composition,
}

enum Phase<Id> {
    Closed,
    Open(Open<Id>),
}

pub struct CategoryCombobox<Id = CategoryId> {
    focus: FocusHandle,
    input: Entity<TextInput>,
    size: FieldSize,
    choices: Rc<[Choice<Id>]>,
    current: Option<Id>,
    field: Rc<Cell<Option<Bounds<Pixels>>>>,
    phase: Phase<Id>,
    _subscriptions: [Subscription; 2],
}

impl<Id: 'static> EventEmitter<CategoryComboboxEvent<Id>> for CategoryCombobox<Id> {}

impl<Id: 'static> Focusable for CategoryCombobox<Id> {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match self.phase {
            Phase::Closed => self.focus.clone(),
            Phase::Open(_) => self.input.focus_handle(cx),
        }
    }
}

impl<Id: Copy + Eq + 'static> CategoryCombobox<Id> {
    pub fn new(
        size: FieldSize,
        choices: Vec<Choice<Id>>,
        current: Option<Id>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| {
            let input = TextInput::new(window, cx);
            match size {
                FieldSize::LedgerCell => input.cell(),
                FieldSize::ReviewField => input,
            }
        });
        let subscriptions = [
            cx.observe(&input, |combobox, _, cx| combobox.read_text(cx)),
            cx.subscribe_in(
                &input,
                window,
                |combobox, input, event, window, cx| match event {
                    TextInputEvent::Changed => {}
                    TextInputEvent::Submitted => combobox.assign(window, cx),
                    TextInputEvent::Blurred => {
                        if !input.focus_handle(cx).is_focused(window) {
                            combobox.finish(CategoryComboboxEvent::Cancelled, cx);
                        }
                    }
                },
            ),
        ];
        CategoryCombobox {
            focus: cx.focus_handle(),
            input,
            size,
            choices: choices.into(),
            current,
            field: Rc::default(),
            phase: Phase::Closed,
            _subscriptions: subscriptions,
        }
    }

    pub fn is_open(&self) -> bool {
        matches!(self.phase, Phase::Open(_))
    }

    pub fn current(&self) -> Option<Id> {
        self.current
    }

    pub fn set_current(&mut self, current: Option<Id>, cx: &mut Context<Self>) {
        if self.current != current {
            self.current = current;
            if let Phase::Open(open) = &mut self.phase {
                open.choices.set_current(current);
                self.name_current(cx);
            }
            cx.notify();
        }
    }

    pub fn set_choices(&mut self, choices: Vec<Choice<Id>>, cx: &mut Context<Self>) {
        if *self.choices == *choices {
            return;
        }
        self.choices = choices.into();
        if let Phase::Open(open) = &mut self.phase {
            open.choices.set_choices(self.choices.clone());
            self.name_current(cx);
        }
        cx.notify();
    }

    pub fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_open() {
            return;
        }
        let choices = Choices::open(self.choices.clone(), self.current);
        let scroll = UniformListScrollHandle::new();
        if let Some(index) = choices.highlighted_match() {
            scroll.scroll_to_item(index, ScrollStrategy::Center);
        }
        self.phase = Phase::Open(Open {
            choices,
            scroll,
            popover: Rc::default(),
            pointer: window.mouse_position(),
            composition: Composition::None,
        });
        self.name_current(cx);
        self.input.update(cx, |input, cx| {
            input.set_text("", window, cx);
            input.set_invalid(false, cx);
        });
        window.focus(&self.input.focus_handle(cx), cx);
        cx.notify();
    }

    fn name_current(&self, cx: &mut Context<Self>) {
        let name = self
            .current_choice()
            .map_or_else(|| SharedString::from("Category"), name_of);
        self.input
            .update(cx, |input, cx| input.set_placeholder(name, cx));
    }

    fn current_choice(&self) -> Option<&Choice<Id>> {
        let current = self.current?;
        self.choices.iter().find(|choice| choice.id == current)
    }

    fn finish(&mut self, event: CategoryComboboxEvent<Id>, cx: &mut Context<Self>) {
        if self.is_open() {
            self.phase = Phase::Closed;
            cx.emit(event);
            cx.notify();
        }
    }

    fn finish_here(
        &mut self,
        event: CategoryComboboxEvent<Id>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_open() {
            window.focus(&self.focus, cx);
            self.finish(event, cx);
        }
    }

    fn read_text(&mut self, cx: &mut Context<Self>) {
        let Phase::Open(open) = &mut self.phase else {
            return;
        };
        let (text, marked): (String, Option<Range<usize>>) = {
            let input = self.input.read(cx);
            (input.text().to_owned(), input.marked())
        };
        match (&open.composition, marked.is_some()) {
            (_, true) => open.composition = Composition::Marked,
            (Composition::Marked, false) => {
                open.composition = Composition::JustEnded {
                    _forget: cx.spawn(async move |combobox, cx| {
                        cx.background_executor().timer(COMPOSITION_KEY).await;
                        combobox
                            .update(cx, |combobox, _| combobox.forget_composition())
                            .ok();
                    }),
                }
            }
            _ => {}
        }
        if !open.choices.set_text(&text, marked) {
            return;
        }
        open.scroll.scroll_to_item_strict(
            open.choices.highlighted_match().unwrap_or(0),
            ScrollStrategy::Top,
        );
        let refused = matches!(open.choices.naming(), Naming::Refused(_));
        self.input.update(cx, |input, cx| {
            if input.is_invalid() != refused {
                input.set_invalid(refused, cx);
            }
        });
        cx.notify();
    }

    fn forget_composition(&mut self) {
        if let Phase::Open(open) = &mut self.phase
            && matches!(open.composition, Composition::JustEnded { .. })
        {
            open.composition = Composition::None;
        }
    }

    fn key_was_for_composing(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Phase::Open(open) = &mut self.phase else {
            return false;
        };
        match std::mem::replace(&mut open.composition, Composition::None) {
            Composition::None => false,
            Composition::JustEnded { .. } => true,
            Composition::Marked => {
                self.input
                    .update(cx, |input, cx| input.unmark_text(window, cx));
                true
            }
        }
    }

    fn assign(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.key_was_for_composing(window, cx) {
            return;
        }
        if let Phase::Open(open) = &self.phase
            && let Some(row) = open.choices.highlighted()
        {
            self.pick(row, window, cx);
        }
    }

    fn pick(&mut self, row: Row<Id>, window: &mut Window, cx: &mut Context<Self>) {
        let Phase::Open(open) = &self.phase else {
            return;
        };
        let event = match open.choices.picked(row) {
            Some(Picked::Category(id)) => CategoryComboboxEvent::Chosen(id),
            Some(Picked::New(name)) => CategoryComboboxEvent::New(name),
            Some(Picked::Transfer) => CategoryComboboxEvent::Transfer,
            None => return,
        };
        self.finish_here(event, window, cx);
    }

    fn step(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.key_was_for_composing(window, cx) {
            return;
        }
        if let Phase::Open(open) = &mut self.phase
            && open.choices.step(forward)
        {
            if let Some(index) = open.choices.highlighted_match() {
                open.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
            }
            cx.notify();
        }
    }

    fn leave(
        &mut self,
        event: CategoryComboboxEvent<Id>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.key_was_for_composing(window, cx) {
            self.finish_here(event, window, cx);
        }
    }

    fn point_at(&mut self, row: Row<Id>, pointer: Point<Pixels>, cx: &mut Context<Self>) {
        if let Phase::Open(open) = &mut self.phase
            && std::mem::replace(&mut open.pointer, pointer) != pointer
            && open.choices.highlight(row)
        {
            cx.notify();
        }
    }

    fn pressed_outside(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let on_field = |field: Bounds<Pixels>| field.contains(&event.position);
        if !self.field.get().is_some_and(on_field) {
            self.finish_here(CategoryComboboxEvent::Cancelled, window, cx);
        }
    }

    fn measure_field(&self) -> impl IntoElement {
        let field = self.field.clone();
        measure(move |bounds, _| field.set(Some(bounds)))
    }

    fn follow_field(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let field = self.field.clone();
        let combobox = cx.weak_entity();
        measure(move |bounds, cx| {
            if field.replace(Some(bounds)) != Some(bounds) {
                let combobox = combobox.clone();
                cx.defer(move |cx| {
                    combobox.update(cx, |_, cx| cx.notify()).ok();
                });
            }
        })
    }

    fn side(&self, open: &Open<Id>) -> Side {
        match (self.field.get(), open.popover.get()) {
            (Some(field), Some(popover)) if popover.top() < field.top() => Side::Above,
            _ => Side::Below,
        }
    }

    fn render_closed(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let current = self.current_choice();
        let (mark, name, colour) = match current {
            Some(choice) => (
                swatch(theme::swatch(choice.category.swatch)),
                name_of(choice),
                theme::COLOR_INK,
            ),
            None => (
                hollow_swatch(),
                SharedString::from("Uncategorised"),
                theme::COLOR_MUTED,
            ),
        };
        div()
            .id("category-field")
            .key_context(KEY_CONTEXT)
            .track_focus(focus::control(&self.focus, false))
            .h(self.size.height())
            .w_full()
            .flex()
            .items_center()
            .gap(theme::SPACING_2)
            .px(self.size.padding())
            .rounded(self.size.radius())
            .shadow(TextInput::edge(false, false))
            .cursor_pointer()
            .focus_visible(|style| {
                style
                    .bg(theme::COLOR_GROUND)
                    .shadow(TextInput::edge(true, false))
            })
            .on_action(cx.listener(|combobox, _: &OpenList, window, cx| combobox.open(window, cx)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|combobox, _, window, cx| {
                    combobox.open(window, cx);
                    window.prevent_default();
                    cx.stop_propagation();
                }),
            )
            .relative()
            .child(self.measure_field())
            .child(mark)
            .child(popover::label(colour).child(name))
    }

    fn render_open(&self, open: &Open<Id>, window: &Window, cx: &mut Context<Self>) -> Div {
        let (corner, anchor, gap) = match self.side(open) {
            Side::Below => (Anchor::BottomLeft, Anchor::TopLeft, GAP),
            Side::Above => (Anchor::TopLeft, Anchor::BottomLeft, -GAP),
        };
        let target = Bounds::new(Point::default(), size(px(0.), self.size.height()));
        div()
            .key_context(OPEN_KEY_CONTEXT)
            .relative()
            .w_full()
            .on_action(cx.listener(|combobox, _: &Previous, window, cx| {
                combobox.step(false, window, cx);
            }))
            .on_action(cx.listener(|combobox, _: &Next, window, cx| {
                combobox.step(true, window, cx);
            }))
            .on_action(cx.listener(|combobox, _: &SkipRow, window, cx| {
                combobox.leave(CategoryComboboxEvent::NextUncategorised, window, cx);
            }))
            .on_action(cx.listener(|combobox, _: &Cancel, window, cx| {
                combobox.leave(CategoryComboboxEvent::Cancelled, window, cx);
            }))
            .child(self.follow_field(cx))
            .child(self.input.clone())
            .child(
                div().absolute().top_0().left_0().size_0().child(deferred(
                    anchored()
                        .position_mode(AnchoredPositionMode::Local)
                        .anchor(anchor)
                        .attach(target, corner)
                        .offset(point(px(0.), gap))
                        .snap_to_window_with_margin(theme::SPACING_2)
                        .child(self.render_popover(open, window, cx)),
                )),
            )
    }

    fn render_popover(
        &self,
        open: &Open<Id>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let popover = open.popover.clone();
        let count = open.choices.matches().len();
        let height = list_height(count, room(self.field.get(), window.viewport_size().height));
        let scrolls = height < theme::SPACING_CONTROL * count as f32;
        let list = (count > 0).then(|| {
            uniform_list(
                "category-options",
                count,
                cx.processor(|combobox, range: Range<usize>, _window, cx| {
                    combobox.render_matches(range, cx)
                }),
            )
            .track_scroll(&open.scroll)
            .flex_none()
            .h(height)
        });
        let new = match open.choices.naming() {
            Naming::Offered(name) => Some(self.render_new(name, open, cx).into_any_element()),
            Naming::Refused(refused) => Some(render_refusal(refused).into_any_element()),
            Naming::NotOffered if self.choices.is_empty() => {
                Some(render_no_categories().into_any_element())
            }
            Naming::NotOffered => None,
        };
        let on_transfer = open.choices.highlighted() == Some(Row::Transfer);
        let transfer = self
            .render_option("category-transfer", Row::Transfer, on_transfer, cx)
            .child(Icon::Transfer.render(ICON, theme::COLOR_MUTED))
            .child(popover::label(label_colour(on_transfer)).child("Mark as a transfer\u{2026}"))
            .when(on_transfer, |option| {
                option.child(popover::detail().child(ENTER))
            });

        popover::panel("category-popover")
            .relative()
            .child(measure(move |bounds, _| popover.set(Some(bounds))))
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .on_mouse_down_out(cx.listener(Self::pressed_outside))
            .children(list)
            .children((scrolls && new.is_some()).then(separator))
            .children(new)
            .child(separator())
            .child(transfer)
            .child(
                popover::hint(["\u{21b5} assign", "\u{21e5} next uncategorised", "esc"])
                    .flex_none(),
            )
    }

    fn render_matches(&self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<Stateful<Div>> {
        let Phase::Open(open) = &self.phase else {
            return Vec::new();
        };
        range
            .filter_map(|index| Some((index, open.choices.matches().get(index)?)))
            .map(|(index, found)| self.render_match(index, found, &open.choices, cx))
            .collect()
    }

    fn render_match(
        &self,
        index: usize,
        found: &Match,
        choices: &Choices<Id>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let choice = choices.category(found);
        let row = Row::Category(choice.id);
        let active = choices.highlighted() == Some(row);
        let picked = (!found.picked.is_empty()).then(|| {
            (
                found.picked.clone(),
                HighlightStyle {
                    color: Some(theme::COLOR_INK.into()),
                    font_weight: Some(theme::FONT_WEIGHT_MEDIUM),
                    ..HighlightStyle::default()
                },
            )
        });
        self.render_option(("category-option", index), row, active, cx)
            .w_full()
            .child(swatch(theme::swatch(choice.category.swatch)))
            .child(
                popover::label(label_colour(active))
                    .child(StyledText::new(name_of(choice)).with_highlights(picked)),
            )
            .when(active, |option| {
                option.child(popover::detail().child(ENTER))
            })
    }

    fn render_new(
        &self,
        name: &CategoryName,
        open: &Open<Id>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let active = open.choices.highlighted() == Some(Row::New);
        let label = SharedString::from(format!("New category \u{201c}{name}\u{201d}\u{2026}"));
        self.render_option("category-new", Row::New, active, cx)
            .child(Icon::Plus.render(ICON, theme::COLOR_MUTED))
            .child(popover::label(label_colour(active)).child(label))
            .when(active, |option| {
                option.child(popover::detail().child(ENTER))
            })
    }

    fn render_option(
        &self,
        id: impl Into<ElementId>,
        row: Row<Id>,
        active: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        popover::option(id, active)
            .on_mouse_move(
                cx.listener(move |combobox, event: &MouseMoveEvent, _window, cx| {
                    combobox.point_at(row, event.position, cx);
                }),
            )
            .on_click(cx.listener(move |combobox, _, window, cx| combobox.pick(row, window, cx)))
    }
}

impl<Id: Copy + Eq + 'static> Render for CategoryCombobox<Id> {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        match &self.phase {
            Phase::Closed => self.render_closed(cx).into_any_element(),
            Phase::Open(open) => self.render_open(open, window, cx).into_any_element(),
        }
    }
}

fn name_of<Id>(choice: &Choice<Id>) -> SharedString {
    choice.category.name.as_str().to_owned().into()
}

fn label_colour(active: bool) -> Rgba {
    if active {
        theme::COLOR_INK
    } else {
        theme::COLOR_INK_2
    }
}

fn room(field: Option<Bounds<Pixels>>, window: Pixels) -> Pixels {
    let beside = field.map_or(window, |field| {
        field.top().max(window - field.bottom()) - GAP
    });
    beside - theme::SPACING_2
}

fn list_height(count: usize, room: Pixels) -> Pixels {
    let whole = theme::SPACING_CONTROL * count as f32;
    whole
        .min(LIST_HEIGHT)
        .min((room - BESIDE_THE_LIST).max(theme::SPACING_CONTROL))
}

fn measure(report: impl Fn(Bounds<Pixels>, &mut App) + 'static) -> impl IntoElement {
    canvas(
        move |bounds, _window, cx| report(bounds, cx),
        |_bounds, (), _window, _cx| {},
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

fn mark() -> Div {
    div()
        .flex_none()
        .size(theme::SPACING_SWATCH)
        .rounded(theme::RADIUS_SWATCH)
}

fn swatch(colour: Rgba) -> Div {
    mark().bg(colour)
}

fn hollow_swatch() -> Div {
    mark().border(px(1.5)).border_color(theme::COLOR_ATTENTION)
}

fn separator() -> Div {
    div()
        .flex_none()
        .h(px(1.))
        .my(theme::SPACING_1)
        .bg(theme::COLOR_HAIRLINE)
}

fn render_no_categories() -> Div {
    div()
        .flex_none()
        .h(theme::SPACING_CONTROL)
        .flex()
        .items_center()
        .px(theme::SPACING_2)
        .child(popover::label(theme::COLOR_FAINT).child("No categories yet. Type a name."))
}

fn refusal(error: &CategoryError) -> SharedString {
    match error {
        CategoryError::HiddenCharacter(hidden) => format!(
            "This name has a hidden character, U+{:04X}. Delete it to add the category.",
            u32::from(*hidden)
        )
        .into(),
        CategoryError::EmptyName => "A category needs a name.".into(),
    }
}

fn render_refusal(error: &CategoryError) -> Div {
    div()
        .flex_none()
        .flex()
        .gap(theme::SPACING_1_5)
        .px(theme::SPACING_2)
        .py(theme::SPACING_1_5)
        .text_size(theme::TEXT_META)
        .line_height(theme::LEADING_LABEL)
        .text_color(theme::COLOR_BROKEN)
        .child(
            div()
                .flex_none()
                .pt(theme::SPACING_0_5)
                .child(Icon::Error.render(ICON, theme::COLOR_BROKEN)),
        )
        .child(div().flex_1().min_w_0().child(refusal(error)))
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use std::cell::RefCell;

    use gpui::{AnyWindowHandle, AsyncApp, Keystroke, PlatformInput, WindowOptions};
    use stacktite_core::{Category, Swatch};

    use super::*;

    type Event = CategoryComboboxEvent<u32>;

    const NAMES: [&str; 5] = ["Bills", "Eating out", "Groceries", "Treats", "Work eats"];
    const LONG: [&str; 20] = [
        "Alpha", "Bravo", "Charlie", "Delta", "Echo", "Foxtrot", "Golf", "Hotel", "India",
        "Juliett", "Kilo", "Lima", "Mike", "November", "Oscar", "Papa", "Quebec", "Romeo",
        "Sierra", "Tango",
    ];

    struct Stage {
        combobox: Entity<CategoryCombobox<u32>>,
        top: Pixels,
        left: Pixels,
        _events: Subscription,
        _notices: Subscription,
    }

    impl Render for Stage {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().relative().child(
                div()
                    .absolute()
                    .top(self.top)
                    .left(self.left)
                    .w(px(200.))
                    .child(self.combobox.clone()),
            )
        }
    }

    struct Shown {
        stage: Entity<Stage>,
        combobox: Entity<CategoryCombobox<u32>>,
        window: AnyWindowHandle,
        events: Rc<RefCell<Vec<Event>>>,
        notices: Rc<Cell<usize>>,
    }

    fn named(names: &[&str]) -> Vec<Choice<u32>> {
        (0..)
            .zip(names)
            .map(|(id, name)| Choice {
                id,
                category: Category {
                    name: CategoryName::new(name).unwrap(),
                    swatch: Swatch::new(1).unwrap(),
                },
            })
            .collect()
    }

    impl Shown {
        fn with<R>(
            &self,
            cx: &mut AsyncApp,
            change: impl FnOnce(
                &mut CategoryCombobox<u32>,
                &mut Window,
                &mut Context<CategoryCombobox<u32>>,
            ) -> R,
        ) -> R {
            let combobox = self.combobox.clone();
            let result = self
                .window
                .update(cx, |_, window, cx| {
                    combobox.update(cx, |combobox, cx| change(combobox, window, cx))
                })
                .unwrap();
            self.draw(cx);
            result
        }

        fn draw(&self, cx: &mut AsyncApp) {
            self.draw_once(cx);
            self.draw_once(cx);
        }

        fn draw_once(&self, cx: &mut AsyncApp) {
            self.window
                .update(cx, |_, window, cx| window.draw(cx).clear(cx))
                .unwrap();
        }

        fn press(&self, keys: &'static str, cx: &mut AsyncApp) {
            for key in keys.split(' ') {
                let keystroke = Keystroke::parse(key).unwrap();
                self.window
                    .update(cx, |_, window, cx| window.dispatch_keystroke(keystroke, cx))
                    .unwrap();
                self.draw(cx);
            }
        }

        fn mouse(&self, input: PlatformInput, cx: &mut AsyncApp) {
            self.window
                .update(cx, |_, window, cx| {
                    window.dispatch_event(input, cx);
                })
                .unwrap();
            self.draw(cx);
        }

        fn point_at(&self, position: Point<Pixels>, cx: &mut AsyncApp) {
            let moved = MouseMoveEvent {
                position,
                ..MouseMoveEvent::default()
            };
            self.mouse(PlatformInput::MouseMove(moved), cx);
        }

        fn click(&self, position: Point<Pixels>, cx: &mut AsyncApp) {
            self.point_at(position, cx);
            let pressed = MouseDownEvent {
                position,
                click_count: 1,
                ..MouseDownEvent::default()
            };
            self.mouse(PlatformInput::MouseDown(pressed), cx);
            let released = gpui::MouseUpEvent {
                position,
                click_count: 1,
                ..gpui::MouseUpEvent::default()
            };
            self.mouse(PlatformInput::MouseUp(released), cx);
        }

        fn compose(&self, text: &str, cx: &mut AsyncApp) {
            self.with_input(cx, |input, window, cx| {
                input.replace_and_mark_text_in_range(None, text, None, window, cx);
            });
        }

        fn commit(&self, text: &str, cx: &mut AsyncApp) {
            self.with_input(cx, |input, window, cx| {
                input.replace_text_in_range(None, text, window, cx);
            });
        }

        fn with_input(
            &self,
            cx: &mut AsyncApp,
            change: impl FnOnce(&mut TextInput, &mut Window, &mut Context<TextInput>),
        ) {
            let input = self
                .combobox
                .read_with(cx, |combobox, _| combobox.input.clone());
            self.window
                .update(cx, |_, window, cx| {
                    input.update(cx, |input, cx| change(input, window, cx));
                })
                .unwrap();
            self.draw(cx);
        }

        fn text(&self, cx: &mut AsyncApp) -> String {
            self.combobox
                .read_with(cx, |combobox, cx| combobox.input.read(cx).text().to_owned())
        }

        fn events(&self) -> Vec<Event> {
            self.events.take()
        }

        fn is_open(&self, cx: &mut AsyncApp) -> bool {
            self.combobox
                .read_with(cx, |combobox, _| combobox.is_open())
        }

        fn highlighted(&self, cx: &mut AsyncApp) -> Option<Row<u32>> {
            self.combobox
                .read_with(cx, |combobox, _| match &combobox.phase {
                    Phase::Open(open) => open.choices.highlighted(),
                    Phase::Closed => None,
                })
        }

        fn bounds(&self, cx: &mut AsyncApp) -> (Bounds<Pixels>, Bounds<Pixels>) {
            self.combobox
                .read_with(cx, |combobox, _| match &combobox.phase {
                    Phase::Open(open) => {
                        (combobox.field.get().unwrap(), open.popover.get().unwrap())
                    }
                    Phase::Closed => panic!("the list is closed"),
                })
        }

        fn row(&self, index: usize, cx: &mut AsyncApp) -> Point<Pixels> {
            let (_, popover) = self.bounds(cx);
            popover.origin + point(px(40.), px(19.) + px(30.) * index as f32)
        }

        fn move_to(&self, left: Pixels, top: Pixels, cx: &mut AsyncApp) {
            self.place_at(left, top, cx);
            self.draw(cx);
        }

        fn place_at(&self, left: Pixels, top: Pixels, cx: &mut AsyncApp) {
            self.stage.update(cx, |stage, cx| {
                stage.left = left;
                stage.top = top;
                cx.notify();
            });
        }

        fn highlight_in_view(&self, cx: &mut AsyncApp) -> bool {
            self.combobox
                .read_with(cx, |combobox, _| match &combobox.phase {
                    Phase::Open(open) => {
                        let index = open.choices.highlighted_match().unwrap();
                        let list = open.scroll.0.borrow().base_handle.clone();
                        let top = theme::SPACING_CONTROL * index as f32 + list.offset().y;
                        top >= px(0.) && top + theme::SPACING_CONTROL <= list.bounds().size.height
                    }
                    Phase::Closed => panic!("the list is closed"),
                })
        }

        async fn wait(&self, millis: u64, cx: &mut AsyncApp) {
            cx.background_executor()
                .timer(Duration::from_millis(millis))
                .await;
        }
    }

    fn shown(
        names: &'static [&'static str],
        current: Option<u32>,
        test: impl AsyncFnOnce(Shown, &mut AsyncApp) + 'static,
    ) {
        gpui_platform::headless().run(move |cx| {
            crate::bind_all_keys(cx);
            cx.spawn(async move |cx| {
                let events = Rc::new(RefCell::new(Vec::new()));
                let notices = Rc::new(Cell::new(0));
                let (heard, noticed) = (events.clone(), notices.clone());
                let opening = cx.update(|cx| {
                    cx.open_window(WindowOptions::default(), move |window, cx| {
                        cx.new(|cx| {
                            let combobox = cx.new(|cx| {
                                let choices = named(names);
                                let size = FieldSize::LedgerCell;
                                CategoryCombobox::new(size, choices, current, window, cx)
                            });
                            let events = cx.subscribe(&combobox, move |_, _, event: &Event, _| {
                                heard.borrow_mut().push(event.clone());
                            });
                            let notices = cx.observe(&combobox, move |_, _, _| {
                                noticed.set(noticed.get() + 1);
                            });
                            Stage {
                                combobox,
                                top: px(40.),
                                left: px(40.),
                                _events: events,
                                _notices: notices,
                            }
                        })
                    })
                });
                let window = opening.await.unwrap();
                let stage = window.entity(cx).unwrap();
                let shown = Shown {
                    combobox: stage.read_with(cx, |stage, _| stage.combobox.clone()),
                    stage,
                    window: window.into(),
                    events,
                    notices,
                };
                shown.draw(cx);
                shown.with(cx, |combobox, window, cx| combobox.open(window, cx));
                test(shown, cx).await;
                cx.update(|cx| cx.quit());
            })
            .detach();
        });
    }

    #[test]
    fn typing_and_enter_report_the_highlighted_category() {
        shown(&NAMES, None, async |shown, cx| {
            shown.press("e a t down enter", cx);
            assert_eq!(shown.events(), [CategoryComboboxEvent::Chosen(4)]);
            assert!(!shown.is_open(cx));
        });
    }

    #[test]
    fn enter_with_nothing_typed_or_highlighted_reports_nothing() {
        shown(&NAMES, None, async |shown, cx| {
            shown.press("enter", cx);
            assert_eq!(shown.events(), []);
            assert!(shown.is_open(cx));
        });
    }

    #[test]
    fn a_new_name_and_a_transfer_can_be_reported_from_the_keyboard() {
        shown(&NAMES, None, async |shown, cx| {
            shown.press("p e t s enter", cx);
            let pets = CategoryName::new("pets").unwrap();
            assert_eq!(shown.events(), [CategoryComboboxEvent::New(pets)]);

            shown.press("enter up enter", cx);
            assert_eq!(shown.events(), [CategoryComboboxEvent::Transfer]);
        });
    }

    #[test]
    fn tab_moves_on_without_assigning_what_was_typed_or_highlighted() {
        shown(&NAMES, Some(0), async |shown, cx| {
            shown.press("e a t down tab", cx);
            assert_eq!(shown.events(), [CategoryComboboxEvent::NextUncategorised]);
            let current = shown.with(cx, |combobox, _, _| combobox.current());
            assert_eq!(current, Some(0));
        });
    }

    #[test]
    fn escape_cancels_and_enter_opens_the_field_again_empty() {
        shown(&NAMES, Some(2), async |shown, cx| {
            shown.press("e a t escape", cx);
            assert_eq!(shown.events(), [CategoryComboboxEvent::Cancelled]);
            shown.press("enter", cx);
            assert!(shown.is_open(cx));
            assert_eq!(shown.text(cx), "");
            assert_eq!(shown.highlighted(cx), Some(Row::Category(2)));
        });
    }

    #[test]
    fn enter_that_ends_a_composition_keeps_the_text_and_assigns_nothing() {
        shown(&["\u{d55c}\u{c2dd}"], None, async |shown, cx| {
            shown.compose("\u{d55c}", cx);
            shown.press("enter", cx);
            assert_eq!(shown.events(), []);
            assert_eq!(shown.text(cx), "\u{d55c}");

            shown.wait(100, cx).await;
            shown.press("enter", cx);
            assert_eq!(shown.events(), [CategoryComboboxEvent::Chosen(0)]);
        });
    }

    #[test]
    fn enter_that_arrives_with_the_composed_text_assigns_nothing() {
        shown(&["\u{d55c}\u{c2dd}"], None, async |shown, cx| {
            shown.compose("\u{d558}", cx);
            shown.commit("\u{d55c}", cx);
            shown.wait(1, cx).await;
            shown.press("enter", cx);
            assert_eq!(shown.events(), []);
            assert!(shown.is_open(cx));

            shown.wait(100, cx).await;
            shown.press("enter", cx);
            assert_eq!(shown.events(), [CategoryComboboxEvent::Chosen(0)]);
        });
    }

    #[test]
    fn the_end_of_a_composition_takes_one_key_and_no_more() {
        shown(&NAMES, None, async |shown, cx| {
            shown.compose("ea", cx);
            shown.commit("eat", cx);
            let before = shown.highlighted(cx);
            shown.press("down", cx);
            assert_eq!(shown.highlighted(cx), before);
            shown.press("down", cx);
            assert_ne!(shown.highlighted(cx), before);
        });
        shown(&NAMES, None, async |shown, cx| {
            shown.compose("eat", cx);
            let before = shown.highlighted(cx);
            shown.press("down", cx);
            assert_eq!(shown.highlighted(cx), before);
            shown.press("down", cx);
            assert_ne!(shown.highlighted(cx), before);
        });
    }

    #[test]
    fn a_composition_that_ended_a_while_ago_takes_no_key() {
        shown(&NAMES, None, async |shown, cx| {
            shown.compose("ea", cx);
            shown.commit("eat", cx);
            shown.wait(100, cx).await;
            shown.press("enter", cx);
            assert_eq!(shown.events(), [CategoryComboboxEvent::Chosen(1)]);
        });
    }

    #[test]
    fn keys_pressed_while_composing_neither_move_nor_leave() {
        for key in ["down", "tab", "escape"] {
            shown(&NAMES, None, async move |shown, cx| {
                shown.compose("eat", cx);
                let before = shown.highlighted(cx);
                shown.press(key, cx);
                assert_eq!(shown.highlighted(cx), before, "{key}");
                assert_eq!(shown.events(), [], "{key}");
                assert!(shown.is_open(cx), "{key}");
            });
        }
    }

    #[test]
    fn clicking_a_row_reports_it() {
        shown(&NAMES, None, async |shown, cx| {
            let third = shown.row(2, cx);
            shown.click(third, cx);
            assert_eq!(shown.events(), [CategoryComboboxEvent::Chosen(2)]);
        });
    }

    #[test]
    fn clicking_outside_cancels_once_but_clicking_the_text_does_not() {
        shown(&NAMES, Some(1), async |shown, cx| {
            shown.press("e a t", cx);
            let (field, _) = shown.bounds(cx);
            shown.click(field.center(), cx);
            assert_eq!(shown.events(), []);
            assert_eq!(shown.text(cx), "eat");

            shown.click(point(px(600.), px(600.)), cx);
            assert_eq!(shown.events(), [CategoryComboboxEvent::Cancelled]);
            assert!(!shown.is_open(cx));
        });
    }

    #[test]
    fn losing_focus_cancels_but_losing_only_the_window_does_not() {
        shown(&NAMES, None, async |shown, cx| {
            shown.press("e a t", cx);
            shown.with_input(cx, |_, _, cx| cx.emit(TextInputEvent::Blurred));
            assert_eq!(shown.events(), []);
            assert_eq!(shown.text(cx), "eat");

            shown.with_input(cx, |_, window, cx| {
                window.blur(cx);
                cx.emit(TextInputEvent::Blurred);
            });
            assert_eq!(shown.events(), [CategoryComboboxEvent::Cancelled]);
        });
    }

    #[test]
    fn a_pointer_that_has_not_moved_leaves_the_keyboard_highlight_alone() {
        shown(&NAMES, None, async |shown, cx| {
            let first = shown.row(0, cx);
            shown.point_at(first, cx);
            assert_eq!(shown.highlighted(cx), Some(Row::Category(0)));
            shown.press("down down", cx);
            shown.point_at(first, cx);
            assert_eq!(shown.highlighted(cx), Some(Row::Category(2)));
            shown.point_at(first + point(px(1.), px(0.)), cx);
            assert_eq!(shown.highlighted(cx), Some(Row::Category(0)));
        });
    }

    #[test]
    fn the_popover_sits_under_the_field_until_the_window_ends() {
        shown(&NAMES, None, async |shown, cx| {
            let window = shown
                .window
                .update(cx, |_, window, _| window.viewport_size())
                .unwrap();
            let (field, popover) = shown.bounds(cx);
            assert_eq!(popover.top(), field.bottom() + px(4.));
            assert_eq!(popover.left(), field.left());

            shown.press("escape", cx);
            shown.move_to(window.width - px(210.), window.height - px(40.), cx);
            shown.press("enter", cx);
            let (field, tall) = shown.bounds(cx);
            assert_eq!(tall.bottom(), field.top() - px(4.));
            assert!(tall.top() >= px(0.));
            assert!(tall.right() <= window.width);

            shown.press("t r e", cx);
            let (_, short) = shown.bounds(cx);
            assert!(short.size.height < tall.size.height);
            assert_eq!(short.bottom(), field.top() - px(4.));
        });
    }

    #[test]
    fn a_popover_that_went_above_stays_there_while_it_would_fit_below() {
        shown(&NAMES, None, async |shown, cx| {
            let height = shown
                .window
                .update(cx, |_, window, _| window.viewport_size().height)
                .unwrap();
            shown.press("escape", cx);
            shown.move_to(px(40.), height - px(200.), cx);
            shown.press("enter t r e", cx);
            let (field, popover) = shown.bounds(cx);
            assert!(field.bottom() + popover.size.height + px(4.) < height);
            assert_eq!(popover.bottom(), field.top() - px(4.));
        });
    }

    #[test]
    fn a_field_that_moves_while_open_draws_its_list_once_more_to_fit() {
        shown(&LONG, None, async |shown, cx| {
            let window = shown
                .window
                .update(cx, |_, window, _| window.viewport_size())
                .unwrap();
            let before = shown.notices.get();
            shown.place_at(px(40.), (window.height - px(26.)) / 2., cx);
            shown.draw_once(cx);
            assert_eq!(shown.notices.get(), before + 1);
            shown.draw_once(cx);
            let (field, popover) = shown.bounds(cx);
            assert!(popover.top() >= px(0.) && popover.bottom() <= window.height);
            assert!(popover.top() >= field.bottom() || popover.bottom() <= field.top());
            shown.draw(cx);
            assert_eq!(shown.notices.get(), before + 1);
        });
    }

    #[test]
    fn moving_through_a_long_list_keeps_the_highlight_in_view() {
        shown(&LONG, None, async |shown, cx| {
            for step in 0..LONG.len() {
                shown.press("down", cx);
                assert_eq!(shown.highlighted(cx), Some(Row::Category(step as u32)));
                assert!(shown.highlight_in_view(cx), "down to {step}");
            }
            for step in (0..LONG.len() - 1).rev() {
                shown.press("up", cx);
                assert!(shown.highlight_in_view(cx), "up to {step}");
            }
        });
    }

    #[test]
    fn a_list_that_changes_while_open_keeps_the_text_and_the_highlight() {
        shown(&NAMES, None, async |shown, cx| {
            shown.press("e a t down", cx);
            let highlighted = shown.highlighted(cx);
            let mut names = NAMES.to_vec();
            names.push("Eaten elsewhere");
            shown.with(cx, |combobox, _, cx| {
                combobox.set_choices(named(&names), cx);
            });
            assert_eq!(shown.text(cx), "eat");
            assert_eq!(shown.highlighted(cx), highlighted);
            assert_eq!(shown.events(), []);
        });
    }

    #[test]
    fn the_combobox_asks_for_no_drawing_when_nothing_about_it_changed() {
        shown(&NAMES, Some(1), async |shown, cx| {
            shown.press("e a t", cx);
            let first = shown.row(0, cx);
            shown.point_at(first, cx);
            let before = shown.notices.get();
            shown.point_at(first + point(px(3.), px(0.)), cx);
            shown.with(cx, |combobox, _, cx| {
                combobox.set_choices(named(&NAMES), cx);
                combobox.set_current(Some(1), cx);
            });
            shown.press("left", cx);
            for _ in 0..5 {
                shown.draw_once(cx);
            }
            assert_eq!(shown.notices.get(), before);
        });
    }

    #[test]
    fn a_long_list_stops_at_seven_and_a_half_rows_or_at_the_room_there_is() {
        assert_eq!(list_height(3, px(800.)), px(90.));
        assert_eq!(list_height(7, px(800.)), px(210.));
        assert_eq!(list_height(8, px(800.)), px(225.));
        assert_eq!(list_height(2000, px(800.)), px(225.));
        assert_eq!(list_height(2000, px(265.)), px(150.));
        assert_eq!(list_height(2000, px(60.)), px(30.));
    }

    #[test]
    fn the_room_is_the_larger_side_of_the_field() {
        let field = |top: f32| Some(Bounds::new(point(px(0.), px(top)), size(px(200.), px(26.))));
        assert_eq!(room(None, px(400.)), px(392.));
        assert_eq!(room(field(100.), px(400.)), px(400. - 126. - 12.));
        assert_eq!(room(field(300.), px(400.)), px(300. - 12.));
    }

    #[test]
    fn a_refused_name_says_which_character_to_delete() {
        assert_eq!(
            refusal(&CategoryError::HiddenCharacter('\u{200b}')),
            "This name has a hidden character, U+200B. Delete it to add the category."
        );
    }

    #[test]
    fn both_sizes_are_as_tall_as_the_input_they_open_into() {
        assert_eq!(FieldSize::LedgerCell.height(), px(26.));
        assert_eq!(FieldSize::ReviewField.height(), px(30.));
    }

    #[test]
    fn every_key_binding_parses() {
        assert_eq!(key_bindings().len(), 7);
    }
}
