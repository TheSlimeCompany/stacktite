pub mod accounts;
pub mod ledger;
pub mod not_built;

use gpui::{Action, Div, KeyBinding, actions, div, prelude::*};

use crate::icon::Icon;
use crate::theme;

actions!(
    places,
    [OpenHome, OpenLedger, OpenTrends, OpenAccounts, GoBack,]
);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Place {
    Home,
    Ledger,
    Trends,
    Accounts,
}

impl Place {
    pub const ALL: [Place; 4] = [Place::Home, Place::Ledger, Place::Trends, Place::Accounts];

    pub const FIRST: Place = Place::Home;

    pub fn title(self) -> &'static str {
        match self {
            Place::Home => "Home",
            Place::Ledger => "Ledger",
            Place::Trends => "Trends",
            Place::Accounts => "Accounts",
        }
    }

    pub fn icon(self) -> Icon {
        match self {
            Place::Home => Icon::Home,
            Place::Ledger => Icon::Ledger,
            Place::Trends => Icon::Trends,
            Place::Accounts => Icon::Accounts,
        }
    }

    pub fn digit(self) -> usize {
        self.index() + 1
    }

    pub fn index(self) -> usize {
        Place::ALL
            .iter()
            .position(|place| *place == self)
            .expect("every place is in ALL")
    }

    pub fn below(self) -> Place {
        Place::ALL[(self.index() + 1).min(Place::ALL.len() - 1)]
    }

    pub fn above(self) -> Place {
        Place::ALL[self.index().saturating_sub(1)]
    }

    pub fn open_action(self) -> Box<dyn Action> {
        match self {
            Place::Home => Box::new(OpenHome),
            Place::Ledger => Box::new(OpenLedger),
            Place::Trends => Box::new(OpenTrends),
            Place::Accounts => Box::new(OpenAccounts),
        }
    }
}

pub(crate) fn title_area() -> Div {
    div()
        .h(theme::SPACING_TITLE_AREA)
        .flex_none()
        .flex()
        .items_center()
        .gap(theme::SPACING_3)
        .text_size(theme::TEXT_FIGURE)
        .line_height(theme::LEADING_FIGURE)
        .font_weight(theme::FONT_WEIGHT_MEDIUM)
}

pub fn bind_keys(cx: &mut gpui::App) {
    let macos = cfg!(target_os = "macos");
    cx.bind_keys(key_bindings(macos));
    cx.bind_keys([back_binding(macos)]);
}

fn back_binding(macos: bool) -> KeyBinding {
    KeyBinding::new(if macos { "cmd-[" } else { "ctrl-[" }, GoBack, None)
}

fn key_bindings(macos: bool) -> Vec<KeyBinding> {
    let keys: [&'static str; 4] = if macos {
        ["cmd-1", "cmd-2", "cmd-3", "cmd-4"]
    } else {
        ["ctrl-1", "ctrl-2", "ctrl-3", "ctrl-4"]
    };
    vec![
        KeyBinding::new(keys[0], OpenHome, None),
        KeyBinding::new(keys[1], OpenLedger, None),
        KeyBinding::new(keys[2], OpenTrends, None),
        KeyBinding::new(keys[3], OpenAccounts, None),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn there_are_exactly_four_places_in_sidebar_order() {
        let titles: Vec<_> = Place::ALL.iter().map(|place| place.title()).collect();
        assert_eq!(titles, ["Home", "Ledger", "Trends", "Accounts"]);
    }

    #[test]
    fn the_app_opens_on_home() {
        assert_eq!(Place::FIRST, Place::Home);
    }

    #[test]
    fn shortcut_digits_follow_sidebar_order() {
        let digits: Vec<_> = Place::ALL.iter().map(|place| place.digit()).collect();
        assert_eq!(digits, [1, 2, 3, 4]);
    }

    #[test]
    fn arrows_move_one_place_and_stop_at_the_ends() {
        assert_eq!(Place::Home.below(), Place::Ledger);
        assert_eq!(Place::Trends.below(), Place::Accounts);
        assert_eq!(Place::Accounts.below(), Place::Accounts);
        assert_eq!(Place::Accounts.above(), Place::Trends);
        assert_eq!(Place::Ledger.above(), Place::Home);
        assert_eq!(Place::Home.above(), Place::Home);
    }

    #[test]
    fn each_place_is_bound_to_its_digit_with_the_platform_modifier() {
        for (macos, modifier) in [(true, "cmd"), (false, "ctrl")] {
            let bindings = key_bindings(macos);
            assert_eq!(bindings.len(), Place::ALL.len());
            for (binding, place) in bindings.iter().zip(Place::ALL) {
                let [keystroke] = binding.keystrokes() else {
                    panic!("{} needs one keystroke", place.title());
                };
                let keystroke = keystroke.inner();
                assert_eq!(keystroke.key, place.digit().to_string());
                assert_eq!(keystroke.modifiers.platform, modifier == "cmd");
                assert_eq!(keystroke.modifiers.control, modifier == "ctrl");
                assert!(
                    binding.action().partial_eq(&*place.open_action()),
                    "{} is bound to the wrong action",
                    place.title()
                );
            }
        }
    }

    #[test]
    fn back_is_bound_to_the_left_bracket_with_the_platform_modifier() {
        for macos in [true, false] {
            let binding = back_binding(macos);
            let [keystroke] = binding.keystrokes() else {
                panic!("back needs one keystroke");
            };
            let keystroke = keystroke.inner();
            assert_eq!(keystroke.key, "[");
            assert_eq!(keystroke.modifiers.platform, macos);
            assert_eq!(keystroke.modifiers.control, !macos);
            assert!(binding.action().partial_eq(&GoBack));
        }
    }
}
