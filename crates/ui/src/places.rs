//! The app's four places, Home, Ledger, Trends and Accounts, and the
//! keyboard shortcuts that open them.
//!
//! There are exactly four. A fifth is a design change, not a code decision
//! (the "Nav · four items" board in Paper), so [`Place::ALL`] is the whole list
//! and the tests hold it to four. Review is a sheet that opens over any place,
//! and Import and Settings are actions, so none of them is a place.
//!
//! This module holds what a place is and how the keyboard reaches it. It must
//! not draw anything: the sidebar and the shell do that.

use gpui::{Action, KeyBinding, SharedString, actions};

use crate::icon::Icon;

actions!(
    places,
    [
        /// Opens Home (⌘1, or Ctrl+1 off macOS).
        OpenHome,
        /// Opens the Ledger (⌘2, or Ctrl+2 off macOS).
        OpenLedger,
        /// Opens Trends (⌘3, or Ctrl+3 off macOS).
        OpenTrends,
        /// Opens Accounts (⌘4, or Ctrl+4 off macOS).
        OpenAccounts,
    ]
);

/// One of the app's four places, in the order the sidebar lists them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Place {
    Home,
    Ledger,
    Trends,
    Accounts,
}

impl Place {
    /// Every place, in sidebar order. The shortcut digit is the position here plus one.
    pub const ALL: [Place; 4] = [Place::Home, Place::Ledger, Place::Trends, Place::Accounts];

    /// The place the app opens on.
    pub const FIRST: Place = Place::Home;

    /// The place's name, as the sidebar and the title area show it.
    pub fn title(self) -> &'static str {
        match self {
            Place::Home => "Home",
            Place::Ledger => "Ledger",
            Place::Trends => "Trends",
            Place::Accounts => "Accounts",
        }
    }

    /// The place's icon in the sidebar.
    pub fn icon(self) -> Icon {
        match self {
            Place::Home => Icon::Home,
            Place::Ledger => Icon::Ledger,
            Place::Trends => Icon::Trends,
            Place::Accounts => Icon::Accounts,
        }
    }

    /// The digit of the place's shortcut, 1 to 4.
    pub fn digit(self) -> usize {
        self.index() + 1
    }

    /// The place's position in [`Place::ALL`].
    pub fn index(self) -> usize {
        Place::ALL
            .iter()
            .position(|place| *place == self)
            .expect("every place is in ALL")
    }

    /// The place below this one in the sidebar, or this one if it is the last.
    /// ↓ moves keyboard focus here; it stops at the end rather than wrapping.
    pub fn below(self) -> Place {
        Place::ALL[(self.index() + 1).min(Place::ALL.len() - 1)]
    }

    /// The place above this one in the sidebar, or this one if it is the first.
    pub fn above(self) -> Place {
        Place::ALL[self.index().saturating_sub(1)]
    }

    /// The shortcut as the sidebar shows it: "⌘1" on macOS, "Ctrl+1" elsewhere.
    pub fn shortcut_label(self) -> SharedString {
        shortcut_label(self, cfg!(target_os = "macos"))
    }

    /// The action that opens this place.
    pub fn open_action(self) -> Box<dyn Action> {
        match self {
            Place::Home => Box::new(OpenHome),
            Place::Ledger => Box::new(OpenLedger),
            Place::Trends => Box::new(OpenTrends),
            Place::Accounts => Box::new(OpenAccounts),
        }
    }
}

/// The shortcut label for `place`, on macOS or off it.
fn shortcut_label(place: Place, macos: bool) -> SharedString {
    if macos {
        format!("⌘{}", place.digit()).into()
    } else {
        format!("Ctrl+{}", place.digit()).into()
    }
}

/// Registers the shortcuts that open each place. Call it once at start-up.
///
/// They are bound in no key context, so they work wherever focus is,
/// including inside a text input, which binds no digits.
pub fn bind_keys(cx: &mut gpui::App) {
    cx.bind_keys(key_bindings(cfg!(target_os = "macos")));
}

/// ⌘1–⌘4 on macOS, Ctrl+1–4 elsewhere, one per place in sidebar order.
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
    fn shortcuts_read_as_command_on_macos_and_ctrl_elsewhere() {
        assert_eq!(shortcut_label(Place::Home, true), "⌘1");
        assert_eq!(shortcut_label(Place::Accounts, true), "⌘4");
        assert_eq!(shortcut_label(Place::Ledger, false), "Ctrl+2");
        assert_eq!(shortcut_label(Place::Trends, false), "Ctrl+3");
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
}
