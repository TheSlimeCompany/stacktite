use gpui::{
    App, Context, Div, Entity, FocusHandle, Focusable, IntoElement, Pixels, SharedString,
    Subscription, Window, div, prelude::*, px,
};
use stacktite_ledger::{
    CategoryId, MAX_RULE_LENGTH, Rule, RuleAction, RuleMatches, RuleWords, RuleWordsError,
};

use super::strip::{Look, earlier_rows, ground, press, small_button};
use super::{FORM_CONTEXT, MAKE_EDITED_KEY, Offer, RuleOffer};
use crate::button;
use crate::category_combobox::{CategoryCombobox, CategoryComboboxEvent, FieldSize};
use crate::focus;
use crate::icon::Icon;
use crate::input::{TextInput, TextInputEvent};
use crate::money;
use crate::places::ledger::editing::UndoLastChange;
use crate::popover::ring;
use crate::sheet::focus_ring;
use crate::theme;

const LABEL_COLUMN: Pixels = px(140.);
const BOX: Pixels = px(14.);
const TICK: Pixels = px(10.);

#[derive(Debug, Clone, PartialEq, Eq)]
enum Count {
    Unknown,
    Known(RuleWords, RuleMatches),
    Refused(SharedString),
}

pub(super) struct Form {
    words: Entity<TextInput>,
    category: Entity<CategoryCombobox>,
    count: Count,
    asked: u64,
    set_earlier: bool,
    earlier_focus: FocusHandle,
    cancel_focus: FocusHandle,
    make_focus: FocusHandle,
    _subscriptions: [Subscription; 2],
}

impl Form {
    pub(super) fn new(offer: &Offer, window: &mut Window, cx: &mut Context<RuleOffer>) -> Self {
        let rule = &offer.rule;
        let words = cx.new(|cx| TextInput::new(window, cx).with_text(rule.words.as_str()));
        let category = cx.new(|cx| {
            let (size, choices) = (FieldSize::ReviewField, offer.choices.clone());
            CategoryCombobox::new(size, choices, Some(rule.category), window, cx).existing_only()
        });
        let subscriptions = [
            cx.subscribe_in(&words, window, |offer, _, event, window, cx| {
                if *event == TextInputEvent::Changed {
                    offer.count(window, cx);
                }
            }),
            cx.subscribe_in(&category, window, RuleOffer::category_event),
        ];
        Form {
            words,
            category,
            count: Count::Known(rule.words.clone(), rule.matches),
            asked: 0,
            set_earlier: true,
            earlier_focus: cx.focus_handle(),
            cancel_focus: cx.focus_handle(),
            make_focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        }
    }

    pub(super) fn focus(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.words.focus_handle(cx), cx);
    }

    pub(super) fn follow(&self, offer: &Offer, cx: &mut App) {
        self.category.update(cx, |category, cx| {
            let chosen = category.current();
            if !offer.choices.iter().any(|choice| Some(choice.id) == chosen) {
                category.set_current(Some(offer.rule.category), cx);
            }
            category.set_choices(offer.choices.clone(), cx);
        });
    }

    pub(super) fn put_typed_back(
        &self,
        words: &RuleWords,
        window: &mut Window,
        cx: &mut App,
    ) -> bool {
        if self.category.read(cx).is_open() {
            return self
                .category
                .update(cx, |category, cx| category.clear_typed(window, cx));
        }
        let typed = self.words.focus_handle(cx).is_focused(window)
            && self.words.read(cx).text() != words.as_str();
        if typed {
            self.words
                .update(cx, |input, cx| input.set_text(words.as_str(), window, cx));
        }
        typed
    }

    pub(super) fn focus_order(&self, cx: &App) -> Vec<FocusHandle> {
        let mut order = vec![self.words.focus_handle(cx), self.category.focus_handle(cx)];
        if self.to_set() > 0 {
            order.push(self.earlier_focus.clone());
        }
        order.extend([self.cancel_focus.clone(), self.make_focus.clone()]);
        order
    }

    pub(super) fn is_typing(&self, window: &Window, cx: &App) -> bool {
        self.words.focus_handle(cx).is_focused(window) || self.category.read(cx).is_open()
    }

    #[cfg(all(test, target_os = "linux"))]
    pub(super) fn counted(&self) -> Option<(usize, usize)> {
        match &self.count {
            Count::Known(_, matches) => Some((matches.matching, matches.to_set)),
            Count::Unknown | Count::Refused(_) => None,
        }
    }

    #[cfg(all(test, target_os = "linux"))]
    pub(super) fn words_typed(&self, cx: &App) -> String {
        self.words.read(cx).text().to_owned()
    }

    fn to_set(&self) -> usize {
        match &self.count {
            Count::Known(_, matches) => matches.to_set,
            Count::Unknown | Count::Refused(_) => 0,
        }
    }

    fn typed(&self, cx: &App) -> Result<RuleWords, RuleWordsError> {
        RuleWords::new(self.words.read(cx).text())
    }

    pub(super) fn wanted(&self, cx: &App) -> Option<(Rule, Option<RuleMatches>)> {
        let words = self.typed(cx).ok()?;
        let matches = match &self.count {
            Count::Known(counted, matches) if *counted == words => *matches,
            _ => return None,
        };
        let rule = Rule {
            words,
            action: RuleAction::Category(self.category.read(cx).current()?),
        };
        Some((rule, self.set_earlier.then_some(matches)))
    }
}

impl RuleOffer {
    fn category_event(
        &mut self,
        category: &Entity<CategoryCombobox>,
        event: &CategoryComboboxEvent<CategoryId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            CategoryComboboxEvent::Chosen(id) => {
                category.update(cx, |category, cx| category.set_current(Some(*id), cx));
            }
            CategoryComboboxEvent::NextUncategorised => {
                if let Some(form) = self.form() {
                    let next = if form.to_set() > 0 {
                        &form.earlier_focus
                    } else {
                        &form.cancel_focus
                    };
                    window.focus(next, cx);
                }
            }
            CategoryComboboxEvent::New(_)
            | CategoryComboboxEvent::Transfer
            | CategoryComboboxEvent::Cancelled => {}
        }
        cx.notify();
    }

    pub(super) fn count(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.counts += 1;
        let asked = self.counts;
        let Some(form) = self.form_mut() else {
            return;
        };
        form.asked = asked;
        let typed = form.typed(cx);
        let refused = typed.is_err();
        form.words.update(cx, |input, cx| {
            if input.is_invalid() != refused {
                input.set_invalid(refused, cx);
            }
        });
        let words = match typed {
            Ok(words) => words,
            Err(error) => {
                form.count = Count::Refused(refusal(error));
                return cx.notify();
            }
        };
        if matches!(form.count, Count::Refused(_)) {
            form.count = Count::Unknown;
        }
        let Some(category) = form.category.read(cx).current() else {
            return;
        };
        let rule = Rule {
            words,
            action: RuleAction::Category(category),
        };
        let counting = rule.words.clone();
        let ledger = self.watch.read(cx).ledger().clone();
        cx.spawn_in(window, async move |this, cx| {
            let counted = cx
                .background_spawn(async move { ledger.count_rule_matches(&rule, None) })
                .await;
            this.update(cx, |offer, cx| {
                let form = offer.form_mut().filter(|form| form.asked == asked);
                if let Some(form) = form {
                    form.count = match counted {
                        Ok((_, matches)) => Count::Known(counting, matches),
                        Err(error) => {
                            Count::Refused(format!("Couldn\u{2019}t count: {error}").into())
                        }
                    };
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn toggle_earlier(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(form) = self.form_mut() {
            form.set_earlier = !form.set_earlier;
            cx.notify();
        }
    }
}

fn refusal(error: RuleWordsError) -> SharedString {
    match error {
        RuleWordsError::Empty => "Type the words to look for".into(),
        RuleWordsError::TooLong { length } => {
            format!("{length} characters, and {MAX_RULE_LENGTH} is the most").into()
        }
    }
}

pub(super) fn render(view: &Entity<RuleOffer>, offer: &Offer, form: &Form) -> Div {
    let row = || div().flex().items_center().gap(theme::SPACING_3);
    let label = |text: &'static str| {
        div()
            .w(LABEL_COLUMN)
            .flex_none()
            .text_color(theme::COLOR_MUTED)
            .child(text)
    };
    let count = match &form.count {
        Count::Unknown => None,
        Count::Known(_, matches) => Some((
            match matches.matching {
                1 => "1 row matches".into(),
                many => format!("{} rows match", money::group(&many.to_string())).into(),
            },
            theme::COLOR_FAINT,
        )),
        Count::Refused(why) => Some((why.clone(), theme::COLOR_BROKEN)),
    };
    let count = count.map(|(text, colour): (SharedString, _)| {
        div()
            .min_w_0()
            .truncate()
            .text_size(theme::TEXT_META)
            .text_color(colour)
            .child(text)
    });
    let earlier = match form.count {
        Count::Known(_, matches) if matches.to_set > 0 => {
            let label = earlier_label(matches, offer.just_set.len());
            Some(check_box(view, form, label))
        }
        _ => None,
    };
    ground()
        .key_context(FORM_CONTEXT)
        .on_action({
            let put_back = press(view, RuleOffer::put_typed_back);
            move |_: &UndoLastChange, window, cx| put_back(window, cx)
        })
        .flex()
        .flex_col()
        .gap(theme::SPACING_3)
        .py(theme::SPACING_4)
        .child(
            row()
                .child(label("When bank text has"))
                .child(
                    div()
                        .w(theme::CONTAINER_FIELD)
                        .flex_none()
                        .child(form.words.clone()),
                )
                .children(count),
        )
        .child(
            row().child(label("Put it in")).child(
                div()
                    .w(theme::CONTAINER_FIELD_SHORT)
                    .flex_none()
                    .child(form.category.clone()),
            ),
        )
        .child(
            row()
                .pt(theme::SPACING_1)
                .child(label(""))
                .child(div().flex_1().min_w_0().flex().children(earlier))
                .child(small_button(
                    "rule-cancel",
                    Look::Bare,
                    "Cancel",
                    Some("esc"),
                    &form.cancel_focus,
                    press(view, RuleOffer::leave),
                ))
                .child(small_button(
                    "rule-make-edited",
                    Look::Raised,
                    "Make the rule",
                    Some(MAKE_EDITED_KEY),
                    &form.make_focus,
                    press(view, RuleOffer::make),
                )),
        )
}

fn check_box(view: &Entity<RuleOffer>, form: &Form, label: SharedString) -> impl IntoElement {
    let toggle = press(view, RuleOffer::toggle_earlier);
    let on_key = toggle.clone();
    let mark = div()
        .size(BOX)
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(theme::RADIUS_SM);
    let mark = if form.set_earlier {
        mark.bg(theme::COLOR_ACCENT)
            .child(Icon::Check.render(TICK, theme::COLOR_ON_ACCENT))
    } else {
        mark.shadow(vec![ring(theme::COLOR_INDICATOR, 1.5, true)])
    };
    div()
        .id("rule-earlier")
        .key_context(button::KEY_CONTEXT)
        .track_focus(focus::control(&form.earlier_focus, false))
        .min_w_0()
        .flex()
        .items_center()
        .gap(theme::SPACING_2)
        .px(theme::SPACING_1)
        .mx(-theme::SPACING_1)
        .rounded(theme::RADIUS_SM)
        .cursor_pointer()
        .focus_visible(|style| style.shadow(vec![focus_ring()]))
        .on_click(move |_, window, cx| toggle(window, cx))
        .on_action(move |_: &button::Press, window, cx| on_key(window, cx))
        .child(mark)
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_color(theme::COLOR_INK_2)
                .child(label),
        )
}

fn earlier_label(matches: RuleMatches, just_set: usize) -> SharedString {
    let earlier = earlier_rows(matches.to_set);
    if matches.to_set + just_set >= matches.matching {
        format!("Also set the {earlier}").into()
    } else {
        format!("Also set {earlier}, not the rest").into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_choice_says_how_many_rows_it_would_set() {
        let said = |matching, to_set, just_set| {
            earlier_label(RuleMatches { matching, to_set }, just_set).to_string()
        };
        assert_eq!(said(8, 7, 1), "Also set the 7 earlier rows");
        assert_eq!(said(2, 1, 1), "Also set the 1 earlier row");
        assert_eq!(said(1_204, 1_200, 4), "Also set the 1,200 earlier rows");
        assert_eq!(said(8, 2, 1), "Also set 2 earlier rows, not the rest");
    }

    #[test]
    fn words_that_cannot_make_a_rule_say_why() {
        assert_eq!(refusal(RuleWordsError::Empty), "Type the words to look for");
        assert_eq!(
            refusal(RuleWordsError::TooLong { length: 215 }),
            "215 characters, and 200 is the most"
        );
    }
}
