// https://app.paper.design/file/01M9KXSZTZJCSFPMXKHQN434RN/p-1-0

pub mod button;
pub mod dialog;
pub mod empty_state;
mod focus;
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
mod window_frame;

use gpui::{
    AnyElement, AnyView, App, Bounds, Context, Entity, FocusHandle, KeyBinding, SharedString,
    Subscription, Window, actions, div, prelude::*, px, size,
};
use stacktite_ledger::Ledger;

use button::Button;
use import_sheet::{ImportSheet, ImportSheetEvent};
use places::accounts::{AccountOpened, AccountsView};
use places::ledger::{AccountDeleted, Drill, LedgerView};
use places::not_built::NotBuiltView;
use places::{GoBack, OpenAccounts, OpenHome, OpenLedger, OpenTrends, Place};
use sidebar::Sidebar;
use watch::LedgerWatch;
use window_frame::TitleStrip;

actions!(shell, [FocusNext, FocusPrevious, ImportFile,]);

pub const IMPORT_KEY: &str = if cfg!(target_os = "macos") {
    "\u{2318}I"
} else {
    "Ctrl I"
};

pub fn run(ledger: Ledger) {
    gpui_platform::application().run(move |cx: &mut App| {
        if let Err(err) = theme::load_fonts(cx) {
            eprintln!("stacktite: could not load the embedded fonts: {err:#}");
        }
        bind_all_keys(cx);
        let bounds = Bounds::centered(None, size(px(1200.), px(800.)), cx);
        cx.open_window(window_frame::options(bounds), |window, cx| {
            window_frame::hide_system_controls(window);
            cx.new(|cx| Shell::new(ledger, window, cx))
        })
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}

pub fn bind_all_keys(cx: &mut App) {
    bind_keys(cx);
    input::bind_keys(cx);
    button::bind_keys(cx);
    segmented::bind_keys(cx);
    select::bind_keys(cx);
    places::bind_keys(cx);
    places::accounts::bind_keys(cx);
    sidebar::bind_keys(cx);
    dialog::bind_keys(cx);
    import_sheet::bind_keys(cx);
}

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

struct Shell {
    watch: Entity<LedgerWatch>,
    import: Option<Entity<ImportSheet>>,
    choosing_file: bool,
    import_failure: Option<SharedString>,
    import_focus: FocusHandle,
    focus_before_import: Option<FocusHandle>,
    ledger: Entity<LedgerView>,
    drilled: Option<Entity<LedgerView>>,
    accounts: Entity<AccountsView>,
    not_built: Entity<NotBuiltView>,
    focus: FocusHandle,
    nav_focus: [FocusHandle; 4],
    current: Place,
    _refocus: Subscription,
    _account_opened: Subscription,
}

impl Shell {
    fn new(ledger: Ledger, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let refocus = cx.on_focus_lost(window, |shell: &mut Shell, window, cx| {
            window.focus(&shell.focus, cx)
        });
        let watch = cx.new(|cx| LedgerWatch::new(ledger, cx));
        let accounts = cx.new(|cx| AccountsView::new(watch.clone(), cx));
        let account_opened = cx.subscribe_in(
            &accounts,
            window,
            |shell: &mut Shell, _, opened: &AccountOpened, window, cx| {
                shell.drill(Drill::from_account(opened, Place::Accounts), window, cx)
            },
        );
        Shell {
            ledger: cx.new(|cx| LedgerView::new(watch.clone(), cx)),
            drilled: None,
            accounts,
            not_built: cx.new(|cx| NotBuiltView::new(watch.clone(), Place::FIRST, cx)),
            watch,
            import: None,
            choosing_file: false,
            import_failure: None,
            import_focus: cx.focus_handle(),
            focus_before_import: None,
            focus,
            nav_focus: std::array::from_fn(|_| cx.focus_handle()),
            current: Place::FIRST,
            _refocus: refocus,
            _account_opened: account_opened,
        }
    }

    fn dialog(&self, cx: &App) -> Option<AnyView> {
        self.drilled.as_ref()?.read(cx).dialog()
    }

    fn is_covered(&self, cx: &App) -> bool {
        self.import.is_some() || self.dialog(cx).is_some()
    }

    fn import_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_covered(cx) || self.choosing_file {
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
        if self.dialog(cx).is_some() {
            self.focus_before_import = window.focused(cx);
        }
        let watch = self.watch.clone();
        let sheet = cx.new(|cx| ImportSheet::new(path, watch, window, cx));
        cx.subscribe_in(&sheet, window, |shell, _sheet, event, window, cx| {
            if *event == ImportSheetEvent::Closed {
                shell.import = None;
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

    fn open(&mut self, place: Place, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_covered(cx) {
            return;
        }
        if self
            .nav_focus
            .iter()
            .any(|handle| handle.is_focused(window))
        {
            window.focus(&self.nav_focus[place.index()], cx);
        }
        let cleared = self.drilled.take().is_some();
        if self.current != place {
            self.current = place;
            self.not_built.update(cx, |view, cx| view.show(place, cx));
            cx.notify();
        } else if cleared {
            cx.notify();
        }
    }

    fn drill(&mut self, drill: Drill, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_covered(cx) {
            return;
        }
        let watch = self.watch.clone();
        let view = cx.new(|cx| LedgerView::drilled(watch, drill, cx));
        cx.subscribe_in(
            &view,
            window,
            |shell, _view, deleted: &AccountDeleted, window, cx| {
                shell.open(Place::Accounts, window, cx);
                shell
                    .accounts
                    .update(cx, |view, cx| view.focus_beside(deleted.0, window, cx));
            },
        )
        .detach();
        self.drilled = Some(view);
        self.current = Place::Ledger;
        cx.notify();
    }

    fn go_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_covered(cx) {
            return;
        }
        let Some(drill) = self
            .drilled
            .as_ref()
            .and_then(|view| view.read(cx).drill().cloned())
        else {
            return;
        };
        self.open(drill.from, window, cx);
        if drill.from == Place::Accounts {
            self.accounts
                .update(cx, |view, cx| view.focus_account(drill.account, window, cx));
        }
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let dialog = self.dialog(cx);
        let sheet_top = self.is_covered(cx).then_some(import_sheet::ABOVE_SHEET);
        let title_strip = || TitleStrip::new().above_sheet(sheet_top);
        let ledger = self.drilled.as_ref().unwrap_or(&self.ledger);
        let content = div()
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
            .on_action(cx.listener(|this, _: &GoBack, window, cx| this.go_back(window, cx)))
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
            .when(sheet_top.is_none(), |content| content.child(title_strip()))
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
                content(self.current, ledger, &self.accounts, &self.not_built),
            ))
            .children(dialog)
            .children(self.import.clone())
            .when(sheet_top.is_some(), |content| content.child(title_strip()))
            .child(window_frame::controls(
                sheet_top.is_some(),
                window.window_controls(),
            ));
        window_frame::frame(content, window)
    }
}

pub(crate) fn import_button(id: &'static str, focus: &FocusHandle) -> Button {
    Button::primary(id, "Import a file", focus)
        .key(IMPORT_KEY)
        .on_press(|window, cx| window.dispatch_action(Box::new(ImportFile), cx))
}

fn main(place: Place, content: AnyElement) -> impl IntoElement {
    div()
        .flex_1()
        .min_w_0()
        .h_full()
        .flex()
        .flex_col()
        .px(theme::SPACING_8)
        .overflow_hidden()
        .when(place != Place::Ledger, |main| {
            main.child(places::title_area().child(place.title()))
        })
        .child(content)
}

fn content(
    place: Place,
    ledger: &Entity<LedgerView>,
    accounts: &Entity<AccountsView>,
    not_built: &Entity<NotBuiltView>,
) -> AnyElement {
    let view = match place {
        Place::Ledger => ledger.clone().into_any_element(),
        Place::Accounts => accounts.clone().into_any_element(),
        Place::Home | Place::Trends => not_built.clone().into_any_element(),
    };
    div()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .child(view)
        .into_any_element()
}
