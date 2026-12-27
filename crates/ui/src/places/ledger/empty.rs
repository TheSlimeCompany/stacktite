use gpui::{App, FocusHandle, IntoElement, Window};
use stacktite_core::MonthRange;

use crate::button::Button;
use crate::empty_state::EmptyState;
use crate::icon::Icon;
use crate::period::months;
use crate::places::Place;
use crate::places::accounts::centred;

const ACCOUNTS_KEY: &str = if cfg!(target_os = "macos") {
    "\u{2318}4"
} else {
    "Ctrl 4"
};

pub(super) fn account_gone(focus: &FocusHandle) -> impl IntoElement {
    centred(
        EmptyState::new(
            Icon::Accounts,
            "This account has been deleted",
            "It was deleted somewhere else, with its transactions and imports.",
        )
        .action(
            Button::primary("open-accounts", "Open Accounts", focus)
                .key(ACCOUNTS_KEY)
                .on_press(|window, cx| window.dispatch_action(Place::Accounts.open_action(), cx)),
        ),
    )
}

pub(super) fn no_transactions(in_an_account: bool, focus: &FocusHandle) -> impl IntoElement {
    centred(
        EmptyState::new(
            Icon::Import,
            "No transactions yet",
            if in_an_account {
                "Import a CSV export from your bank into this account. The file is read \
                 here and never leaves this computer."
            } else {
                "Import a CSV export from your bank. The file is read here and never \
                 leaves this computer."
            },
        )
        .action(crate::import_button("import-into-ledger", focus)),
    )
}

pub(super) fn nothing_in(
    period: MonthRange,
    in_an_account: bool,
    focus: &FocusHandle,
    show_all_time: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    centred(
        EmptyState::new(
            Icon::LedgerLarge,
            format!("No transactions in {}", months::label(period)),
            if in_an_account {
                "This account has transactions in other months."
            } else {
                "There are transactions in other months."
            },
        )
        .action(Button::primary("show-all-time", "Show all time", focus).on_press(show_all_time)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_accounts_key_is_the_accounts_places_digit() {
        assert!(ACCOUNTS_KEY.ends_with(&Place::Accounts.digit().to_string()));
    }
}
