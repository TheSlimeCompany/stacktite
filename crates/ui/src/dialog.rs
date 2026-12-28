// https://app.paper.design/file/01M9KXSZTZJCSFPMXKHQN434RN/p-1-0/aKU1

use gpui::{
    AnyView, App, BoxShadow, Context, Div, ElementId, EventEmitter, FocusHandle, IntoElement,
    KeyBinding, Pixels, SharedString, Stateful, Window, actions, div, point, prelude::*, px, rgba,
};

use crate::button::Button;
use crate::focus;
use crate::places::accounts::{error_line, labelled};
use crate::theme;
use crate::window_frame;
use crate::{FocusNext, FocusPrevious};

pub const KEY_CONTEXT: &str = "Dialog";

const WIDTH: Pixels = px(440.);
const MARGIN: Pixels = px(40.);

actions!(dialog, [Cancel, Accept,]);

pub fn bind_keys(cx: &mut App) {
    let context = Some(KEY_CONTEXT);
    cx.bind_keys([
        KeyBinding::new("escape", Cancel, context),
        KeyBinding::new("enter", Accept, context),
    ]);
}

pub(crate) fn panel(id: impl Into<ElementId>, focus: &FocusHandle) -> Stateful<Div> {
    div()
        .id(id)
        .key_context(KEY_CONTEXT)
        .track_focus(focus)
        .w(WIDTH)
        .max_h_full()
        .overflow_y_scroll()
        .flex_none()
        .flex()
        .flex_col()
        .p(theme::SPACING_6)
        .rounded(theme::RADIUS_WINDOW)
        .bg(theme::COLOR_SURFACE)
        .shadow(panel_shadow())
}

pub(crate) fn over_window(panel: impl IntoElement, window: &Window) -> impl IntoElement {
    window_frame::round(div(), window_frame::corners(window))
        .id("dialog-scrim")
        .occlude()
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .p(MARGIN)
        .bg(theme::COLOR_SCRIM)
        .child(panel)
}

pub(crate) fn title(text: impl Into<SharedString>) -> impl IntoElement {
    div()
        .text_size(theme::TEXT_TITLE)
        .line_height(theme::LEADING_TITLE)
        .font_weight(theme::FONT_WEIGHT_MEDIUM)
        .text_color(theme::COLOR_INK)
        .child(text.into())
}

pub(crate) fn move_focus(order: &[FocusHandle], forward: bool, window: &mut Window, cx: &mut App) {
    let current = order.iter().position(|handle| handle.is_focused(window));
    if let Some(handle) = order.get(focus::cycle(current, order.len(), forward)) {
        window.focus(handle, cx);
    }
}

pub(crate) fn panel_shadow() -> Vec<BoxShadow> {
    vec![
        BoxShadow {
            color: rgba(0x0000008C).into(),
            offset: point(px(0.), px(24.)),
            blur_radius: px(64.),
            spread_radius: px(0.),
            inset: false,
        },
        BoxShadow {
            color: theme::COLOR_HIGHLIGHT.into(),
            offset: point(px(0.), px(1.)),
            blur_radius: px(0.),
            spread_radius: px(0.),
            inset: true,
        },
        BoxShadow {
            color: theme::COLOR_HAIRLINE_STRONG.into(),
            offset: point(px(0.), px(0.)),
            blur_radius: px(0.),
            spread_radius: px(1.),
            inset: true,
        },
    ]
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Question {
    pub title: SharedString,
    pub body: SharedString,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfirmEvent {
    Confirmed,
    Cancelled,
}

#[derive(Clone)]
pub struct Field {
    pub label: &'static str,
    pub control: AnyView,
    pub focus: FocusHandle,
}

pub struct ConfirmDialog {
    question: Question,
    action: SharedString,
    working: SharedString,
    busy: bool,
    error: Option<SharedString>,
    field: Option<Field>,
    focus: FocusHandle,
    cancel_focus: FocusHandle,
    action_focus: FocusHandle,
}

impl EventEmitter<ConfirmEvent> for ConfirmDialog {}

impl ConfirmDialog {
    pub fn new(
        question: Question,
        action: impl Into<SharedString>,
        working: impl Into<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let cancel_focus = cx.focus_handle();
        window.focus(&cancel_focus, cx);
        ConfirmDialog {
            question,
            action: action.into(),
            working: working.into(),
            busy: false,
            error: None,
            field: None,
            focus: cx.focus_handle(),
            cancel_focus,
            action_focus: cx.focus_handle(),
        }
    }

    pub fn set_field(&mut self, field: Option<Field>, cx: &mut Context<Self>) {
        self.field = field;
        cx.notify();
    }

    pub fn is_busy(&self) -> bool {
        self.busy
    }

    #[cfg(all(test, target_os = "linux"))]
    pub(crate) fn question(&self) -> &Question {
        &self.question
    }

    pub fn set_question(&mut self, question: Question, cx: &mut Context<Self>) {
        self.question = question;
        cx.notify();
    }

    pub fn ask_again(
        &mut self,
        error: impl Into<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.busy = false;
        self.error = Some(error.into());
        window.focus(&self.cancel_focus, cx);
        cx.notify();
    }

    fn confirm(&mut self, cx: &mut Context<Self>) {
        if !self.busy {
            self.busy = true;
            self.error = None;
            cx.emit(ConfirmEvent::Confirmed);
            cx.notify();
        }
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        if !self.busy {
            cx.emit(ConfirmEvent::Cancelled);
        }
    }

    fn move_focus(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !self.busy {
            let field = self.field.iter().map(|field| field.focus.clone());
            let buttons = [self.cancel_focus.clone(), self.action_focus.clone()];
            let order: Vec<_> = field.chain(buttons).collect();
            move_focus(&order, forward, window, cx);
        }
    }
}

impl Render for ConfirmDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let confirm = cx.listener(|dialog, _: &(), _window, cx| dialog.confirm(cx));
        let cancel = cx.listener(|dialog, _: &(), _window, cx| dialog.cancel(cx));
        let action = if self.busy {
            &self.working
        } else {
            &self.action
        };
        let panel = panel("confirm-dialog", &self.focus)
            .gap(theme::SPACING_6)
            .on_action(cx.listener(|dialog, _: &Cancel, _window, cx| dialog.cancel(cx)))
            .on_action(
                cx.listener(|dialog, _: &FocusNext, window, cx| {
                    dialog.move_focus(true, window, cx)
                }),
            )
            .on_action(cx.listener(|dialog, _: &FocusPrevious, window, cx| {
                dialog.move_focus(false, window, cx)
            }))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(theme::SPACING_2)
                    .child(title(self.question.title.clone()))
                    .child(
                        div()
                            .text_size(theme::TEXT_LABEL)
                            .line_height(theme::LEADING_BODY)
                            .text_color(theme::COLOR_INK_2)
                            .child(self.question.body.clone()),
                    )
                    .children(
                        self.error
                            .clone()
                            .map(|error| div().pt(theme::SPACING_1).child(error_line(error))),
                    ),
            )
            .children(self.field.as_ref().map(|field| {
                let control = div().flex().child(field.control.clone());
                labelled(field.label, control)
            }))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(theme::SPACING_2)
                    .child(
                        Button::quiet("confirm-cancel", "Cancel", &self.cancel_focus)
                            .on_surface()
                            .key("esc")
                            .disabled(self.busy)
                            .on_press(move |window, cx| cancel(&(), window, cx)),
                    )
                    .child(
                        Button::destructive("confirm-action", action.clone(), &self.action_focus)
                            .on_surface()
                            .disabled(self.busy)
                            .on_press(move |window, cx| confirm(&(), window, cx)),
                    ),
            );
        over_window(panel, window)
    }
}
