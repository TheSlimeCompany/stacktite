use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement, SharedString,
    Subscription, Window, div, prelude::*,
};
use stacktite_ledger::{
    Error as LedgerError, Result, Rule, RuleAction, RuleEdit, RuleId, RuleWords, StoredRule,
};

use super::model::{Shape, counted, what_editing_does};
use crate::button::Button;
use crate::check_box::check_box;
use crate::dialog;
use crate::input::{TextInput, TextInputEvent};
use crate::places::accounts::{error_line, help, label, labelled, mark_invalid};
use crate::rule_offer::words_refusal;
use crate::select::{Select, SelectEvent};
use crate::theme;
use crate::watch::LedgerWatch;
use crate::{FocusNext, FocusPrevious};

const TAKEN: &str = "There\u{2019}s already a rule for these words. Change them, or delete the \
                     other rule.";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum RuleDialogEvent {
    Cancelled,
    Save { rule: Rule, set_earlier: bool },
    Delete(RuleId),
    Gone,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Count {
    Unknown,
    Known(Rule, RuleEdit),
    Refused(String),
}

pub(super) struct RuleDialog {
    watch: Entity<LedgerWatch>,
    pub(super) id: RuleId,
    shown: Rule,
    pub(super) words: Entity<TextInput>,
    actions: Vec<RuleAction>,
    pub(super) action: Entity<Select>,
    pub(super) count: Count,
    asked: u64,
    set_earlier: bool,
    save_when_counted: bool,
    failure: Option<SharedString>,
    writing: bool,
    focus: FocusHandle,
    earlier_focus: FocusHandle,
    delete_focus: FocusHandle,
    cancel_focus: FocusHandle,
    save_focus: FocusHandle,
    _events: [Subscription; 2],
}

impl EventEmitter<RuleDialogEvent> for RuleDialog {}

impl RuleDialog {
    pub(super) fn new(
        watch: Entity<LedgerWatch>,
        stored: &StoredRule,
        shape: &Shape,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let words = cx.new(|cx| TextInput::new(window, cx).with_text(stored.rule.words.as_str()));
        let action = cx.new(|cx| {
            Select::new("Choose", window, cx)
                .regular()
                .with_min_width(theme::CONTAINER_FIELD_SHORT)
        });
        let events = [
            cx.subscribe_in(&words, window, |dialog, _, event, window, cx| match event {
                TextInputEvent::Submitted => dialog.save(window, cx),
                TextInputEvent::Changed => dialog.count(window, cx),
                TextInputEvent::Blurred => {}
            }),
            cx.subscribe_in(&action, window, |dialog, _, _: &SelectEvent, window, cx| {
                dialog.count(window, cx)
            }),
        ];
        window.focus(&words.focus_handle(cx), cx);
        let mut dialog = RuleDialog {
            watch,
            id: stored.id,
            shown: stored.rule.clone(),
            words,
            actions: Vec::new(),
            action,
            count: Count::Unknown,
            asked: 0,
            set_earlier: true,
            save_when_counted: false,
            failure: None,
            writing: false,
            focus: cx.focus_handle(),
            earlier_focus: cx.focus_handle(),
            delete_focus: cx.focus_handle(),
            cancel_focus: cx.focus_handle(),
            save_focus: cx.focus_handle(),
            _events: events,
        };
        dialog.offer_actions(shape, stored.rule.action, cx);
        dialog.count(window, cx);
        dialog
    }

    pub(super) fn follow(&mut self, shape: &Shape, window: &mut Window, cx: &mut Context<Self>) {
        if self.writing {
            return;
        }
        let Some(latest) = shape.rule(self.id).map(|stored| stored.rule.clone()) else {
            cx.emit(RuleDialogEvent::Gone);
            return;
        };
        let before = std::mem::replace(&mut self.shown, latest.clone());
        let words_untouched = self.words.read(cx).text() == before.words.as_str();
        if words_untouched && before.words != latest.words {
            self.words.update(cx, |words, cx| {
                words.set_text(latest.words.as_str(), window, cx)
            });
        }
        let chosen = self.chosen(cx).filter(|chosen| *chosen != before.action);
        self.offer_actions(shape, chosen.unwrap_or(latest.action), cx);
        let save = self.save_when_counted;
        self.count(window, cx);
        self.save_when_counted = save;
    }

    pub(super) fn failed(&mut self, problem: SharedString, cx: &mut Context<Self>) {
        self.writing = false;
        self.failure = Some(problem);
        cx.notify();
    }

    pub(super) fn focus_delete(&self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.delete_focus, cx);
    }

    fn offer_actions(&mut self, shape: &Shape, wanted: RuleAction, cx: &mut Context<Self>) {
        let (actions, options): (Vec<_>, Vec<_>) = shape.actions().into_iter().unzip();
        self.actions = actions;
        let at = |wanted| self.actions.iter().position(|action| *action == wanted);
        let index = at(wanted).or_else(|| at(self.shown.action));
        self.action.update(cx, |action, cx| {
            if action.options() != options {
                action.set_options(options, index, cx);
            } else {
                action.set_chosen(index, cx);
            }
        });
    }

    fn chosen(&self, cx: &App) -> Option<RuleAction> {
        let index = self.action.read(cx).chosen()?;
        self.actions.get(index).copied()
    }

    fn wanted(&self, cx: &App) -> std::result::Result<Rule, String> {
        let words = RuleWords::new(self.words.read(cx).text())
            .map_err(|error| format!("{}.", words_refusal(error)))?;
        let action = self.chosen(cx).unwrap_or(self.shown.action);
        Ok(Rule { words, action })
    }

    fn set_count(&mut self, count: Count, cx: &mut Context<Self>) {
        self.count = count;
        mark_invalid([(&self.words, &self.refused())], cx);
        cx.notify();
    }

    pub(super) fn refused(&self) -> Option<String> {
        match &self.count {
            Count::Refused(why) => Some(why.clone()),
            Count::Unknown | Count::Known(..) => None,
        }
    }

    fn count(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.asked += 1;
        self.failure = None;
        self.save_when_counted = false;
        let asked = self.asked;
        let rule = match self.wanted(cx) {
            Ok(rule) => rule,
            Err(why) => return self.set_count(Count::Refused(why), cx),
        };
        if self.refused().is_some() {
            self.set_count(Count::Unknown, cx);
        }
        let (ledger, id) = (self.watch.read(cx).ledger().clone(), self.id);
        cx.spawn_in(window, async move |this, cx| {
            let (rule, counted) = cx
                .background_spawn(async move {
                    let counted = ledger.count_rule_edit(id, &rule);
                    (rule, counted.map(|(_, edit)| edit))
                })
                .await;
            this.update_in(cx, |dialog, window, cx| {
                if dialog.asked == asked && !dialog.writing {
                    dialog.counted(rule, counted, window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn counted(
        &mut self,
        rule: Rule,
        counted: Result<RuleEdit>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let count = match counted {
            Ok(edit) => Count::Known(rule, edit),
            Err(LedgerError::DuplicateRule { .. }) => Count::Refused(TAKEN.to_owned()),
            Err(LedgerError::UnknownRule(_)) => {
                cx.emit(RuleDialogEvent::Gone);
                return;
            }
            Err(error) => Count::Refused(format!(
                "Stacktite couldn\u{2019}t count the rows it matches: {error}."
            )),
        };
        self.set_count(count, cx);
        if std::mem::take(&mut self.save_when_counted) {
            self.save(window, cx);
        }
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.writing {
            return;
        }
        self.failure = None;
        let wanted = self.wanted(cx);
        match (&self.count, wanted) {
            (Count::Refused(_), _) | (_, Err(_)) => {
                window.focus(&self.words.focus_handle(cx), cx);
            }
            (Count::Known(rule, edit), Ok(wanted)) if *rule == wanted => {
                let set_earlier = self.set_earlier && edit.to_set > 0;
                if wanted == self.shown && !set_earlier {
                    cx.emit(RuleDialogEvent::Cancelled);
                    return;
                }
                self.writing = true;
                cx.emit(RuleDialogEvent::Save {
                    rule: wanted,
                    set_earlier,
                });
            }
            _ => self.save_when_counted = true,
        }
        cx.notify();
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        if !self.writing {
            cx.emit(RuleDialogEvent::Cancelled);
        }
    }

    fn delete(&mut self, cx: &mut Context<Self>) {
        if !self.writing {
            cx.emit(RuleDialogEvent::Delete(self.id));
        }
    }

    fn to_set(&self) -> usize {
        match &self.count {
            Count::Known(_, edit) => edit.to_set,
            Count::Unknown | Count::Refused(_) => 0,
        }
    }

    fn move_focus(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let mut order = vec![self.words.focus_handle(cx), self.action.focus_handle(cx)];
        order.extend((self.to_set() > 0).then(|| self.earlier_focus.clone()));
        if !self.writing {
            order.extend([
                self.delete_focus.clone(),
                self.cancel_focus.clone(),
                self.save_focus.clone(),
            ]);
        }
        dialog::move_focus(&order, forward, window, cx);
    }

    fn render_words(&self) -> impl IntoElement {
        let below = match &self.count {
            Count::Unknown => div().h(theme::LEADING_LABEL).into_any_element(),
            Count::Known(_, edit) => help(what_editing_does(edit)).into_any_element(),
            Count::Refused(why) => error_line(why.clone()).into_any_element(),
        };
        div()
            .flex()
            .flex_col()
            .gap(theme::SPACING_1_5)
            .child(label("When bank text has"))
            .child(self.words.clone())
            .child(below)
    }

    fn render_earlier(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let to_set = self.to_set();
        let this = cx.entity().downgrade();
        let toggle = move |_: &mut Window, cx: &mut App| {
            this.update(cx, |dialog, cx| {
                dialog.set_earlier = !dialog.set_earlier;
                cx.notify();
            })
            .ok();
        };
        let label = format!("Also set {}", counted(to_set, "earlier row"));
        (to_set > 0).then(|| {
            div()
                .flex()
                .text_size(theme::TEXT_LABEL)
                .line_height(theme::LEADING_LABEL)
                .child(check_box(
                    "rule-dialog-earlier",
                    self.set_earlier,
                    label.into(),
                    &self.earlier_focus,
                    toggle,
                ))
        })
    }
}

impl Render for RuleDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let save = cx.listener(|dialog, _: &(), window, cx| dialog.save(window, cx));
        let cancel = cx.listener(|dialog, _: &(), _window, cx| dialog.cancel(cx));
        let delete = cx.listener(|dialog, _: &(), _window, cx| dialog.delete(cx));
        let panel =
            dialog::panel("rule-dialog", &self.focus)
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
                .child(dialog::title("Edit rule"))
                .child(self.render_words())
                .child(labelled(
                    "Put it in",
                    div().flex().child(self.action.clone()),
                ))
                .children(self.render_earlier(cx))
                .children(self.failure.clone().map(error_line))
                .child(
                    div()
                        .pt(theme::SPACING_2)
                        .flex()
                        .gap(theme::SPACING_2)
                        .child(
                            Button::quiet_destructive(
                                "rule-delete",
                                "Delete rule\u{2026}",
                                &self.delete_focus,
                            )
                            .on_surface()
                            .disabled(self.writing)
                            .on_press(move |window, cx| delete(&(), window, cx)),
                        )
                        .child(div().flex_1())
                        .child(
                            Button::quiet("rule-dialog-cancel", "Cancel", &self.cancel_focus)
                                .on_surface()
                                .key("esc")
                                .disabled(self.writing)
                                .on_press(move |window, cx| cancel(&(), window, cx)),
                        )
                        .child(
                            Button::primary("rule-dialog-save", "Save changes", &self.save_focus)
                                .on_surface()
                                .key("\u{21b5}")
                                .disabled(self.writing)
                                .on_press(move |window, cx| save(&(), window, cx)),
                        ),
                );
        dialog::over_window(panel, window)
    }
}
