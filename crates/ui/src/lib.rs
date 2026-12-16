//! The GPUI desktop app, built on raw GPUI to the stacktite design in Paper
//! (<https://app.paper.design/file/01M9KXSZTZJCSFPMXKHQN434RN/p-1-0>): four places
//! (Home, Ledger, Trends, Accounts), with Review as a sheet over any of them and
//! Review, Import and Settings as actions at the foot of the sidebar.
//!
//! Views read and write only through `stacktite_ledger::Ledger`. Database work runs
//! on the background executor and comes back as small view models. One
//! [`watch::LedgerWatch`] tells every view when the ledger changes, so they
//! reload. Every colour, size, space and font comes from [`theme`], which
//! mirrors the Paper tokens.

pub mod button;
pub mod empty_state;
pub mod icon;
pub mod import_sheet;
pub mod input;
pub mod money;
pub mod places;
pub mod segmented;
pub mod select;
pub mod sidebar;
pub mod theme;
pub mod watch;

use gpui::{
    AnyElement, App, Bounds, Context, Entity, FocusHandle, KeyBinding, SharedString, Subscription,
    Window, WindowBounds, WindowOptions, actions, div, prelude::*, px, size,
};
use stacktite_ledger::Ledger;

use button::Button;
use empty_state::EmptyState;
use icon::Icon;
use import_sheet::{ImportSheet, ImportSheetEvent};
use places::accounts::AccountsView;
use places::ledger::LedgerView;
use places::{OpenAccounts, OpenHome, OpenLedger, OpenTrends, Place};
use sidebar::Sidebar;
use watch::LedgerWatch;

actions!(
    shell,
    [
        /// Moves keyboard focus to the next control (Tab).
        FocusNext,
        /// Moves keyboard focus to the previous control (Shift-Tab).
        FocusPrevious,
        /// Asks for a bank file and opens the import sheet on it (⌘I).
        ImportFile,
    ]
);

/// The import shortcut as a button shows it.
pub const IMPORT_KEY: &str = if cfg!(target_os = "macos") {
    "\u{2318}I"
} else {
    "Ctrl I"
};

/// Opens the main window and runs the app until it quits.
pub fn run(ledger: Ledger) {
    gpui_platform::application().run(move |cx: &mut App| {
        // Without the embedded fonts the app still works, in a fallback face.
        if let Err(err) = theme::load_fonts(cx) {
            eprintln!("stacktite: could not load the embedded fonts: {err:#}");
        }
        bind_all_keys(cx);
        let bounds = Bounds::centered(None, size(px(1200.), px(800.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            |window, cx| cx.new(|cx| Shell::new(ledger, window, cx)),
        )
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}

/// Registers every key binding in the app: the shell's and each component's.
/// [`run`] calls it once at start-up; examples that show a component in a
/// window of their own call it too.
pub fn bind_all_keys(cx: &mut App) {
    bind_keys(cx);
    input::bind_keys(cx);
    button::bind_keys(cx);
    segmented::bind_keys(cx);
    select::bind_keys(cx);
    places::bind_keys(cx);
    places::accounts::bind_keys(cx);
    sidebar::bind_keys(cx);
    import_sheet::bind_keys(cx);
}

/// Tab and Shift-Tab, which GPUI leaves to the app, and ⌘I (Ctrl-I off
/// macOS) to import a file from anywhere.
fn bind_keys(cx: &mut App) {
    let import = if cfg!(target_os = "macos") {
        "cmd-i"
    } else {
        "ctrl-i"
    };
    cx.bind_keys([
        KeyBinding::new("tab", FocusNext, None),
        KeyBinding::new("shift-tab", FocusPrevious, None),
        KeyBinding::new(import, ImportFile, None),
    ]);
}

/// The root view: the sidebar beside the open place, and the import sheet
/// over both while it is open. It sets the theme's ground, ink, face and
/// tabular figures, which every child inherits.
struct Shell {
    watch: Entity<LedgerWatch>,
    /// The import sheet, while it is open.
    import: Option<Entity<ImportSheet>>,
    /// True while the file picker is open, so a second ⌘I doesn't open
    /// another.
    choosing_file: bool,
    /// Why the last import couldn't start, shown in the sidebar's foot.
    import_failure: Option<SharedString>,
    /// The sidebar's "Import a file" action.
    import_focus: FocusHandle,
    /// What had focus when importing started, to give it back when the
    /// sheet closes.
    focus_before_import: Option<FocusHandle>,
    /// The "Import a file" button on the Home and Trends empty states.
    empty_import_focus: FocusHandle,
    /// The Ledger place. It lives as long as the shell, so it keeps the rows
    /// it has read and its scroll position while another place is open.
    ledger: Entity<LedgerView>,
    /// The Accounts place. It lives as long as the shell, so it keeps its
    /// data and any half-filled form while another place is open.
    accounts: Entity<AccountsView>,
    /// Holds focus when nothing inside has it, so the shortcuts and Tab
    /// still reach the shell.
    focus: FocusHandle,
    /// One per sidebar item, in [`Place::ALL`] order.
    nav_focus: [FocusHandle; 4],
    current: Place,
    /// Takes focus back when the focused element leaves the window, such as
    /// a field in a place that has just closed. Without it keys would start
    /// from no element, and the shortcuts and Tab would stop working.
    _refocus: Subscription,
}

impl Shell {
    fn new(ledger: Ledger, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let refocus = cx.on_focus_lost(window, |shell: &mut Shell, window, cx| {
            window.focus(&shell.focus, cx)
        });
        // One watch for every place, so the ledger is checked once a second
        // however many views are open.
        let watch = cx.new(|cx| LedgerWatch::new(ledger, cx));
        Shell {
            ledger: cx.new(|cx| LedgerView::new(watch.clone(), cx)),
            accounts: cx.new(|cx| AccountsView::new(watch.clone(), cx)),
            watch,
            import: None,
            choosing_file: false,
            import_failure: None,
            import_focus: cx.focus_handle(),
            focus_before_import: None,
            empty_import_focus: cx.focus_handle(),
            focus,
            nav_focus: std::array::from_fn(|_| cx.focus_handle()),
            current: Place::FIRST,
            _refocus: refocus,
        }
    }

    /// Asks for a file with the system's picker, then opens the import
    /// sheet on it, from ⌘I, the sidebar's action or an empty state's
    /// button. Does nothing while the sheet or the picker is open.
    fn import_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.import.is_some() || self.choosing_file {
            return;
        }
        self.choosing_file = true;
        self.import_failure = None;
        self.focus_before_import = window.focused(cx);
        let chosen = import_sheet::choose_file(cx);
        cx.spawn_in(window, async move |this, cx| {
            let chosen = chosen.await;
            this.update_in(cx, |shell, window, cx| {
                shell.choosing_file = false;
                match chosen {
                    Ok(Some(path)) => shell.open_sheet(path, window, cx),
                    Ok(None) => {}
                    Err(message) => shell.import_failure = Some(message.into()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn open_sheet(
        &mut self,
        path: std::path::PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let watch = self.watch.clone();
        let sheet = cx.new(|cx| ImportSheet::new(path, watch, window, cx));
        cx.subscribe_in(&sheet, window, |shell, _sheet, event, window, cx| {
            if *event == ImportSheetEvent::Closed {
                shell.import = None;
                // Focus goes back to where importing started from, or the
                // shell, so keys keep working.
                let back = shell
                    .focus_before_import
                    .take()
                    .unwrap_or_else(|| shell.focus.clone());
                window.focus(&back, cx);
                cx.notify();
            }
        })
        .detach();
        self.import = Some(sheet);
    }

    /// Opens `place`, from its shortcut, a click on its sidebar item or ↵ on
    /// it. If a sidebar item has focus, focus moves to the opened place's item,
    /// so a shortcut never leaves the ring on the place just left.
    ///
    /// While the import sheet is open it covers every place, so the place
    /// shortcuts do nothing.
    fn open(&mut self, place: Place, window: &mut Window, cx: &mut Context<Self>) {
        if self.import.is_some() {
            return;
        }
        if self
            .nav_focus
            .iter()
            .any(|handle| handle.is_focused(window))
        {
            window.focus(&self.nav_focus[place.index()], cx);
        }
        if self.current != place {
            self.current = place;
            cx.notify();
        }
    }
}

impl Render for Shell {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .track_focus(&self.focus)
            .on_action(
                cx.listener(|this, _: &OpenHome, window, cx| this.open(Place::Home, window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &OpenLedger, window, cx| {
                    this.open(Place::Ledger, window, cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &OpenTrends, window, cx| {
                    this.open(Place::Trends, window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &OpenAccounts, window, cx| {
                this.open(Place::Accounts, window, cx)
            }))
            .on_action(cx.listener(|this, _: &ImportFile, window, cx| this.import_file(window, cx)))
            .on_action(|_: &FocusNext, window, cx| window.focus_next(cx))
            .on_action(|_: &FocusPrevious, window, cx| window.focus_prev(cx))
            .size_full()
            .relative()
            .flex()
            .bg(theme::COLOR_GROUND)
            .text_color(theme::COLOR_INK)
            .font_family(theme::FONT_SANS)
            .font_weight(theme::FONT_WEIGHT_REGULAR)
            .font_features(theme::font_features())
            .text_size(theme::TEXT_BODY)
            .line_height(theme::LEADING_BODY)
            .child(
                Sidebar::new(
                    self.current,
                    self.nav_focus.clone(),
                    self.import_focus.clone(),
                )
                .import_failure(self.import_failure.clone()),
            )
            .child(main(
                self.current,
                content(
                    self.current,
                    &self.ledger,
                    &self.accounts,
                    &self.empty_import_focus,
                ),
            ))
            .children(self.import.clone())
    }
}

/// The primary "Import a file" button an empty state offers, with its key.
pub(crate) fn import_button(id: &'static str, focus: &FocusHandle) -> Button {
    Button::primary(id, "Import a file", focus)
        .key(IMPORT_KEY)
        .on_press(|window, cx| window.dispatch_action(Box::new(ImportFile), cx))
}

/// The open place: its title area, then its content.
fn main(place: Place, content: AnyElement) -> impl IntoElement {
    div()
        .flex_1()
        .min_w_0()
        .h_full()
        .flex()
        .flex_col()
        .px(theme::SPACING_8)
        .overflow_hidden()
        .child(
            div()
                .h(theme::SPACING_TITLE_AREA)
                .flex_none()
                .flex()
                .items_center()
                .text_size(theme::TEXT_FIGURE)
                .line_height(theme::LEADING_FIGURE)
                .font_weight(theme::FONT_WEIGHT_MEDIUM)
                .child(place.title()),
        )
        .child(content)
}

/// What a place shows below its title. The Ledger and Accounts are their
/// own views. Home and Trends show the empty state until their reports
/// exist, with a button to import a file.
fn content(
    place: Place,
    ledger: &Entity<LedgerView>,
    accounts: &Entity<AccountsView>,
    import_focus: &FocusHandle,
) -> AnyElement {
    let view = match place {
        Place::Ledger => Some(ledger.clone().into_any_element()),
        Place::Accounts => Some(accounts.clone().into_any_element()),
        Place::Home | Place::Trends => None,
    };
    if let Some(view) = view {
        return div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(view)
            .into_any_element();
    }
    let empty = match place {
        Place::Home => Some(EmptyState::new(
            Icon::Import,
            "No transactions yet",
            "Home sums up each month once your bank’s transactions are in Stacktite.",
        )),
        Place::Trends => Some(EmptyState::new(
            Icon::Import,
            "No transactions yet",
            "Trends compares your months once your bank’s transactions are in Stacktite.",
        )),
        Place::Ledger | Place::Accounts => None,
    }
    .map(|empty| empty.action(import_button("import-first-file", import_focus)));
    // Bottom padding the height of the title area, so the empty state sits
    // in the middle of the window rather than of the space under the title,
    // as on the First run screen.
    div()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .pb(theme::SPACING_TITLE_AREA)
        .children(empty)
        .into_any_element()
}
