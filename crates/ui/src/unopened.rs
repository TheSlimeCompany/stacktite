// https://app.paper.design/file/01M9KXSZTZJCSFPMXKHQN434RN/p-1-0/aLKT

use std::path::Path;

use gpui::{Context, FocusHandle, SharedString, Window, prelude::*};
use stacktite_ledger::{Error as LedgerError, OpenFailure};

use crate::empty_state::EmptyState;
use crate::icon::Icon;
use crate::settings::shown_path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unopened {
    icon: Icon,
    title: &'static str,
    body: &'static str,
    place: Option<SharedString>,
}

impl Unopened {
    pub fn no_home_folder() -> Self {
        Unopened {
            icon: Icon::Storage,
            title: "Stacktite can\u{2019}t find your home folder",
            body: "That\u{2019}s where it keeps your data. Check that your user account has a home \
                   folder, then open Stacktite again.",
            place: None,
        }
    }

    pub fn ledger(file: &Path, error: &LedgerError) -> Self {
        let home = std::env::home_dir();
        let failure = error.open_failure();
        let place = match (failure, error) {
            (OpenFailure::NewerSchema, _) => None,
            (_, LedgerError::CreateDir { path, .. }) => Some(path.as_path()),
            _ => Some(file),
        };
        let icon = match failure {
            OpenFailure::NewerSchema => Icon::Restart,
            _ => Icon::Storage,
        };
        let (title, body) = words(failure);
        Unopened {
            icon,
            title,
            body,
            place: place.map(|place| shown_path(place, home.as_deref()).into()),
        }
    }

    fn message(&self) -> EmptyState {
        let message = EmptyState::new(self.icon, self.title, self.body);
        match &self.place {
            Some(place) => message.place(place.clone()),
            None => message,
        }
    }
}

fn words(failure: OpenFailure) -> (&'static str, &'static str) {
    match failure {
        OpenFailure::NewerSchema => (
            "Stacktite needs updating",
            "A newer version has upgraded your data, and this one can\u{2019}t read it. Update \
             Stacktite, then open it again. Your data hasn\u{2019}t been changed.",
        ),
        OpenFailure::NoDirectory => (
            "Stacktite can\u{2019}t create its data folder",
            "It may not be allowed to write there, or something else may be in the way. Check \
             the place below, then open Stacktite again.",
        ),
        OpenFailure::NoAccess => (
            "Stacktite can\u{2019}t open its data file",
            "It may not be allowed to use the file or its folder. Check their permissions, then \
             open Stacktite again.",
        ),
        OpenFailure::InUse => (
            "Something else is using your data",
            "Another program kept the file locked. Close it or let it finish, then open Stacktite \
             again. Nothing you saved was lost.",
        ),
        OpenFailure::DiskFull => (
            "Your disk is full",
            "Stacktite needs some free space to open your data. Make room on the disk, then open \
             Stacktite again. Nothing you saved was lost.",
        ),
        OpenFailure::Unreadable => (
            "Stacktite can\u{2019}t read its data file",
            "The file is damaged, or it isn\u{2019}t a Stacktite file. Keep it, as your data may \
             still be in it, and keep any copies you\u{2019}ve made.",
        ),
        OpenFailure::UnusableDisk => (
            "Stacktite can\u{2019}t use the disk your data is on",
            "The disk may be failing or disconnected, or it may be a network drive, which \
             Stacktite can\u{2019}t use. Check the disk, then open Stacktite again.",
        ),
        OpenFailure::Unexpected => (
            "Stacktite couldn\u{2019}t open your data",
            "Something unexpected went wrong. Keep the file, as your data may still be in it. \
             Start Stacktite from a terminal to see the error.",
        ),
    }
}

pub(crate) struct UnopenedView {
    unopened: Unopened,
    quit_focus: FocusHandle,
}

impl UnopenedView {
    pub(crate) fn new(unopened: Unopened, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let quit_focus = cx.focus_handle();
        window.focus(&quit_focus, cx);
        UnopenedView {
            unopened,
            quit_focus,
        }
    }
}

impl Render for UnopenedView {
    fn render(&mut self, window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        crate::only_quit(
            crate::ground(),
            self.unopened.message(),
            &self.quit_focus,
            window,
        )
    }
}

#[cfg(test)]
mod tests {
    use std::io;
    use std::path::PathBuf;

    use super::*;

    const FILE: &str = "/data/stacktite/stacktite.db";

    const ALL: [OpenFailure; 8] = [
        OpenFailure::NewerSchema,
        OpenFailure::NoDirectory,
        OpenFailure::NoAccess,
        OpenFailure::InUse,
        OpenFailure::DiskFull,
        OpenFailure::Unreadable,
        OpenFailure::UnusableDisk,
        OpenFailure::Unexpected,
    ];

    #[test]
    fn every_failure_is_told_in_plain_words_and_never_asks_to_delete_the_file() {
        let home = Unopened::no_home_folder();
        for (title, body) in ALL.map(words).into_iter().chain([(home.title, home.body)]) {
            assert!(!title.ends_with('.'), "{title}");
            assert!(body.ends_with('.'), "{body}");
            let said = format!("{title} {body}").to_lowercase();
            for word in ["sqlite", "database", "schema", "wal", "delete", "remove"] {
                assert!(!said.contains(word), "{said}");
            }
        }
    }

    #[test]
    fn the_data_is_only_called_unchanged_when_no_migration_can_have_run() {
        for failure in ALL {
            assert_eq!(
                words(failure).1.contains("hasn\u{2019}t been changed"),
                failure == OpenFailure::NewerSchema,
                "{failure:?}"
            );
        }
    }

    #[test]
    fn the_place_to_look_at_is_the_file_or_the_folder_that_could_not_be_created() {
        let place = |error: LedgerError| Unopened::ledger(Path::new(FILE), &error).place;
        assert_eq!(
            place(LedgerError::NotWal("delete".to_owned())).as_deref(),
            Some(FILE)
        );
        assert_eq!(
            place(LedgerError::CreateDir {
                path: PathBuf::from("/data/stacktite"),
                source: io::Error::from(io::ErrorKind::PermissionDenied),
            })
            .as_deref(),
            Some("/data/stacktite")
        );
        assert_eq!(
            place(LedgerError::SchemaTooNew {
                found: 9,
                supported: 8
            }),
            None
        );
    }

    #[cfg(target_os = "linux")]
    mod in_a_window {
        use std::time::Duration;

        use gpui::{
            AnyWindowHandle, AsyncApp, Keystroke, MouseButton, MouseDownEvent, MouseUpEvent,
            PlatformInput, WindowOptions, point, px,
        };

        use super::*;

        fn quits_after(act: impl FnOnce(AnyWindowHandle, &mut AsyncApp) + 'static) {
            gpui_platform::headless().run(|cx| {
                crate::bind_all_keys(cx);
                cx.spawn(async move |cx| {
                    let opening = cx.update(|cx| {
                        cx.open_window(WindowOptions::default(), |window, cx| {
                            cx.new(|cx| UnopenedView::new(Unopened::no_home_folder(), window, cx))
                        })
                    });
                    let window: AnyWindowHandle = opening.await.unwrap().into();
                    window
                        .update(cx, |_, window, cx| window.draw(cx).clear(cx))
                        .unwrap();
                    act(window, cx);
                    cx.background_executor().timer(Duration::from_secs(5)).await;
                    panic!("the app is still running");
                })
                .detach();
            });
        }

        fn press(window: AnyWindowHandle, key: &'static str, cx: &mut AsyncApp) {
            let keystroke = Keystroke::parse(key).unwrap();
            window
                .update(cx, |_, window, cx| {
                    window.dispatch_keystroke(keystroke, cx);
                    window.draw(cx).clear(cx);
                })
                .unwrap();
        }

        #[test]
        fn enter_quits_from_the_start() {
            quits_after(|window, cx| press(window, "enter", cx));
        }

        #[test]
        fn enter_still_quits_after_a_click_on_the_background() {
            quits_after(|window, cx| {
                let position = point(px(200.), px(200.));
                let button = MouseButton::Left;
                let down = MouseDownEvent {
                    button,
                    position,
                    click_count: 1,
                    ..MouseDownEvent::default()
                };
                let up = MouseUpEvent {
                    button,
                    position,
                    click_count: 1,
                    ..MouseUpEvent::default()
                };
                window
                    .update(cx, |_, window, cx| {
                        window.dispatch_event(PlatformInput::MouseDown(down), cx);
                        window.dispatch_event(PlatformInput::MouseUp(up), cx);
                        window.draw(cx).clear(cx);
                    })
                    .unwrap();
                press(window, "enter", cx);
            });
        }

        #[test]
        fn tab_never_leaves_the_quit_button() {
            quits_after(|window, cx| {
                for key in ["tab", "shift-tab", "tab", "space"] {
                    press(window, key, cx);
                }
            });
        }
    }
}
