// https://app.paper.design/file/01M9KXSZTZJCSFPMXKHQN434RN/p-1-0/aKU2

use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement, SharedString,
    Subscription, Window, div, prelude::*,
};
use stacktite_core::{Account, AccountKind};
use stacktite_ledger::{AccountContents, AccountDetails, AccountId, Error as LedgerError};

use super::form::{self, Draft};
use super::imports::transfers_among;
use super::{
    error_line, field, kind_control, labelled, mark_invalid, opening_balance, status_line,
};
use crate::button::Button;
use crate::dialog::{self, ConfirmDialog, ConfirmEvent, Question};
use crate::input::{TextInput, TextInputEvent};
use crate::money;
use crate::theme;
use crate::watch::{Freshness, LedgerWatch};
use crate::{FocusNext, FocusPrevious};

const CONTENTS_CHANGED: &str = "The account changed while this was open, so nothing was deleted. \
                                Check the counts above.";

const ACCOUNT_CHANGED: &str = "This account was changed somewhere else. Everything you \
                               haven\u{2019}t edited shows its new details.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditAccountEvent {
    Closed,
    Deleted,
    Gone,
}

pub struct EditAccount {
    id: AccountId,
    watch: Entity<LedgerWatch>,
    freshness: Freshness,
    shown: Account,
    contents: Option<AccountContents>,
    name: Entity<TextInput>,
    kind: AccountKind,
    amount: Entity<TextInput>,
    date: Entity<TextInput>,
    errors: form::Errors,
    failure: Option<SharedString>,
    changed_elsewhere: bool,
    writing: bool,
    delete_when_counted: bool,
    confirm: Option<Entity<ConfirmDialog>>,
    focus: FocusHandle,
    kind_focus: FocusHandle,
    delete_focus: FocusHandle,
    cancel_focus: FocusHandle,
    save_focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<EditAccountEvent> for EditAccount {}

impl EditAccount {
    pub fn new(
        id: AccountId,
        account: Account,
        watch: Entity<LedgerWatch>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let draft = Draft::of(&account);
        let currency = account.currency();
        let name = cx.new(|cx| {
            TextInput::new(window, cx)
                .with_placeholder("Joint saver")
                .with_text(&draft.name)
        });
        let amount = cx.new(|cx| {
            let input = TextInput::new(window, cx)
                .with_placeholder(form::amount_placeholder(Some(currency)))
                .with_text(&draft.amount)
                .align_right();
            match form::amount_prefix(currency.code()) {
                Some(prefix) => input.with_prefix(prefix),
                None => input,
            }
        });
        let date = cx.new(|cx| {
            TextInput::new(window, cx)
                .with_placeholder("DD/MM/YYYY")
                .with_text(&draft.date)
        });
        let mut subscriptions = vec![cx.observe_in(&watch, window, |dialog, watch, window, cx| {
            if let Some(latest) = watch.read(cx).revision()
                && dialog.freshness.changed(latest)
            {
                dialog.load(window, cx);
            }
        })];
        for input in [&name, &amount, &date] {
            subscriptions.push(cx.subscribe_in(input, window, Self::on_input_event));
        }
        window.focus(&name.focus_handle(cx), cx);
        let mut dialog = EditAccount {
            id,
            watch,
            freshness: Freshness::default(),
            shown: account,
            contents: None,
            name,
            kind: draft.kind,
            amount,
            date,
            errors: form::Errors::default(),
            failure: None,
            changed_elsewhere: false,
            writing: false,
            delete_when_counted: false,
            confirm: None,
            focus: cx.focus_handle(),
            kind_focus: cx.focus_handle(),
            delete_focus: cx.focus_handle(),
            cancel_focus: cx.focus_handle(),
            save_focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        };
        dialog.reload(window, cx);
        dialog
    }

    fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.freshness.start() {
            self.load(window, cx);
        }
    }

    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ledger = self.watch.read(cx).ledger().clone();
        let id = self.id;
        cx.spawn_in(window, async move |this, cx| {
            let (before, result) = cx
                .background_spawn(
                    async move { (ledger.revision().ok(), ledger.account_details(id)) },
                )
                .await;
            this.update_in(cx, |dialog, window, cx| {
                let read_at = match &result {
                    Ok((revision, _)) => Some(*revision),
                    Err(_) => before,
                };
                let again = dialog.freshness.loaded(read_at);
                if !dialog.writing {
                    dialog.details_read(result.map(|(_, details)| details), window, cx);
                }
                if again {
                    dialog.load(window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn details_read(
        &mut self,
        result: Result<AccountDetails, LedgerError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let details = match result {
            Ok(details) => details,
            Err(LedgerError::UnknownAccount(_)) => {
                cx.emit(EditAccountEvent::Gone);
                return;
            }
            Err(error) => {
                let message: SharedString = format!(
                    "Stacktite couldn\u{2019}t read the account: {error}. Nothing has changed."
                )
                .into();
                self.delete_when_counted = false;
                match &self.confirm {
                    Some(confirm) => confirm.update(cx, |confirm, cx| {
                        confirm.ask_again(message, window, cx);
                    }),
                    None => self.failure = Some(message),
                }
                cx.notify();
                return;
            }
        };
        if details.account != self.shown {
            let draft = self.draft(cx).moved_onto(&self.shown, &details.account);
            self.shown = details.account;
            self.changed_elsewhere = true;
            self.fill(draft, window, cx);
        }
        let recounted = self.contents.replace(details.contents) != Some(details.contents);
        if let Some(confirm) = &self.confirm {
            let question = delete_question(&self.shown, &details.contents);
            confirm.update(cx, |confirm, cx| {
                confirm.set_question(question, cx);
                if recounted || confirm.is_busy() {
                    confirm.ask_again(CONTENTS_CHANGED, window, cx);
                }
            });
        } else if self.delete_when_counted {
            self.ask_to_delete(window, cx);
        }
        cx.notify();
    }

    fn draft(&self, cx: &App) -> Draft {
        Draft {
            name: self.name.read(cx).text().to_owned(),
            kind: self.kind,
            amount: self.amount.read(cx).text().to_owned(),
            date: self.date.read(cx).text().to_owned(),
        }
    }

    fn fill(&mut self, draft: Draft, window: &mut Window, cx: &mut Context<Self>) {
        self.kind = draft.kind;
        for (input, text) in [
            (&self.name, &draft.name),
            (&self.amount, &draft.amount),
            (&self.date, &draft.date),
        ] {
            if input.read(cx).text() != text {
                input.update(cx, |input, cx| input.set_text(text, window, cx));
            }
        }
    }

    fn on_input_event(
        &mut self,
        _input: &Entity<TextInput>,
        event: &TextInputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            TextInputEvent::Submitted => self.save(window, cx),
            TextInputEvent::Changed => self.recheck(cx),
            TextInputEvent::Blurred => {}
        }
    }

    fn recheck(&mut self, cx: &mut Context<Self>) {
        if self.errors.is_empty() {
            return;
        }
        let fresh = self
            .draft(cx)
            .validate(self.shown.currency())
            .err()
            .unwrap_or_default();
        self.errors = self.errors.recheck(fresh);
        self.show_errors(cx);
    }

    fn show_errors(&mut self, cx: &mut Context<Self>) {
        mark_invalid(
            [
                (&self.name, &self.errors.name),
                (&self.amount, &self.errors.amount),
                (&self.date, &self.errors.date),
            ],
            cx,
        );
        cx.notify();
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.writing || self.confirm.is_some() {
            return;
        }
        self.failure = None;
        let edited = match self.draft(cx).validate(self.shown.currency()) {
            Ok(edited) => edited,
            Err(errors) => {
                let first_invalid = [
                    (errors.name.is_some(), &self.name),
                    (errors.amount.is_some(), &self.amount),
                    (errors.date.is_some(), &self.date),
                ]
                .into_iter()
                .find_map(|(invalid, input)| invalid.then(|| input.focus_handle(cx)));
                self.errors = errors;
                self.show_errors(cx);
                if let Some(focus) = first_invalid {
                    window.focus(&focus, cx);
                }
                return;
            }
        };
        self.errors = form::Errors::default();
        self.show_errors(cx);
        if edited == self.shown {
            cx.emit(EditAccountEvent::Closed);
            return;
        }
        self.writing = true;
        let (id, shown) = (self.id, self.shown.clone());
        let write = self.watch.update(cx, |watch, cx| {
            watch.write(move |ledger| ledger.update_account(id, &shown, &edited), cx)
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = write.await;
            this.update_in(cx, |dialog, window, cx| dialog.saved(result, window, cx))
                .ok();
        })
        .detach();
    }

    fn saved(
        &mut self,
        result: Result<(), LedgerError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.writing = false;
        match result {
            Ok(()) => cx.emit(EditAccountEvent::Closed),
            Err(LedgerError::UnknownAccount(_)) => cx.emit(EditAccountEvent::Gone),
            Err(LedgerError::AccountChanged) => self.reload(window, cx),
            Err(error) => match form::duplicate_name_message(&error) {
                Some(message) => {
                    self.errors.name = Some(message);
                    self.show_errors(cx);
                    window.focus(&self.name.focus_handle(cx), cx);
                }
                None => {
                    self.failure = Some(
                        format!(
                            "Stacktite couldn\u{2019}t save the account, so nothing has \
                             changed: {error}."
                        )
                        .into(),
                    );
                }
            },
        }
        cx.notify();
    }

    fn ask_to_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.writing || self.confirm.is_some() {
            return;
        }
        self.failure = None;
        self.delete_when_counted = self.contents.is_none();
        let Some(contents) = self.contents else {
            self.reload(window, cx);
            return;
        };
        let question = delete_question(&self.shown, &contents);
        let confirm = cx.new(|cx| {
            ConfirmDialog::new(question, "Delete account", "Deleting\u{2026}", window, cx)
        });
        cx.subscribe_in(
            &confirm,
            window,
            |dialog, _confirm, event, window, cx| match event {
                ConfirmEvent::Confirmed => dialog.delete(window, cx),
                ConfirmEvent::Cancelled => {
                    dialog.confirm = None;
                    window.focus(&dialog.delete_focus, cx);
                    cx.notify();
                }
            },
        )
        .detach();
        self.confirm = Some(confirm);
        cx.notify();
    }

    fn delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(contents) = self.contents.filter(|_| !self.writing) else {
            return;
        };
        self.writing = true;
        let id = self.id;
        let write = self.watch.update(cx, |watch, cx| {
            watch.write(move |ledger| ledger.delete_account(id, &contents), cx)
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = write.await;
            this.update_in(cx, |dialog, window, cx| dialog.deleted(result, window, cx))
                .ok();
        })
        .detach();
    }

    fn deleted(
        &mut self,
        result: Result<(), LedgerError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.writing = false;
        match result {
            Ok(()) | Err(LedgerError::UnknownAccount(_)) => cx.emit(EditAccountEvent::Deleted),
            Err(LedgerError::AccountContentsChanged) => self.reload(window, cx),
            Err(error) => {
                if let Some(confirm) = &self.confirm {
                    let message = format!(
                        "Stacktite couldn\u{2019}t delete the account, so nothing was deleted: \
                         {error}."
                    );
                    confirm.update(cx, |confirm, cx| confirm.ask_again(message, window, cx));
                }
            }
        }
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        if !self.writing {
            cx.emit(EditAccountEvent::Closed);
        }
    }

    fn set_kind(&mut self, kind: AccountKind, cx: &mut Context<Self>) {
        self.kind = kind;
        cx.notify();
    }

    fn move_focus(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let mut order = vec![
            self.name.focus_handle(cx),
            self.kind_focus.clone(),
            self.amount.focus_handle(cx),
            self.date.focus_handle(cx),
        ];
        if !self.writing {
            order.extend([
                self.delete_focus.clone(),
                self.cancel_focus.clone(),
                self.save_focus.clone(),
            ]);
        }
        dialog::move_focus(&order, forward, window, cx);
    }
}

fn delete_question(account: &Account, contents: &AccountContents) -> Question {
    Question {
        title: format!("Delete \u{201c}{}\u{201d}?", account.name()).into(),
        body: what_goes(
            contents.transactions(),
            contents.imports(),
            contents.transfers(),
            contents.other_sides() + contents.named_by_transfers(),
            contents.named_by_rules(),
        )
        .into(),
    }
}

fn what_goes(
    transactions: usize,
    imports: usize,
    transfers: usize,
    transfers_elsewhere: usize,
    rules: usize,
) -> String {
    let counted = |count: usize, one: &str, many: &str| {
        let noun = if count == 1 { one } else { many };
        (count > 0).then(|| format!("{} {noun}", money::group(&count.to_string())))
    };
    let goes = [
        counted(transactions, "transaction", "transactions"),
        counted(imports, "import", "imports"),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" and ");
    let mut said = if goes.is_empty() {
        "It has no transactions or imports.".to_owned()
    } else {
        format!("This also deletes its {goes}.")
    };
    if let Some(transfers) = transfers_said(transactions, transfers, transfers_elsewhere) {
        said.push_str(&format!(" {transfers}."));
    }
    match rules {
        0 => {}
        1 => said.push_str(
            " 1 rule names this account. It stays and still marks transfers, but names no account.",
        ),
        many => said.push_str(&format!(
            " {} rules name this account. They stay and still mark transfers, but name no account.",
            money::group(&many.to_string())
        )),
    }
    format!("{said}\nIt can\u{2019}t be undone.")
}

fn transfers_said(transactions: usize, transfers: usize, elsewhere: usize) -> Option<String> {
    let going = transfers_among(transactions, transfers);
    let noun = match (&going, elsewhere) {
        (_, 0) => return going,
        (Some(_), _) => "",
        (None, 1) => " transaction",
        (None, _) => " transactions",
    };
    let staying = if elsewhere == 1 {
        format!("1{noun} in another account stays a transfer but no longer shows this account")
    } else {
        format!(
            "{}{noun} in other accounts stay transfers but no longer show this account",
            money::group(&elsewhere.to_string())
        )
    };
    Some(match going {
        Some(going) => format!("{going}, and {staying}"),
        None => staying,
    })
}

impl Render for EditAccount {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(confirm) = &self.confirm {
            return confirm.clone().into_any_element();
        }
        let entity = cx.entity();
        let kind = kind_control(
            "edit-account-kind",
            &self.kind_focus,
            self.kind,
            move |kind, cx| entity.update(cx, |dialog, cx| dialog.set_kind(kind, cx)),
        );
        let save = cx.listener(|dialog, _: &(), window, cx| dialog.save(window, cx));
        let cancel = cx.listener(|dialog, _: &(), _window, cx| dialog.cancel(cx));
        let delete = cx.listener(|dialog, _: &(), window, cx| dialog.ask_to_delete(window, cx));
        let notice = self
            .changed_elsewhere
            .then(|| status_line(ACCOUNT_CHANGED, theme::COLOR_ATTENTION));

        let panel = dialog::panel("edit-account-dialog", &self.focus)
            .gap(theme::SPACING_4)
            .on_action(cx.listener(|dialog, _: &dialog::Cancel, _window, cx| dialog.cancel(cx)))
            .on_action(
                cx.listener(|dialog, _: &dialog::Accept, window, cx| dialog.save(window, cx)),
            )
            .on_action(
                cx.listener(|dialog, _: &FocusNext, window, cx| {
                    dialog.move_focus(true, window, cx)
                }),
            )
            .on_action(cx.listener(|dialog, _: &FocusPrevious, window, cx| {
                dialog.move_focus(false, window, cx)
            }))
            .child(dialog::title("Edit account"))
            .child(field("Name", self.name.clone(), &self.errors.name))
            .child(labelled("Kind", div().flex().child(kind)))
            .child(opening_balance(
                &self.amount,
                &self.date,
                &self.errors,
                "From your statement. Leave both empty to go without one, and the balance is the \
                 sum of its transactions.",
            ))
            .children(notice)
            .children(self.failure.clone().map(error_line))
            .child(
                div()
                    .pt(theme::SPACING_2)
                    .flex()
                    .gap(theme::SPACING_2)
                    .child(
                        Button::quiet_destructive(
                            "edit-account-delete",
                            "Delete account\u{2026}",
                            &self.delete_focus,
                        )
                        .on_surface()
                        .disabled(self.writing)
                        .on_press(move |window, cx| delete(&(), window, cx)),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::quiet("edit-account-cancel", "Cancel", &self.cancel_focus)
                            .on_surface()
                            .key("esc")
                            .disabled(self.writing)
                            .on_press(move |window, cx| cancel(&(), window, cx)),
                    )
                    .child(
                        Button::primary("edit-account-save", "Save changes", &self.save_focus)
                            .on_surface()
                            .key("\u{21b5}")
                            .disabled(self.writing)
                            .on_press(move |window, cx| save(&(), window, cx)),
                    ),
            );
        dialog::over_window(panel, window).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_question_counts_what_goes_and_leaves_out_a_count_of_nothing() {
        let first_line = |transactions, imports| {
            let body = what_goes(transactions, imports, 0, 0, 0);
            let (first, last) = body.split_once('\n').unwrap();
            assert_eq!(last, "It can\u{2019}t be undone.");
            first.to_owned()
        };
        assert_eq!(
            first_line(1_214, 3),
            "This also deletes its 1,214 transactions and 3 imports."
        );
        assert_eq!(
            first_line(1, 1),
            "This also deletes its 1 transaction and 1 import."
        );
        assert_eq!(first_line(2, 0), "This also deletes its 2 transactions.");
        assert_eq!(first_line(0, 2), "This also deletes its 2 imports.");
        assert_eq!(first_line(0, 0), "It has no transactions or imports.");
    }

    #[test]
    fn the_question_says_when_rules_name_the_account_and_what_becomes_of_them() {
        assert_eq!(
            what_goes(2, 0, 0, 1, 1),
            "This also deletes its 2 transactions. 1 transaction in another account stays a \
             transfer but no longer shows this account. 1 rule names this account. It stays and \
             still marks transfers, but names no account.\nIt can\u{2019}t be undone."
        );
        assert_eq!(
            what_goes(0, 0, 0, 0, 3),
            "It has no transactions or imports. 3 rules name this account. They stay and still \
             mark transfers, but name no account.\nIt can\u{2019}t be undone."
        );
    }

    #[test]
    fn the_question_counts_the_transfers_that_go_and_the_ones_that_lose_this_account() {
        let said = |transactions, transfers, elsewhere| {
            let body = what_goes(transactions, 0, transfers, elsewhere, 0);
            let (first, last) = body.split_once('\n').unwrap();
            assert_eq!(last, "It can\u{2019}t be undone.");
            let (_, transfers) = first.split_once(". ").unwrap();
            transfers.to_owned()
        };
        assert_eq!(said(1, 1, 0), "The transaction is a transfer.");
        assert_eq!(said(3, 1, 0), "1 of the transactions is a transfer.");
        assert_eq!(
            said(3, 2, 1),
            "2 of the transactions are transfers, and 1 in another account stays a transfer but \
             no longer shows this account."
        );
        assert_eq!(
            said(9_000, 1_214, 1_100),
            "1,214 of the transactions are transfers, and 1,100 in other accounts stay transfers \
             but no longer show this account."
        );
        assert_eq!(
            said(3, 0, 1),
            "1 transaction in another account stays a transfer but no longer shows this account."
        );
        assert_eq!(
            said(0, 0, 2),
            "2 transactions in other accounts stay transfers but no longer show this account."
        );
    }
}
