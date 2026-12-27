use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, KeyBinding, MouseButton, Pixels,
    SharedString, Subscription, Window, actions, div, prelude::*, px,
};

use crate::button;
use crate::icon::Icon;
use crate::input::{TextInput, TextInputEvent};
use crate::theme;

pub const KEY_CONTEXT: &str = "SearchField";

const ICON: Pixels = px(14.);
const LEAST_WIDTH: Pixels = px(220.);
const GIVES_WAY_FIRST: f32 = 1_000.;

actions!(search_field, [Leave]);

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([KeyBinding::new("escape", Leave, Some(KEY_CONTEXT))]);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchFieldEvent {
    Changed,
    Submitted,
    Left,
}

pub struct SearchField {
    input: Entity<TextInput>,
    clear_focus: FocusHandle,
    matches: Option<SharedString>,
    _events: Subscription,
}

impl EventEmitter<SearchFieldEvent> for SearchField {}

impl Focusable for SearchField {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.input.focus_handle(cx)
    }
}

impl SearchField {
    pub fn new(
        placeholder: impl Into<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let placeholder = placeholder.into();
        let input = cx.new(|cx| {
            TextInput::new(window, cx)
                .with_placeholder(placeholder)
                .bare()
        });
        let events = cx.subscribe(&input, |_, _, event, cx| {
            match event {
                TextInputEvent::Changed => cx.emit(SearchFieldEvent::Changed),
                TextInputEvent::Submitted => cx.emit(SearchFieldEvent::Submitted),
                TextInputEvent::Blurred => {}
            }
            cx.notify();
        });
        SearchField {
            input,
            clear_focus: cx.focus_handle(),
            matches: None,
            _events: events,
        }
    }

    pub fn text<'a>(&self, cx: &'a App) -> &'a str {
        self.input.read(cx).text()
    }

    pub fn empty(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.text(cx).is_empty() {
            self.input
                .update(cx, |input, cx| input.set_text("", window, cx));
        }
    }

    pub fn set_matches(&mut self, matches: Option<SharedString>, cx: &mut Context<Self>) {
        if self.matches != matches {
            self.matches = matches;
            cx.notify();
        }
    }

    pub fn set_invalid(&mut self, invalid: bool, cx: &mut Context<Self>) {
        if self.input.read(cx).is_invalid() != invalid {
            self.input
                .update(cx, |input, cx| input.set_invalid(invalid, cx));
            cx.notify();
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.input.focus_handle(cx), cx);
    }

    fn clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.empty(window, cx);
        cx.emit(SearchFieldEvent::Left);
    }
}

impl Render for SearchField {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let input = self.input.read(cx);
        let (filled, invalid) = (!input.text().is_empty(), input.is_invalid());
        let focused = self.input.focus_handle(cx).is_focused(window);
        let note = |text: SharedString| {
            div()
                .flex_none()
                .text_size(theme::TEXT_META)
                .text_color(theme::COLOR_FAINT)
                .child(text)
        };
        let field = div()
            .key_context(KEY_CONTEXT)
            .occlude()
            .w(theme::CONTAINER_FIELD)
            .min_w(LEAST_WIDTH)
            .map(|mut field| {
                field.style().flex_shrink = Some(GIVES_WAY_FIRST);
                field
            })
            .h(theme::SPACING_CONTROL)
            .flex()
            .items_center()
            .gap(theme::SPACING_2)
            .px(theme::SPACING_2_5)
            .rounded(theme::RADIUS_MD)
            .bg(theme::COLOR_GROUND)
            .shadow(TextInput::edge(focused, invalid))
            .font_weight(theme::FONT_WEIGHT_REGULAR)
            .text_size(theme::TEXT_LABEL)
            .line_height(theme::LEADING_LABEL)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|field, _, window, cx| {
                    field.focus(window, cx);
                    window.prevent_default();
                }),
            )
            .on_action(cx.listener(|field, _: &Leave, window, cx| field.clear(window, cx)))
            .child(Icon::Search.render(ICON, theme::COLOR_FAINT))
            .child(div().flex_1().min_w_0().child(self.input.clone()));
        if focused {
            return field.child(note("esc".into()));
        }
        if !filled {
            return field.child(note("/".into()));
        }
        let this = cx.entity().downgrade();
        field
            .pr(theme::SPACING_1_5)
            .children(self.matches.clone().map(note))
            .child(button::clear(
                "search-clear",
                &self.clear_focus,
                move |window, cx| {
                    this.update(cx, |field, cx| field.clear(window, cx)).ok();
                },
            ))
    }
}
