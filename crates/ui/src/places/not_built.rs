use gpui::{Context, Entity, FocusHandle, SharedString, Subscription, Window, div, prelude::*};

use super::accounts::centred;
use super::ledger::failed;
use super::{OpenLedger, Place};
use crate::button::Button;
use crate::empty_state::EmptyState;
use crate::icon::Icon;
use crate::watch::{Freshness, LedgerWatch};

const LEDGER_KEY: &str = if cfg!(target_os = "macos") {
    "\u{2318}2"
} else {
    "Ctrl 2"
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Next {
    Import,
    OpenLedger,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Shown {
    icon: Icon,
    title: &'static str,
    body: &'static str,
    next: Next,
}

fn shown(place: Place, has_transactions: bool) -> Option<Shown> {
    let shown = match (place, has_transactions) {
        (Place::Home, false) => Shown {
            icon: Icon::Import,
            title: "No transactions yet",
            body: "Home sums up each month once your bank\u{2019}s transactions are in Stacktite.",
            next: Next::Import,
        },
        (Place::Trends, false) => Shown {
            icon: Icon::Import,
            title: "No transactions yet",
            body: "Trends compares your months once your bank\u{2019}s transactions are in \
                   Stacktite.",
            next: Next::Import,
        },
        (Place::Home, true) => Shown {
            icon: Icon::LedgerLarge,
            title: "Nothing on Home yet",
            body: "Home will sum up each month in a later release. Your transactions are in \
                   the Ledger.",
            next: Next::OpenLedger,
        },
        (Place::Trends, true) => Shown {
            icon: Icon::LedgerLarge,
            title: "Nothing in Trends yet",
            body: "Trends will compare your months in a later release. Your transactions are \
                   in the Ledger.",
            next: Next::OpenLedger,
        },
        (Place::Ledger | Place::Accounts, _) => return None,
    };
    Some(shown)
}

enum Load {
    Loading,
    Loaded(bool),
    Failed(SharedString),
}

pub struct NotBuiltView {
    watch: Entity<LedgerWatch>,
    place: Place,
    load: Load,
    freshness: Freshness,
    action_focus: FocusHandle,
    _watch: Subscription,
}

impl NotBuiltView {
    pub fn new(watch: Entity<LedgerWatch>, place: Place, cx: &mut Context<Self>) -> Self {
        let subscription = cx.observe(&watch, |view: &mut Self, watch, cx| {
            if let Some(latest) = watch.read(cx).revision()
                && view.freshness.changed(latest)
            {
                view.load(cx);
            }
        });
        let mut view = NotBuiltView {
            watch,
            place,
            load: Load::Loading,
            freshness: Freshness::default(),
            action_focus: cx.focus_handle(),
            _watch: subscription,
        };
        if view.freshness.start() {
            view.load(cx);
        }
        view
    }

    pub fn show(&mut self, place: Place, cx: &mut Context<Self>) {
        if self.place != place {
            self.place = place;
            cx.notify();
        }
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let ledger = self.watch.read(cx).ledger().clone();
        cx.spawn(async move |this, cx| {
            let (before, result) = cx
                .background_spawn(async move {
                    let before = ledger.revision().ok();
                    (before, ledger.has_transactions())
                })
                .await;
            this.update(cx, |view, cx| {
                let (read_at, load) = match result {
                    Ok((revision, any)) => (Some(revision), Load::Loaded(any)),
                    Err(error) => (before, Load::Failed(error.to_string().into())),
                };
                let again = view.freshness.loaded(read_at);
                view.load = load;
                cx.notify();
                if again {
                    view.load(cx);
                }
            })
            .ok();
        })
        .detach();
    }
}

impl Render for NotBuiltView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let content = match &self.load {
            Load::Loading => None,
            Load::Failed(message) => Some(failed(message.clone()).into_any_element()),
            Load::Loaded(any) => shown(self.place, *any).map(|shown| {
                let action = match shown.next {
                    Next::Import => crate::import_button("import-first-file", &self.action_focus),
                    Next::OpenLedger => {
                        Button::primary("open-the-ledger", "Open the Ledger", &self.action_focus)
                            .key(LEDGER_KEY)
                            .on_press(|window, cx| window.dispatch_action(Box::new(OpenLedger), cx))
                    }
                };
                centred(EmptyState::new(shown.icon, shown.title, shown.body).action(action))
                    .into_any_element()
            }),
        };
        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .children(content)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn with_no_transactions_home_and_trends_offer_an_import() {
        for place in [Place::Home, Place::Trends] {
            let shown = shown(place, false).unwrap();
            assert_eq!(shown.title, "No transactions yet");
            assert_eq!(shown.icon, Icon::Import);
            assert_eq!(shown.next, Next::Import);
        }
    }

    #[test]
    fn with_transactions_home_and_trends_point_to_the_ledger_instead() {
        for (place, title) in [
            (Place::Home, "Nothing on Home yet"),
            (Place::Trends, "Nothing in Trends yet"),
        ] {
            let shown = shown(place, true).unwrap();
            assert_eq!(shown.title, title);
            assert_eq!(shown.icon, Icon::LedgerLarge);
            assert_eq!(shown.next, Next::OpenLedger);
            assert!(shown.body.ends_with("Your transactions are in the Ledger."));
            assert!(!shown.body.contains("once your bank"));
        }
    }

    #[test]
    fn each_place_says_what_it_will_do() {
        assert!(
            shown(Place::Home, false)
                .unwrap()
                .body
                .starts_with("Home sums up each month")
        );
        assert!(
            shown(Place::Home, true)
                .unwrap()
                .body
                .starts_with("Home will sum up each month")
        );
        assert!(
            shown(Place::Trends, false)
                .unwrap()
                .body
                .starts_with("Trends compares your months")
        );
        assert!(
            shown(Place::Trends, true)
                .unwrap()
                .body
                .starts_with("Trends will compare your months")
        );
    }

    #[test]
    fn the_ledger_and_accounts_have_their_own_empty_states() {
        for any in [false, true] {
            assert_eq!(shown(Place::Ledger, any), None);
            assert_eq!(shown(Place::Accounts, any), None);
        }
    }

    #[test]
    fn the_ledger_key_is_the_ledger_places_digit() {
        assert!(LEDGER_KEY.ends_with(&Place::Ledger.digit().to_string()));
    }
}
