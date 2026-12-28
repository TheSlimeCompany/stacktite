use gpui::{
    AnyView, App, Context, Entity, EventEmitter, Focusable, IntoElement, Subscription, Window,
    prelude::*,
};
use stacktite_ledger::{CategoryId, CategoryUse, Error as LedgerError, Result, Revision};

use super::model::{Shape, what_deleting_does};
use crate::dialog::{ConfirmDialog, ConfirmEvent, Field, Question};
use crate::select::{Select, SelectEvent};
use crate::theme;
use crate::watch::LedgerWatch;

const USE_CHANGED: &str = "The category changed while this was open, so nothing was deleted. \
                           Check what it says above.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DeleteDialogEvent {
    Cancelled,
    Deleted,
}

pub(super) struct DeleteDialog {
    watch: Entity<LedgerWatch>,
    id: CategoryId,
    shape: Shape,
    pub(super) counted: CategoryUse,
    places: Vec<Option<CategoryId>>,
    pub(super) to: Entity<Select>,
    confirm: Entity<ConfirmDialog>,
    writing: bool,
    asked: u64,
    refused: bool,
    _events: [Subscription; 2],
}

impl EventEmitter<DeleteDialogEvent> for DeleteDialog {}

impl DeleteDialog {
    pub(super) fn new(
        watch: Entity<LedgerWatch>,
        id: CategoryId,
        counted: CategoryUse,
        shape: &Shape,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let to = cx.new(|cx| {
            Select::new("No category", window, cx)
                .regular()
                .with_min_width(theme::CONTAINER_FIELD_SHORT)
        });
        let question = Question {
            title: "".into(),
            body: "".into(),
        };
        let confirm = cx.new(|cx| {
            ConfirmDialog::new(question, "Delete category", "Deleting\u{2026}", window, cx)
        });
        let events = [
            cx.subscribe(&to, |dialog, _, _: &SelectEvent, cx| dialog.ask(cx)),
            cx.subscribe_in(
                &confirm,
                window,
                |dialog, _, event, window, cx| match event {
                    ConfirmEvent::Confirmed => dialog.delete(window, cx),
                    ConfirmEvent::Cancelled => cx.emit(DeleteDialogEvent::Cancelled),
                },
            ),
        ];
        let mut dialog = DeleteDialog {
            watch,
            id,
            shape: shape.clone(),
            counted,
            places: Vec::new(),
            to,
            confirm,
            writing: false,
            asked: 0,
            refused: false,
            _events: events,
        };
        dialog.offer_places(cx);
        dialog.ask(cx);
        dialog
    }

    #[cfg(all(test, target_os = "linux"))]
    pub(super) fn question(&self, cx: &App) -> Question {
        self.confirm.read(cx).question().clone()
    }

    pub(super) fn follow(&mut self, shape: &Shape, window: &mut Window, cx: &mut Context<Self>) {
        if self.writing {
            return;
        }
        if shape.category(self.id).is_none() {
            cx.emit(DeleteDialogEvent::Deleted);
            return;
        }
        self.shape = shape.clone();
        self.offer_places(cx);
        self.ask(cx);
        self.count_again(false, window, cx);
    }

    fn offer_places(&mut self, cx: &mut Context<Self>) {
        let chosen = self.chosen(cx);
        let (places, options): (Vec<_>, Vec<_>) =
            self.shape.places_to_move(self.id).into_iter().unzip();
        self.places = places;
        let index = self.places.iter().position(|place| *place == chosen);
        self.to.update(cx, |to, cx| {
            if to.options() != options {
                to.set_options(options, index.or(Some(0)), cx);
            }
        });
    }

    fn chosen(&self, cx: &App) -> Option<CategoryId> {
        let index = self.to.read(cx).chosen()?;
        self.places.get(index).copied().flatten()
    }

    fn ask(&mut self, cx: &mut Context<Self>) {
        let to = self.chosen(cx).map(|to| self.shape.category_name(to));
        let name = self.shape.category_name(self.id);
        let category = self.shape.category(self.id);
        let has_target = category.is_some_and(|category| category.stored.target.is_some());
        let question = Question {
            title: format!("Delete \u{201c}{name}\u{201d}?").into(),
            body: what_deleting_does(self.counted, has_target, to.as_deref()),
        };
        let field = (self.counted != CategoryUse::default()).then(|| Field {
            label: "Move them to",
            control: AnyView::from(self.to.clone()),
            focus: self.to.focus_handle(cx),
        });
        self.confirm.update(cx, |confirm, cx| {
            confirm.set_question(question, cx);
            confirm.set_field(field, cx);
        });
    }

    fn delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.writing {
            return;
        }
        self.writing = true;
        self.to.update(cx, |to, cx| to.set_disabled(true, cx));
        let (id, to, counted) = (self.id, self.chosen(cx), self.counted);
        let write = self.watch.update(cx, |watch, cx| {
            watch.write(
                move |ledger| ledger.delete_category_moving_rows(id, to, counted),
                cx,
            )
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = write.await;
            this.update_in(cx, |dialog, window, cx| dialog.deleted(result, window, cx))
                .ok();
        })
        .detach();
    }

    fn deleted(&mut self, result: Result<()>, window: &mut Window, cx: &mut Context<Self>) {
        self.writing = false;
        self.to.update(cx, |to, cx| to.set_disabled(false, cx));
        match result {
            Ok(()) => cx.emit(DeleteDialogEvent::Deleted),
            Err(LedgerError::UnknownCategory(id)) if id == self.id => {
                cx.emit(DeleteDialogEvent::Deleted)
            }
            Err(LedgerError::CategoryUseChanged | LedgerError::UnknownCategory(_)) => {
                self.count_again(true, window, cx)
            }
            Err(error) => self.ask_again(
                format!(
                    "Stacktite couldn\u{2019}t delete the category, so nothing was deleted: \
                     {error}."
                ),
                window,
                cx,
            ),
        }
    }

    fn ask_again(&mut self, why: String, window: &mut Window, cx: &mut Context<Self>) {
        self.confirm
            .update(cx, |confirm, cx| confirm.ask_again(why, window, cx));
    }

    fn count_again(&mut self, refused: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.asked += 1;
        self.refused |= refused;
        let asked = self.asked;
        let (ledger, id) = (self.watch.read(cx).ledger().clone(), self.id);
        cx.spawn_in(window, async move |this, cx| {
            let counted = cx
                .background_spawn(async move {
                    let (_, counted) = ledger.category_use(id)?;
                    Ok((counted, Shape::read(&ledger)?))
                })
                .await;
            this.update_in(cx, |dialog, window, cx| {
                if dialog.asked == asked {
                    dialog.counted(counted, window, cx)
                }
            })
            .ok();
        })
        .detach();
    }

    fn counted(
        &mut self,
        counted: Result<(CategoryUse, (Revision, Shape))>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.writing {
            return;
        }
        let refused = std::mem::take(&mut self.refused);
        match counted {
            Ok((counted, (_, shape))) => {
                let moved = std::mem::replace(&mut self.counted, counted) != counted;
                self.shape = shape;
                self.offer_places(cx);
                self.ask(cx);
                if moved || refused {
                    self.ask_again(USE_CHANGED.to_owned(), window, cx);
                }
            }
            Err(LedgerError::UnknownCategory(_)) => cx.emit(DeleteDialogEvent::Deleted),
            Err(error) => self.ask_again(
                format!(
                    "Stacktite couldn\u{2019}t count what uses the category: {error}. Nothing was \
                     deleted."
                ),
                window,
                cx,
            ),
        }
    }
}

impl Render for DeleteDialog {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.confirm.clone()
    }
}
