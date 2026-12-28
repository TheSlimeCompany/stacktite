// https://app.paper.design/file/01M9KXSZTZJCSFPMXKHQN434RN/p-1-0/aGC6

mod form;
mod strip;
#[cfg(all(test, target_os = "linux"))]
mod tests;

use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, KeyBinding, SharedString, Subscription,
    Window, actions, prelude::*,
};
use stacktite_ledger::{
    CategoryId, Ledger, Result, Revision, Rule, RuleAction, RuleMatches, RuleToOffer, TransactionId,
};

use crate::category_combobox::Choice;
use crate::changes::{Changes, ChangesEvent, Deed, What};
use crate::places::NOT_TYPING;
use crate::places::ledger::editing::UndoLastChange;
use crate::watch::{Freshness, LedgerWatch};
use form::Form;
pub(crate) use form::refusal as words_refusal;
pub(crate) use strip::{foot, made};

const FORM_CONTEXT: &str = "RuleForm";
const IN_FORM_LIST_SHUT: &str = "RuleForm && !CategoryCombobox";
const IN_LEDGER_ROWS: &str = "LedgerRows && !TextInput && !TransferMenu";
const IN_REVIEW: &str = "ReviewSheet && !TextInput && !TransferMenu";

const MAKE_EDITED_KEY: &str = if cfg!(target_os = "macos") {
    "\u{2318}\u{21b5}"
} else {
    "Ctrl \u{21b5}"
};

actions!(rule_offer, [MakeRule, EditRule, MakeEditedRule, NotNow]);

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys(key_bindings(cfg!(target_os = "macos")));
}

fn key_bindings(macos: bool) -> Vec<KeyBinding> {
    let make_edited = if macos { "cmd-enter" } else { "ctrl-enter" };
    let mut bindings = Vec::new();
    for context in [NOT_TYPING, IN_REVIEW] {
        bindings.extend([
            KeyBinding::new("m", MakeRule, Some(context)),
            KeyBinding::new("e", EditRule, Some(context)),
        ]);
    }
    for context in [NOT_TYPING, IN_LEDGER_ROWS, IN_REVIEW, FORM_CONTEXT] {
        bindings.push(KeyBinding::new("escape", NotNow, Some(context)));
    }
    for context in [NOT_TYPING, IN_REVIEW, IN_FORM_LIST_SHUT] {
        bindings.push(KeyBinding::new(make_edited, MakeEditedRule, Some(context)));
    }
    let undo = if macos { "cmd-z" } else { "ctrl-z" };
    bindings.push(KeyBinding::new(undo, UndoLastChange, Some(FORM_CONTEXT)));
    bindings
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Offer {
    just_set: Vec<TransactionId>,
    rule: RuleToOffer,
    choices: Vec<Choice<CategoryId>>,
}

impl Offer {
    fn read(ledger: &Ledger, just_set: &[TransactionId]) -> Result<(Revision, Option<Self>)> {
        let (revision, rule) = ledger.rule_to_offer(just_set)?;
        let Some(rule) = rule else {
            return Ok((revision, None));
        };
        let (_, categories) = ledger.list_categories()?;
        let offer = Offer {
            just_set: just_set.to_vec(),
            rule,
            choices: categories.into_iter().map(Choice::from).collect(),
        };
        Ok((revision, Some(offer)))
    }

    fn category_name(&self, id: CategoryId) -> SharedString {
        let choice = self.choices.iter().find(|choice| choice.id == id);
        choice
            .map(|choice| choice.category.name.as_str().to_owned().into())
            .unwrap_or_default()
    }
}

struct Shown {
    offer: Offer,
    form: Option<Form>,
    making: bool,
}

enum Phase {
    Nothing,
    Shown(Box<Shown>),
    Made,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Asked {
    newest: Option<Vec<TransactionId>>,
    shown: Option<Vec<TransactionId>>,
}

enum Answer {
    New(Offer),
    Shown(Option<Offer>),
}

impl Asked {
    fn is_nothing(&self) -> bool {
        self.newest.is_none() && self.shown.is_none()
    }

    fn answer(&self, ledger: &Ledger) -> Result<(Revision, Answer)> {
        if let Some(newest) = &self.newest
            && let (revision, Some(offer)) = Offer::read(ledger, newest)?
        {
            return Ok((revision, Answer::New(offer)));
        }
        let shown = self.shown.as_deref().unwrap_or_default();
        let (revision, offer) = Offer::read(ledger, shown)?;
        Ok((revision, Answer::Shown(offer)))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuleOfferEvent {
    LetGo,
}

pub struct RuleOffer {
    watch: Entity<LedgerWatch>,
    changes: Entity<Changes>,
    phase: Phase,
    newest: Option<Vec<TransactionId>>,
    freshness: Freshness,
    counts: u64,
    not_now_focus: FocusHandle,
    edit_focus: FocusHandle,
    make_focus: FocusHandle,
    undo_focus: FocusHandle,
    _subscriptions: [Subscription; 2],
}

impl EventEmitter<RuleOfferEvent> for RuleOffer {}

impl RuleOffer {
    pub fn new(
        watch: Entity<LedgerWatch>,
        changes: Entity<Changes>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscriptions = [
            cx.observe_in(&watch, window, |offer: &mut Self, watch, window, cx| {
                if let Some(latest) = watch.read(cx).revision()
                    && !offer.asks().is_nothing()
                    && offer.freshness.changed(latest)
                {
                    offer.read(window, cx);
                }
            }),
            cx.subscribe_in(&changes, window, Self::changed),
        ];
        RuleOffer {
            watch,
            changes,
            phase: Phase::Nothing,
            newest: None,
            freshness: Freshness::default(),
            counts: 0,
            not_now_focus: cx.focus_handle(),
            edit_focus: cx.focus_handle(),
            make_focus: cx.focus_handle(),
            undo_focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        }
    }

    pub(crate) fn changes(&self) -> &Entity<Changes> {
        &self.changes
    }

    fn shown(&self) -> Option<&Shown> {
        match &self.phase {
            Phase::Shown(shown) => Some(shown),
            Phase::Nothing | Phase::Made => None,
        }
    }

    fn shown_mut(&mut self) -> Option<&mut Shown> {
        match &mut self.phase {
            Phase::Shown(shown) => Some(shown),
            Phase::Nothing | Phase::Made => None,
        }
    }

    fn form(&self) -> Option<&Form> {
        self.shown()?.form.as_ref()
    }

    fn form_mut(&mut self) -> Option<&mut Form> {
        self.shown_mut()?.form.as_mut()
    }

    fn asks(&self) -> Asked {
        Asked {
            newest: self.newest.clone(),
            shown: self.shown().map(|shown| shown.offer.just_set.clone()),
        }
    }

    fn changed(
        &mut self,
        _: &Entity<Changes>,
        event: &ChangesEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let making = self.shown().is_some_and(|shown| shown.making);
        match event {
            ChangesEvent::Made(_, What::RuleMade(_)) => {
                if making {
                    self.turn_to(Phase::Made, window, cx);
                }
            }
            ChangesEvent::NotMade(_, What::RuleMade(_)) => {
                if let Some(shown) = self.shown_mut() {
                    shown.making = false;
                    self.read_unless_reading(window, cx);
                }
            }
            ChangesEvent::NotMade(..) => {}
            ChangesEvent::Made(rows, what) => {
                self.forget_made(cx);
                if matches!(what, What::CategorySet(_)) {
                    self.newest = Some(rows.clone());
                    self.read_unless_reading(window, cx);
                }
            }
            ChangesEvent::Undone(rows) => {
                self.forget_made(cx);
                let undone = self.shown().is_some_and(|shown| {
                    let just_set = &shown.offer.just_set;
                    just_set.iter().any(|row| rows.contains(row))
                });
                if undone {
                    self.turn_to(Phase::Nothing, window, cx);
                }
            }
        }
    }

    pub(crate) fn forget_made(&mut self, cx: &mut Context<Self>) {
        if matches!(self.phase, Phase::Made) {
            self.phase = Phase::Nothing;
            cx.notify();
        }
    }

    fn read_unless_reading(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.freshness.start() {
            self.read(window, cx);
        }
    }

    fn read(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ledger = self.watch.read(cx).ledger().clone();
        let asked = self.asks();
        cx.spawn_in(window, async move |this, cx| {
            let asking = asked.clone();
            let (before, answer) = cx
                .background_spawn(async move {
                    let before = ledger.revision().ok();
                    (before, asking.answer(&ledger))
                })
                .await;
            this.update_in(cx, |view, window, cx| {
                let read_at = answer
                    .as_ref()
                    .map_or(before, |(revision, _)| Some(*revision));
                let again = view.freshness.loaded(read_at);
                let current = view.asks() == asked;
                if current {
                    view.newest = None;
                    match answer {
                        Ok((_, Answer::New(offer))) => view.offer(offer, window, cx),
                        Ok((_, Answer::Shown(offer))) => view.refresh(offer, window, cx),
                        Err(_) => {}
                    }
                }
                if again || (!current && view.freshness.start()) {
                    view.read(window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn offer(&mut self, offer: Offer, window: &mut Window, cx: &mut Context<Self>) {
        let shown = Shown {
            offer,
            form: None,
            making: false,
        };
        self.turn_to(Phase::Shown(Box::new(shown)), window, cx);
    }

    fn refresh(&mut self, offer: Option<Offer>, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(shown), Some(offer)) = (self.shown_mut(), offer) else {
            if self.shown().is_some() {
                self.turn_to(Phase::Nothing, window, cx);
            }
            return;
        };
        if let Some(form) = &mut shown.form {
            form.follow(&offer, cx);
        }
        shown.offer = offer;
        self.count(window, cx);
        cx.notify();
    }

    fn turn_to(&mut self, phase: Phase, window: &mut Window, cx: &mut Context<Self>) {
        let held = self.is_focused(window, cx);
        self.phase = phase;
        if held {
            cx.emit(RuleOfferEvent::LetGo);
        }
        cx.notify();
    }

    fn is_focused(&self, window: &Window, cx: &App) -> bool {
        let order = self.focus_order(cx);
        order.iter().any(|handle| handle.is_focused(window))
            || (matches!(self.phase, Phase::Made) && self.undo_focus.is_focused(window))
    }

    pub(crate) fn focus_order(&self, cx: &App) -> Vec<FocusHandle> {
        let Some(shown) = self.shown() else {
            return Vec::new();
        };
        match &shown.form {
            Some(form) => form.focus_order(cx),
            None => vec![
                self.not_now_focus.clone(),
                self.edit_focus.clone(),
                self.make_focus.clone(),
            ],
        }
    }

    pub(crate) fn is_typing(&self, window: &Window, cx: &App) -> bool {
        self.form().is_some_and(|form| form.is_typing(window, cx))
    }

    fn put_typed_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let put_back = self.shown().is_some_and(|shown| {
            let form = shown.form.as_ref();
            form.is_some_and(|form| form.put_typed_back(&shown.offer.rule.words, window, cx))
        });
        if !put_back {
            cx.propagate();
        }
    }

    fn leave(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.shown().is_some_and(|shown| shown.making) {
            return;
        }
        self.changes
            .update(cx, |changes, cx| changes.clear_problem(cx));
        let held = self.is_focused(window, cx);
        let had_form = self.shown_mut().and_then(|shown| shown.form.take());
        if had_form.is_none() {
            self.phase = Phase::Nothing;
        }
        if held {
            cx.emit(RuleOfferEvent::LetGo);
        }
        cx.notify();
    }

    fn edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(shown) = self
            .shown_mut()
            .filter(|shown| shown.form.is_none() && !shown.making)
        else {
            return;
        };
        let form = Form::new(&shown.offer, window, cx);
        form.focus(window, cx);
        shown.form = Some(form);
        cx.notify();
    }

    fn make(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(shown) = self.shown_mut().filter(|shown| !shown.making) else {
            return;
        };
        let (rule, earlier): (Rule, Option<RuleMatches>) = match &shown.form {
            None => (shown.offer.rule.rule(), Some(shown.offer.rule.matches)),
            Some(form) => match form.wanted(cx) {
                Some(wanted) => wanted,
                None => return form.focus(window, cx),
            },
        };
        let category = match rule.action {
            RuleAction::Category(category) => category,
            RuleAction::Transfer(_) => return,
        };
        shown.making = true;
        let deed = Deed {
            row: None,
            what: What::RuleMade(shown.offer.category_name(category)),
        };
        let just_set = shown.offer.just_set.clone();
        self.changes.update(cx, |changes, cx| {
            changes.make(
                just_set,
                deed,
                move |ledger, _| {
                    let (_, change) = ledger.create_rule(&rule, earlier)?;
                    Ok(change)
                },
                cx,
            );
        });
        cx.notify();
    }

    fn undo(&mut self, cx: &mut Context<Self>) {
        self.changes.update(cx, |changes, cx| changes.undo(cx));
    }
}

pub(crate) fn takes_keys<E: InteractiveElement>(
    element: E,
    offer: &Entity<RuleOffer>,
    cx: &App,
) -> E {
    let act = |act: fn(&mut RuleOffer, &mut Window, &mut Context<RuleOffer>)| {
        let offer = offer.clone();
        move |window: &mut Window, cx: &mut App| {
            offer.update(cx, |offer, cx| act(offer, window, cx));
        }
    };
    let (make, edit, leave) = (
        act(RuleOffer::make),
        act(RuleOffer::edit),
        act(RuleOffer::leave),
    );
    match &offer.read(cx).phase {
        Phase::Nothing => element,
        Phase::Made => element.on_action(move |_: &NotNow, window, cx| leave(window, cx)),
        Phase::Shown(shown) if shown.form.is_some() => element
            .on_action(move |_: &MakeEditedRule, window, cx| make(window, cx))
            .on_action(move |_: &NotNow, window, cx| leave(window, cx)),
        Phase::Shown(_) => element
            .on_action(move |_: &MakeRule, window, cx| make(window, cx))
            .on_action(move |_: &EditRule, window, cx| edit(window, cx))
            .on_action(move |_: &NotNow, window, cx| leave(window, cx)),
    }
}
