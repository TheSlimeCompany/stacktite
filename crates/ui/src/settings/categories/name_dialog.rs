use gpui::{
    Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement, SharedString, Subscription,
    Window, div, prelude::*,
};
use stacktite_core::{CategoryError, CategoryKind, CategoryName};
use stacktite_ledger::{CategoryId, Error as LedgerError, StoredCategory};

use super::model::{Shape, duplicate_name, what_a_kind_does};
use crate::button::Button;
use crate::dialog;
use crate::input::{TextInput, TextInputEvent};
use crate::places::accounts::{error_line, field, help, labelled, mark_invalid};
use crate::segmented::Segmented;
use crate::theme;
use crate::watch::LedgerWatch;
use crate::{FocusNext, FocusPrevious};

const KINDS: [(CategoryKind, &str); 2] = [
    (CategoryKind::Spending, "Spending"),
    (CategoryKind::Income, "Income"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum NameDialogEvent {
    Cancelled,
    Saved(CategoryId),
    Delete(CategoryId),
    Gone,
}

pub(super) struct NameDialog {
    watch: Entity<LedgerWatch>,
    editing: Option<StoredCategory>,
    pub(super) name: Entity<TextInput>,
    pub(super) kind: CategoryKind,
    pub(super) error: Option<String>,
    failure: Option<SharedString>,
    writing: bool,
    focus: FocusHandle,
    kind_focus: FocusHandle,
    delete_focus: FocusHandle,
    cancel_focus: FocusHandle,
    save_focus: FocusHandle,
    _input: Subscription,
}

impl EventEmitter<NameDialogEvent> for NameDialog {}

impl NameDialog {
    pub(super) fn new(
        watch: Entity<LedgerWatch>,
        editing: Option<StoredCategory>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let text = editing
            .as_ref()
            .map_or("", |stored| stored.category.name.as_str());
        let kind = editing
            .as_ref()
            .map_or_else(CategoryKind::default, |stored| stored.kind);
        let name = cx.new(|cx| {
            TextInput::new(window, cx)
                .with_placeholder("Travel")
                .with_text(text)
        });
        let input = cx.subscribe_in(&name, window, |dialog, _, event, window, cx| match event {
            TextInputEvent::Submitted => dialog.save(window, cx),
            TextInputEvent::Changed => dialog.refuse(None, cx),
            TextInputEvent::Blurred => {}
        });
        window.focus(&name.focus_handle(cx), cx);
        NameDialog {
            watch,
            editing,
            name,
            kind,
            error: None,
            failure: None,
            writing: false,
            focus: cx.focus_handle(),
            kind_focus: cx.focus_handle(),
            delete_focus: cx.focus_handle(),
            cancel_focus: cx.focus_handle(),
            save_focus: cx.focus_handle(),
            _input: input,
        }
    }

    pub(super) fn follow(&mut self, shape: &Shape, window: &mut Window, cx: &mut Context<Self>) {
        let Some(shown) = &mut self.editing else {
            return;
        };
        let Some(latest) = shape.category(shown.id) else {
            if !self.writing {
                cx.emit(NameDialogEvent::Gone);
            }
            return;
        };
        let latest = &latest.stored;
        if latest == shown {
            return;
        }
        let (name, was_named) = (&latest.category.name, &shown.category.name);
        if name != was_named && self.name.read(cx).text() == was_named.as_str() {
            self.name
                .update(cx, |input, cx| input.set_text(name.as_str(), window, cx));
        }
        if self.kind == shown.kind {
            self.kind = latest.kind;
        }
        *shown = latest.clone();
        cx.notify();
    }

    fn set_kind(&mut self, kind: CategoryKind, cx: &mut Context<Self>) {
        if !self.writing {
            self.kind = kind;
            cx.notify();
        }
    }

    pub(super) fn about_kind(&self) -> SharedString {
        let target = self.editing.as_ref().and_then(|stored| stored.target);
        what_a_kind_does(self.kind, target)
    }

    pub(super) fn focus_delete(&self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.delete_focus, cx);
    }

    fn refuse(&mut self, error: Option<String>, cx: &mut Context<Self>) {
        self.error = error;
        mark_invalid([(&self.name, &self.error)], cx);
        cx.notify();
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.writing {
            return;
        }
        self.failure = None;
        let name = match CategoryName::new(self.name.read(cx).text()) {
            Ok(name) => name,
            Err(error) => {
                self.refuse(Some(refusal(&error)), cx);
                window.focus(&self.name.focus_handle(cx), cx);
                return;
            }
        };
        let editing = match &self.editing {
            Some(shown) if shown.category.name == name && shown.kind == self.kind => {
                cx.emit(NameDialogEvent::Cancelled);
                return;
            }
            editing => editing.as_ref().map(|stored| stored.id),
        };
        let kind = self.kind;
        self.writing = true;
        let write = self.watch.update(cx, |watch, cx| {
            watch.write(
                move |ledger| match editing {
                    Some(id) => ledger.edit_category(id, &name, kind).map(|()| id),
                    None => ledger.create_category(&name, kind).map(|stored| stored.id),
                },
                cx,
            )
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = write.await;
            this.update_in(cx, |dialog, window, cx| dialog.saved(result, window, cx))
                .ok();
        })
        .detach();
        cx.notify();
    }

    fn saved(
        &mut self,
        result: Result<CategoryId, LedgerError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.writing = false;
        match result {
            Ok(id) => cx.emit(NameDialogEvent::Saved(id)),
            Err(LedgerError::UnknownCategory(_)) => cx.emit(NameDialogEvent::Gone),
            Err(error) => match duplicate_name(&error) {
                Some(message) => {
                    self.refuse(Some(message), cx);
                    window.focus(&self.name.focus_handle(cx), cx);
                }
                None => {
                    self.failure = Some(
                        format!(
                            "Stacktite couldn\u{2019}t save the category, so nothing has \
                             changed: {error}."
                        )
                        .into(),
                    );
                }
            },
        }
        cx.notify();
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        if !self.writing {
            cx.emit(NameDialogEvent::Cancelled);
        }
    }

    fn delete(&mut self, cx: &mut Context<Self>) {
        if let Some(stored) = self.editing.as_ref().filter(|_| !self.writing) {
            cx.emit(NameDialogEvent::Delete(stored.id));
        }
    }

    fn move_focus(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let mut order = vec![self.name.focus_handle(cx), self.kind_focus.clone()];
        if !self.writing {
            order.extend(self.editing.is_some().then(|| self.delete_focus.clone()));
            order.extend([self.cancel_focus.clone(), self.save_focus.clone()]);
        }
        dialog::move_focus(&order, forward, window, cx);
    }
}

impl Render for NameDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let save = cx.listener(|dialog, _: &(), window, cx| dialog.save(window, cx));
        let cancel = cx.listener(|dialog, _: &(), _window, cx| dialog.cancel(cx));
        let delete = cx.listener(|dialog, _: &(), _window, cx| dialog.delete(cx));
        let (title, action) = if self.editing.is_some() {
            ("Edit category", "Save changes")
        } else {
            ("New category", "Create category")
        };
        let delete = self.editing.is_some().then(|| {
            Button::quiet_destructive(
                "category-delete",
                "Delete category\u{2026}",
                &self.delete_focus,
            )
            .on_surface()
            .disabled(self.writing)
            .on_press(move |window, cx| delete(&(), window, cx))
        });
        let entity = cx.entity();
        let kind = Segmented::new(
            "category-kind",
            &self.kind_focus,
            KINDS.iter().map(|(_, label)| (*label).into()).collect(),
            KINDS
                .iter()
                .position(|(kind, _)| *kind == self.kind)
                .unwrap_or(0),
            move |index, _window, cx| {
                entity.update(cx, |dialog, cx| dialog.set_kind(KINDS[index].0, cx));
            },
        );
        let panel =
            dialog::panel("category-dialog", &self.focus)
                .gap(theme::SPACING_4)
                .on_action(cx.listener(|dialog, _: &dialog::Cancel, _window, cx| dialog.cancel(cx)))
                .on_action(
                    cx.listener(|dialog, _: &dialog::Accept, window, cx| dialog.save(window, cx)),
                )
                .on_action(cx.listener(|dialog, _: &FocusNext, window, cx| {
                    dialog.move_focus(true, window, cx)
                }))
                .on_action(cx.listener(|dialog, _: &FocusPrevious, window, cx| {
                    dialog.move_focus(false, window, cx)
                }))
                .child(dialog::title(title))
                .child(field("Name", self.name.clone(), &self.error))
                .child(labelled("Kind", div().flex().child(kind)).child(help(self.about_kind())))
                .children(self.failure.clone().map(error_line))
                .child(
                    div()
                        .pt(theme::SPACING_2)
                        .flex()
                        .gap(theme::SPACING_2)
                        .children(delete)
                        .child(div().flex_1())
                        .child(
                            Button::quiet("category-cancel", "Cancel", &self.cancel_focus)
                                .on_surface()
                                .key("esc")
                                .disabled(self.writing)
                                .on_press(move |window, cx| cancel(&(), window, cx)),
                        )
                        .child(
                            Button::primary("category-save", action, &self.save_focus)
                                .on_surface()
                                .key("\u{21b5}")
                                .disabled(self.writing)
                                .on_press(move |window, cx| save(&(), window, cx)),
                        ),
                );
        dialog::over_window(panel, window)
    }
}

fn refusal(error: &CategoryError) -> String {
    match error {
        CategoryError::EmptyName => "Give the category a name, such as Travel.".to_owned(),
        CategoryError::HiddenCharacter(hidden) => format!(
            "The name holds a hidden character, U+{:04X}. Type the name again without it.",
            u32::from(*hidden)
        ),
    }
}
