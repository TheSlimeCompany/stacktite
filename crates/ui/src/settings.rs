// https://app.paper.design/file/01M9KXSZTZJCSFPMXKHQN434RN/p-1-0/aL27

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use gpui::{
    BoxShadow, Context, Entity, EventEmitter, FocusHandle, IntoElement, Pixels, SharedString,
    Subscription, Window, div, point, prelude::*, px,
};
use stacktite_ledger::{Error as LedgerError, ExistingFile, Storage};

use crate::button::{self, Button};
use crate::dialog::{self, ConfirmDialog, ConfirmEvent, Question};
use crate::focus;
use crate::icon::Icon;
use crate::money;
use crate::places::accounts::{error_line, icon_line};
use crate::theme;
use crate::watch::{Freshness, LedgerWatch};
use crate::{FocusNext, FocusPrevious};

const WIDTH: Pixels = px(1120.);
const HEIGHT: Pixels = px(720.);
const NAV: Pixels = px(240.);
const SECTION_GAP: Pixels = px(36.);
const STORAGE_ICON: Pixels = px(36.);
const NARROWEST_TEXT: Pixels = px(180.);

// https://developer.apple.com/documentation/appkit/nssavepanel
// https://learn.microsoft.com/windows/win32/api/shobjidl_core/ne-shobjidl_core-_fileopendialogoptions
const SAVE_DIALOG_ALWAYS_ASKS: bool = cfg!(any(target_os = "macos", target_os = "windows"));

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsEvent {
    Closed,
}

enum Load {
    Loading,
    Loaded(Storage),
    Failed(SharedString),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Copy {
    Idle,
    Choosing,
    Running,
    Done(SharedString),
    Failed(SharedString),
}

pub struct Settings {
    watch: Entity<LedgerWatch>,
    freshness: Freshness,
    storage: Load,
    copy: Copy,
    confirm: Option<Entity<ConfirmDialog>>,
    focus: FocusHandle,
    close_focus: FocusHandle,
    copy_focus: FocusHandle,
    _watch: Subscription,
}

impl EventEmitter<SettingsEvent> for Settings {}

impl Settings {
    pub fn new(watch: Entity<LedgerWatch>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscription = cx.observe(&watch, |settings: &mut Self, watch, cx| {
            if let Some(latest) = watch.read(cx).revision()
                && settings.freshness.changed(latest)
            {
                settings.load(cx);
            }
        });
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let mut settings = Settings {
            watch,
            freshness: Freshness::default(),
            storage: Load::Loading,
            copy: Copy::Idle,
            confirm: None,
            focus,
            close_focus: cx.focus_handle(),
            copy_focus: cx.focus_handle(),
            _watch: subscription,
        };
        if settings.freshness.start() {
            settings.load(cx);
        }
        settings
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let ledger = self.watch.read(cx).ledger().clone();
        cx.spawn(async move |this, cx| {
            let (before, result) = cx
                .background_spawn(async move { (ledger.revision().ok(), ledger.storage()) })
                .await;
            this.update(cx, |settings, cx| {
                let (read_at, storage) = match result {
                    Ok((revision, storage)) => (Some(revision), Load::Loaded(storage)),
                    Err(error) => (
                        before,
                        Load::Failed(
                            format!("Stacktite couldn\u{2019}t read the ledger: {error}.").into(),
                        ),
                    ),
                };
                settings.storage = storage;
                if settings.freshness.loaded(read_at) {
                    settings.load(cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn is_busy(&self) -> bool {
        matches!(self.copy, Copy::Choosing | Copy::Running)
    }

    fn choose_destination(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_busy() {
            return;
        }
        self.copy = Copy::Choosing;
        let ledger = self.watch.read(cx).ledger().clone();
        cx.spawn_in(window, async move |this, cx| {
            let name = cx
                .background_spawn(async move { ledger.backup_file_name() })
                .await;
            let chosen = match name {
                Ok(name) => {
                    let folder = std::env::home_dir().unwrap_or_else(|| PathBuf::from("/"));
                    match cx.update(|_, cx| cx.prompt_for_new_path(&folder, Some(&name))) {
                        Ok(asked) => asked.await.unwrap_or(Ok(None)).map_err(|error| {
                            format!("Stacktite couldn\u{2019}t open the save dialog: {error}.")
                        }),
                        Err(_) => return,
                    }
                }
                Err(error) => Err(failure_message(&error, ExistingFile::Refuse)),
            };
            this.update_in(cx, |settings, window, cx| {
                settings.destination_chosen(chosen, window, cx)
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn destination_chosen(
        &mut self,
        chosen: Result<Option<PathBuf>, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match chosen {
            Ok(Some(to)) if SAVE_DIALOG_ALWAYS_ASKS && to.exists() => {
                self.copy_to(to, ExistingFile::Replace, window, cx)
            }
            Ok(Some(to)) => self.copy_to(to, ExistingFile::Refuse, window, cx),
            Ok(None) => self.show(Copy::Idle, window, cx),
            Err(message) => self.show(Copy::Failed(message.into()), window, cx),
        }
    }

    fn copy_to(
        &mut self,
        to: PathBuf,
        existing: ExistingFile,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.copy = Copy::Running;
        let ledger = self.watch.read(cx).ledger().clone();
        cx.spawn_in(window, async move |this, cx| {
            let (to, result) = cx
                .background_spawn(async move {
                    let result = ledger.back_up(&to, existing);
                    (to, result)
                })
                .await;
            this.update_in(cx, |settings, window, cx| match result {
                Ok(()) => {
                    let place = shown_path(&to, std::env::home_dir().as_deref());
                    settings.show(Copy::Done(format!("Copied to {place}").into()), window, cx)
                }
                Err(LedgerError::BackupFileExists { path }) => {
                    settings.ask_to_replace(path, window, cx)
                }
                Err(error) => settings.show(
                    Copy::Failed(failure_message(&error, existing).into()),
                    window,
                    cx,
                ),
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn ask_to_replace(&mut self, to: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.copy = Copy::Idle;
        let question = Question {
            title: format!("Replace \u{201c}{}\u{201d}?", file_name(&to)).into(),
            body: "The copy takes the place of the file that is there now.\n\
                   It can\u{2019}t be undone."
                .into(),
        };
        let confirm = cx
            .new(|cx| ConfirmDialog::new(question, "Replace file", "Copying\u{2026}", window, cx));
        cx.subscribe_in(
            &confirm,
            window,
            move |settings, _confirm, event, window, cx| {
                settings.confirm = None;
                window.focus(&settings.copy_focus, cx);
                if *event == ConfirmEvent::Confirmed {
                    settings.copy_to(to.clone(), ExistingFile::Replace, window, cx);
                }
                cx.notify();
            },
        )
        .detach();
        self.confirm = Some(confirm);
        cx.notify();
    }

    fn show(&mut self, copy: Copy, window: &mut Window, cx: &mut Context<Self>) {
        self.copy = copy;
        window.focus(&self.copy_focus, cx);
        cx.notify();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if !self.is_busy() {
            cx.emit(SettingsEvent::Closed);
        }
    }

    fn move_focus(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_busy() {
            let order = [self.close_focus.clone(), self.copy_focus.clone()];
            dialog::move_focus(&order, forward, window, cx);
        }
    }

    fn header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let close = cx.entity();
        let close_on_key = close.clone();
        let step = |text: &'static str, colour| div().text_color(colour).child(text);
        div()
            .h(theme::SPACING_TITLE_AREA)
            .flex_none()
            .flex()
            .items_center()
            .gap(theme::SPACING_3)
            .pl(theme::SPACING_6)
            .pr(theme::SPACING_3)
            .border_b_1()
            .border_color(theme::COLOR_HAIRLINE)
            .child(
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .gap(theme::SPACING_2)
                    .child(step("Settings", theme::COLOR_MUTED))
                    .child(step("/", theme::COLOR_FAINT))
                    .child(step("Data", theme::COLOR_INK).font_weight(theme::FONT_WEIGHT_MEDIUM)),
            )
            .child(
                div()
                    .text_size(theme::TEXT_META)
                    .line_height(theme::LEADING_LABEL)
                    .text_color(theme::COLOR_FAINT)
                    .child("esc"),
            )
            .child(
                div()
                    .id("settings-close")
                    .key_context(button::KEY_CONTEXT)
                    .track_focus(focus::control(&self.close_focus, self.is_busy()))
                    .size(theme::SPACING_ICON_BUTTON)
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(theme::RADIUS_MD)
                    .when(self.is_busy(), |close| {
                        close.opacity(theme::OPACITY_DISABLED)
                    })
                    .when(!self.is_busy(), |close| {
                        close
                            .cursor_pointer()
                            .hover(|style| style.bg(theme::COLOR_SURFACE_HOVER))
                    })
                    .focus_visible(|style| {
                        style.shadow(vec![edge(theme::COLOR_ACCENT_TEXT, px(2.))])
                    })
                    .on_click(move |_, _window, cx| {
                        close.update(cx, |settings, cx| settings.close(cx))
                    })
                    .on_action(move |_: &button::Press, _window, cx| {
                        close_on_key.update(cx, |settings, cx| settings.close(cx))
                    })
                    .child(Icon::Close.render(theme::SPACING_ICON, theme::COLOR_MUTED)),
            )
    }

    fn storage(&self) -> impl IntoElement {
        let details = match &self.storage {
            Load::Loading => div().into_any_element(),
            Load::Loaded(storage) => div()
                .child(storage_line(storage, std::env::home_dir().as_deref()))
                .into_any_element(),
            Load::Failed(message) => error_line(message.clone()).into_any_element(),
        };
        card()
            .items_center()
            .gap(theme::SPACING_4)
            .child(
                div()
                    .size(STORAGE_ICON)
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(theme::RADIUS_MD)
                    .bg(theme::COLOR_WELL)
                    .child(Icon::Storage.render(theme::SPACING_ICON, theme::COLOR_INK_2)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(theme::SPACING_1)
                    .child(row_title("Stored on this computer"))
                    .child(
                        div()
                            .min_h(theme::LEADING_CODE)
                            .font_family(theme::FONT_MONO)
                            .text_size(theme::TEXT_CODE)
                            .line_height(theme::LEADING_CODE)
                            .text_color(theme::COLOR_MUTED)
                            .child(details),
                    ),
            )
    }

    fn export(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let copy =
            cx.listener(|settings, _: &(), window, cx| settings.choose_destination(window, cx));
        let label = match self.copy {
            Copy::Running => "Copying\u{2026}",
            _ => "Copy the database file\u{2026}",
        };
        let outcome = match &self.copy {
            Copy::Done(message) => {
                Some(icon_line(Icon::Check, message.clone(), theme::COLOR_INK_2).into_any_element())
            }
            Copy::Failed(message) => Some(error_line(message.clone()).into_any_element()),
            Copy::Idle | Copy::Choosing | Copy::Running => None,
        };
        card()
            .flex_wrap()
            .items_center()
            .gap_x(theme::SPACING_6)
            .gap_y(theme::SPACING_3)
            .child(
                div()
                    .flex_1()
                    .min_w(NARROWEST_TEXT)
                    .flex()
                    .flex_col()
                    .gap(theme::SPACING_1)
                    .child(row_title("Database file"))
                    .child(
                        div()
                            .text_size(theme::TEXT_META)
                            .line_height(theme::LEADING_LABEL)
                            .text_color(theme::COLOR_MUTED)
                            .child(
                                "A complete copy in one file, to keep as a backup. \
                                 Nothing is sent anywhere.",
                            ),
                    )
                    .children(outcome.map(|outcome| div().pt(theme::SPACING_1).child(outcome))),
            )
            .child(
                Button::quiet("copy-the-database", label, &self.copy_focus)
                    .on_surface()
                    .disabled(self.is_busy())
                    .on_press(move |window, cx| copy(&(), window, cx)),
            )
    }
}

impl Render for Settings {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(confirm) = &self.confirm {
            return confirm.clone().into_any_element();
        }
        let page = div()
            .id("settings-page")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .items_center()
            .px(theme::SPACING_12)
            .py(theme::SPACING_8)
            .child(
                div()
                    .w_full()
                    .max_w(theme::CONTAINER_DIALOG)
                    .flex_none()
                    .flex()
                    .flex_col()
                    .gap(SECTION_GAP)
                    .child(section("Storage", self.storage()))
                    .child(section("Export", self.export(cx))),
            );
        let panel = div()
            .id("settings")
            .key_context(dialog::KEY_CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(|settings, _: &dialog::Cancel, _window, cx| settings.close(cx)))
            .on_action(cx.listener(|settings, _: &FocusNext, window, cx| {
                settings.move_focus(true, window, cx)
            }))
            .on_action(cx.listener(|settings, _: &FocusPrevious, window, cx| {
                settings.move_focus(false, window, cx)
            }))
            .w(WIDTH)
            .max_w_full()
            .h(HEIGHT)
            .max_h_full()
            .flex()
            .overflow_hidden()
            .rounded(theme::RADIUS_WINDOW)
            .bg(theme::COLOR_SIDEBAR)
            .shadow(dialog::panel_shadow())
            .child(nav())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(self.header(cx))
                    .child(page),
            );
        dialog::over_window(panel, window).into_any_element()
    }
}

fn nav() -> impl IntoElement {
    div()
        .w(NAV)
        .flex_none()
        .flex()
        .flex_col()
        .gap(theme::SPACING_0_5)
        .p(theme::SPACING_3)
        .rounded_l(theme::RADIUS_WINDOW)
        .bg(theme::COLOR_SURFACE)
        .border_r_1()
        .border_color(theme::COLOR_HAIRLINE)
        .child(
            div()
                .px(theme::SPACING_2)
                .pt(theme::SPACING_3)
                .pb(theme::SPACING_1_5)
                .text_size(theme::TEXT_META)
                .line_height(theme::LEADING_LABEL)
                .text_color(theme::COLOR_FAINT)
                .child("This computer"),
        )
        .child(
            div()
                .h(theme::SPACING_ROW)
                .flex_none()
                .flex()
                .items_center()
                .gap(theme::SPACING_2_5)
                .px(theme::SPACING_2)
                .rounded(theme::RADIUS_MD)
                .bg(theme::COLOR_SURFACE_HOVER)
                .shadow(vec![top_highlight()])
                .child(Icon::Storage.render(theme::SPACING_ICON, theme::COLOR_INK))
                .child(div().font_weight(theme::FONT_WEIGHT_MEDIUM).child("Data")),
        )
}

fn section(title: &'static str, content: impl IntoElement) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .gap(theme::SPACING_3)
        .child(dialog::title(title))
        .child(content)
}

fn card() -> gpui::Div {
    div()
        .flex()
        .px(theme::SPACING_4)
        .py(theme::SPACING_3_5)
        .rounded(theme::RADIUS_LG)
        .bg(theme::COLOR_SURFACE)
        .shadow(vec![top_highlight(), edge(theme::COLOR_HAIRLINE, px(1.))])
}

fn row_title(text: &'static str) -> impl IntoElement {
    div()
        .text_size(theme::TEXT_BODY)
        .line_height(theme::LEADING_BODY)
        .font_family(theme::FONT_SANS)
        .font_weight(theme::FONT_WEIGHT_MEDIUM)
        .text_color(theme::COLOR_INK)
        .child(text)
}

fn top_highlight() -> BoxShadow {
    BoxShadow {
        offset: point(px(0.), px(1.)),
        ..edge(theme::COLOR_HIGHLIGHT, px(0.))
    }
}

fn edge(colour: gpui::Rgba, width: Pixels) -> BoxShadow {
    BoxShadow {
        color: colour.into(),
        offset: point(px(0.), px(0.)),
        blur_radius: px(0.),
        spread_radius: width,
        inset: true,
    }
}

fn storage_line(storage: &Storage, home: Option<&Path>) -> String {
    let rows = if storage.transactions == 1 {
        "row"
    } else {
        "rows"
    };
    let count = money::group(&storage.transactions.to_string());
    let amount = format!("{} \u{b7} {count} {rows}", size(storage.bytes));
    match &storage.file {
        Some(file) => format!("{} \u{b7} {amount}", shown_path(file, home)),
        None => amount,
    }
}

fn size(bytes: u64) -> String {
    let kilobytes = bytes.div_ceil(1_000);
    if kilobytes < 1_000 {
        return format!("{kilobytes} KB");
    }
    let tenths_of_a_megabyte = (bytes + 50_000) / 100_000;
    let (tenths, unit) = if tenths_of_a_megabyte < 10_000 {
        (tenths_of_a_megabyte, "MB")
    } else {
        ((bytes + 50_000_000) / 100_000_000, "GB")
    };
    format!("{}.{} {unit}", tenths / 10, tenths % 10)
}

pub(crate) fn shown_path(path: &Path, home: Option<&Path>) -> String {
    match home.map(|home| path.strip_prefix(home)) {
        Some(Ok(rest)) if cfg!(unix) => Path::new("~").join(rest).display().to_string(),
        _ => path.display().to_string(),
    }
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map_or_else(|| path.display(), |name| Path::new(name).display())
        .to_string()
}

fn failure_message(error: &LedgerError, existing: ExistingFile) -> String {
    let message = match error {
        LedgerError::BackupOntoLedger { path } => format!(
            "\u{201c}{}\u{201d} is part of the ledger itself, so nothing was copied. Choose \
             another name or folder.",
            file_name(path)
        ),
        LedgerError::BackupNotAFile { path } => format!(
            "\u{201c}{}\u{201d} isn\u{2019}t a file, so nothing was copied. Choose another name.",
            file_name(path)
        ),
        LedgerError::BackupNameInUse { beside } => format!(
            "\u{201c}{}\u{201d} in that folder belongs to another database, so nothing was \
             copied. Choose another name or folder.",
            file_name(beside)
        ),
        LedgerError::BackupWrite { source, .. } => match source.kind() {
            ErrorKind::NotFound => "That folder isn\u{2019}t there any more, so nothing was \
                                    copied. Choose another folder."
                .to_owned(),
            ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem => {
                "Stacktite isn\u{2019}t allowed to save in that folder, so nothing was copied. \
                 Choose another folder."
                    .to_owned()
            }
            ErrorKind::StorageFull | ErrorKind::QuotaExceeded => {
                "There isn\u{2019}t enough space for the copy, so nothing was copied. Free some \
                 up or choose another folder."
                    .to_owned()
            }
            _ => {
                format!("Stacktite couldn\u{2019}t save the copy, so nothing was copied: {source}.")
            }
        },
        _ => format!("Stacktite couldn\u{2019}t copy the ledger, so nothing was copied: {error}."),
    };
    match existing {
        ExistingFile::Refuse => message,
        ExistingFile::Replace => {
            format!("{message} The file that was there hasn\u{2019}t changed.")
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io;

    use super::*;

    #[test]
    fn sizes_read_in_the_unit_that_suits_them() {
        for (bytes, shown) in [
            (4_096, "5 KB"),
            (96_000, "96 KB"),
            (999_000, "999 KB"),
            (999_001, "1.0 MB"),
            (4_213_760, "4.2 MB"),
            (999_949_999, "999.9 MB"),
            (999_950_000, "1.0 GB"),
            (12_340_000_000, "12.3 GB"),
        ] {
            assert_eq!(size(bytes), shown, "{bytes}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_path_in_the_home_folder_starts_with_a_tilde() {
        let home = Some(Path::new("/home/sam"));
        for (path, shown) in [
            (
                "/home/sam/.local/share/stacktite/stacktite.db",
                "~/.local/share/stacktite/stacktite.db",
            ),
            ("/home/samantha/copy.db", "/home/samantha/copy.db"),
            ("/media/usb/copy.db", "/media/usb/copy.db"),
        ] {
            assert_eq!(shown_path(Path::new(path), home), shown);
        }
        assert_eq!(shown_path(Path::new("/copy.db"), None), "/copy.db");
    }

    #[test]
    fn the_storage_line_counts_rows_and_leaves_out_a_file_there_is_not() {
        let line = |file: Option<&str>, transactions| {
            let storage = Storage {
                file: file.map(PathBuf::from),
                bytes: 4_213_760,
                transactions,
            };
            storage_line(&storage, None)
        };
        assert_eq!(
            line(Some("/data/stacktite.db"), 1_912),
            "/data/stacktite.db \u{b7} 4.2 MB \u{b7} 1,912 rows"
        );
        assert_eq!(line(None, 1), "4.2 MB \u{b7} 1 row");
    }

    #[test]
    fn every_failure_says_nothing_was_copied_and_reads_as_a_sentence() {
        let path = PathBuf::from("/copies/copy.db");
        let write = |kind: ErrorKind| LedgerError::BackupWrite {
            path: path.clone(),
            source: io::Error::from(kind),
        };
        for error in [
            LedgerError::BackupOntoLedger { path: path.clone() },
            LedgerError::BackupNotAFile { path: path.clone() },
            LedgerError::BackupNameInUse {
                beside: path.clone(),
            },
            write(ErrorKind::NotFound),
            write(ErrorKind::PermissionDenied),
            write(ErrorKind::ReadOnlyFilesystem),
            write(ErrorKind::StorageFull),
            write(ErrorKind::Other),
            LedgerError::BackupStopped,
        ] {
            let message = failure_message(&error, ExistingFile::Refuse);
            assert!(message.contains("nothing was copied"), "{message}");
            assert!(message.ends_with('.'), "{message}");
            assert!(!message.contains(".."), "{message}");
            assert!(!message.contains("/copies"), "{message}");

            let replacing = failure_message(&error, ExistingFile::Replace);
            assert_eq!(
                replacing,
                format!("{message} The file that was there hasn\u{2019}t changed.")
            );
        }
    }

    #[cfg(target_os = "linux")]
    mod in_a_window {
        use gpui::AsyncApp;
        use stacktite_ledger::Ledger;

        use super::*;
        use crate::tests::{Open, in_a_window};

        fn choose(open: &Open, settings: &Entity<Settings>, to: &Path, cx: &mut AsyncApp) {
            open.window
                .update(cx, |_, window, cx| {
                    settings.update(cx, |settings, cx| {
                        settings.copy = Copy::Choosing;
                        settings.destination_chosen(Ok(Some(to.to_owned())), window, cx)
                    })
                })
                .unwrap();
            open.draw(cx);
        }

        async fn finish(open: &Open, settings: &Entity<Settings>, cx: &mut AsyncApp) -> Copy {
            for _ in 0..500 {
                let copy = settings.read_with(cx, |settings, _| settings.copy.clone());
                if copy != Copy::Running {
                    open.draw(cx);
                    return copy;
                }
                let wait = std::time::Duration::from_millis(10);
                cx.background_executor().timer(wait).await;
            }
            panic!("the copy never finished");
        }

        fn asks(settings: &Entity<Settings>, cx: &mut AsyncApp) -> bool {
            settings.read_with(cx, |settings, _| settings.confirm.is_some())
        }

        fn copy_holds_focus(open: &Open, settings: &Entity<Settings>, cx: &mut AsyncApp) -> bool {
            let copy = settings.read_with(cx, |settings, _| settings.copy_focus.clone());
            open.window
                .update(cx, |_, window, _| copy.is_focused(window))
                .unwrap()
        }

        #[test]
        fn a_copy_says_where_it_went() {
            in_a_window(async |open, cx| {
                let folder = tempfile::tempdir().unwrap();
                let to = folder.path().join("copy.db");
                let settings = open.open_settings(cx);

                choose(&open, &settings, &to, cx);
                let copy = finish(&open, &settings, cx).await;

                assert_eq!(
                    copy,
                    Copy::Done(format!("Copied to {}", to.display()).into())
                );
                assert!(copy_holds_focus(&open, &settings, cx));
                Ledger::open(&to).unwrap();
            });
        }

        #[test]
        fn a_failed_copy_says_so() {
            in_a_window(async |open, cx| {
                let folder = tempfile::tempdir().unwrap();
                let settings = open.open_settings(cx);

                choose(&open, &settings, &folder.path().join("gone/copy.db"), cx);
                let copy = finish(&open, &settings, cx).await;

                assert!(
                    matches!(&copy, Copy::Failed(message) if message.contains("nothing was copied")),
                    "{copy:?}"
                );
                assert!(copy_holds_focus(&open, &settings, cx));
            });
        }

        #[test]
        fn settings_waits_for_the_save_dialog_and_the_copy_before_it_closes() {
            in_a_window(async |open, cx| {
                let settings = open.open_settings(cx);
                for busy in [Copy::Choosing, Copy::Running] {
                    settings.update(cx, |settings, cx| {
                        settings.copy = busy;
                        cx.notify();
                    });
                    open.draw(cx);
                    open.press("escape", cx);
                    assert!(open.settings(cx).is_some());
                }

                settings.update(cx, |settings, _| settings.copy = Copy::Idle);
                open.press("escape", cx);
                assert!(open.settings(cx).is_none());
            });
        }

        #[test]
        fn an_existing_file_is_replaced_only_after_a_yes() {
            in_a_window(async |open, cx| {
                let folder = tempfile::tempdir().unwrap();
                let to = folder.path().join("copy.db");
                std::fs::write(&to, "holiday photos").unwrap();
                let settings = open.open_settings(cx);

                choose(&open, &settings, &to, cx);
                assert_eq!(finish(&open, &settings, cx).await, Copy::Idle);
                assert!(asks(&settings, cx));
                open.press("escape", cx);

                assert!(!asks(&settings, cx));
                assert!(open.settings(cx).is_some());
                assert!(copy_holds_focus(&open, &settings, cx));
                assert_eq!(std::fs::read_to_string(&to).unwrap(), "holiday photos");

                choose(&open, &settings, &to, cx);
                finish(&open, &settings, cx).await;
                for key in ["tab", "enter"] {
                    open.press(key, cx);
                }
                assert!(!asks(&settings, cx));
                let copy = finish(&open, &settings, cx).await;

                assert!(matches!(copy, Copy::Done(_)), "{copy:?}");
                Ledger::open(&to).unwrap();
            });
        }

        #[test]
        fn tab_goes_round_close_and_copy() {
            in_a_window(async |open, cx| {
                let settings = open.open_settings(cx);
                let focused = |cx: &mut AsyncApp| {
                    let (close, copy) = settings.read_with(cx, |settings, _| {
                        (settings.close_focus.clone(), settings.copy_focus.clone())
                    });
                    open.window
                        .update(cx, |_, window, _| {
                            (close.is_focused(window), copy.is_focused(window))
                        })
                        .unwrap()
                };
                for expected in [(true, false), (false, true), (true, false)] {
                    open.press("tab", cx);
                    assert_eq!(focused(cx), expected);
                }
                open.press("enter", cx);
                assert!(open.settings(cx).is_none());
            });
        }
    }
}
