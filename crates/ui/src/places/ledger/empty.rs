use gpui::{App, FocusHandle, IntoElement, Window};
use stacktite_core::MonthRange;
use stacktite_ledger::{CategoryFilter, TransactionFilter};

use super::filtering::Gone;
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

const LEDGER_KEY: &str = if cfg!(target_os = "macos") {
    "\u{2318}2"
} else {
    "Ctrl 2"
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Inside {
    Ledger,
    Account,
    Category,
    Uncategorised,
}

impl Inside {
    pub(super) fn of(filter: &TransactionFilter) -> Self {
        match (filter.account, filter.category) {
            (Some(_), _) => Inside::Account,
            (None, Some(CategoryFilter::In(_))) => Inside::Category,
            (None, Some(CategoryFilter::Uncategorised)) => Inside::Uncategorised,
            (None, None) => Inside::Ledger,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Missing {
    Transactions { in_an_account: bool },
    Ever(Inside),
    InPeriod(MonthRange, Inside),
    MatchesInPeriod(MonthRange),
    Matches,
}

pub(super) fn gone(gone: Gone, focus: &FocusHandle) -> impl IntoElement {
    centred(match gone {
        Gone::Account => EmptyState::new(
            Icon::Accounts,
            "This account has been deleted",
            "It was deleted somewhere else, with its transactions and imports.",
        )
        .action(
            Button::primary("open-accounts", "Open Accounts", focus)
                .key(ACCOUNTS_KEY)
                .on_press(|window, cx| window.dispatch_action(Place::Accounts.open_action(), cx)),
        ),
        Gone::Category => EmptyState::new(
            Icon::LedgerLarge,
            "This category has been deleted",
            "It was deleted somewhere else. Its transactions are still in the Ledger.",
        )
        .action(open_ledger(focus)),
    })
}

fn open_ledger(focus: &FocusHandle) -> Button {
    Button::primary("open-ledger", "Open the Ledger", focus)
        .key(LEDGER_KEY)
        .on_press(|window, cx| window.dispatch_action(Place::Ledger.open_action(), cx))
}

pub(super) fn nothing(
    missing: Missing,
    focus: &FocusHandle,
    show_all_time: Button,
    clear: Button,
) -> impl IntoElement + use<> {
    centred(match missing {
        Missing::Transactions { in_an_account } => no_transactions(in_an_account, focus),
        Missing::Ever(inside) => nothing_ever(inside, focus),
        Missing::InPeriod(period, inside) => EmptyState::new(
            Icon::LedgerLarge,
            format!("No transactions in {}", months::label(period)),
            match inside {
                Inside::Ledger => "There are transactions in other months.",
                Inside::Account => "This account has transactions in other months.",
                Inside::Category => "This category has transactions in other months.",
                Inside::Uncategorised => "Other months have uncategorised transactions.",
            },
        )
        .action(show_all_time),
        Missing::MatchesInPeriod(period) => EmptyState::new(
            Icon::LedgerLarge,
            format!("Nothing matches in {}", months::label(period)),
            "Transactions in other months match.",
        )
        .action(show_all_time)
        .action(clear),
        Missing::Matches => EmptyState::new(
            Icon::LedgerLarge,
            "Nothing matches",
            "No transaction in any month matches everything you asked for.",
        )
        .action(clear),
    })
}

fn no_transactions(in_an_account: bool, focus: &FocusHandle) -> EmptyState {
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
    .action(crate::import_button("import-into-ledger", focus))
}

fn nothing_ever(inside: Inside, focus: &FocusHandle) -> EmptyState {
    let (title, body) = match inside {
        Inside::Ledger | Inside::Account => {
            return no_transactions(inside == Inside::Account, focus);
        }
        Inside::Category => (
            "Nothing in this category yet",
            "Put a transaction in it from the Ledger, and it shows up here.",
        ),
        Inside::Uncategorised => (
            "Nothing is uncategorised",
            "Every transaction has a category or is a transfer.",
        ),
    };
    EmptyState::new(Icon::LedgerLarge, title, body).action(open_ledger(focus))
}

pub(super) fn show_all_time(
    focus: &FocusHandle,
    on_press: impl Fn(&mut Window, &mut App) + 'static,
) -> Button {
    Button::primary("show-all-time", "Show all time", focus).on_press(on_press)
}

pub(super) fn clear_filters(
    focus: &FocusHandle,
    on_press: impl Fn(&mut Window, &mut App) + 'static,
) -> Button {
    Button::quiet("clear-filters", "Clear filters", focus).on_press(on_press)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_places_key_is_its_digit() {
        assert!(ACCOUNTS_KEY.ends_with(&Place::Accounts.digit().to_string()));
        assert!(LEDGER_KEY.ends_with(&Place::Ledger.digit().to_string()));
    }
}
