// https://app.paper.design/file/01M9KXSZTZJCSFPMXKHQN434RN/p-1-0

pub mod button;
pub mod category_combobox;
pub mod changes;
mod check_box;
pub mod dialog;
pub mod empty_state;
mod focus;
pub mod icon;
pub mod import_sheet;
pub mod input;
pub mod money;
mod outdated;
pub mod period;
pub mod period_picker;
pub mod places;
mod popover;
pub mod review;
pub mod rule_offer;
pub mod search_field;
pub mod segmented;
pub mod select;
pub mod settings;
mod sheet;
pub mod sidebar;
mod swatch;
#[cfg(all(test, target_os = "linux"))]
mod synthetic;
pub mod theme;
pub mod transfer_menu;
mod undo_slot;
mod unopened;
pub mod watch;
mod window_frame;

use std::cell::Cell;
use std::fmt::Display;
use std::future::ready;
use std::path::PathBuf;
use std::process::ExitCode;
use std::rc::Rc;

use gpui::{
    AnyElement, AnyView, App, Application, Bounds, Context, Div, Entity, FocusHandle, KeyBinding,
    Pixels, QuitMode, SharedString, Subscription, Task, Window, actions, div, prelude::*, px, size,
};
use stacktite_ledger::Ledger;

use button::Button;
use changes::Changes;
use empty_state::EmptyState;
use import_sheet::model::Committed;
use import_sheet::{ImportSheet, ImportSheetEvent};
use period::{AppPeriod, Choice, Step};
use period_picker::{PeriodPicker, StepBack, StepForward};
use places::accounts::{AccountOpened, AccountsView};
use places::ledger::editing::{FocusRowAbove, FocusRowBelow, UndoLastChange};
use places::ledger::{AccountDeleted, Drill, LedgerView};
use places::not_built::NotBuiltView;
use places::{GoBack, OpenAccounts, OpenHome, OpenLedger, OpenTrends, Place, SearchLedger};
use review::{ReviewCount, ReviewSheet, ReviewSheetEvent};
use rule_offer::RuleOffer;
use settings::{Settings, SettingsEvent};
use sidebar::Sidebar;
pub use unopened::Unopened;
use unopened::UnopenedView;
use watch::LedgerWatch;
use window_frame::TitleStrip;

actions!(
    shell,
    [
        FocusNext,
        FocusPrevious,
        ImportFile,
        OpenReview,
        OpenSettings,
    ]
);

pub const IMPORT_KEY: &str = if cfg!(target_os = "macos") {
    "\u{2318}I"
} else {
    "Ctrl I"
};

pub const SETTINGS_KEY: &str = if cfg!(target_os = "macos") {
    "\u{2318},"
} else {
    "Ctrl ,"
};

const DIALOG_WAS_OPEN: &str =
    "The file wasn\u{2019}t opened because a dialog was open. Choose it again.";

const NO_DISPLAY: &str = "headless";

const NEEDS_WAYLAND: &str = "there is no Wayland display to open a window on. Stacktite needs a \
                             Wayland session: it does not run on X11.";

pub fn run(ledger: Ledger) -> ExitCode {
    let opened = launch(gpui_platform::application(), move |cx| {
        let copied = ledger.clone();
        cx.on_app_quit(move |cx| {
            let ledger = copied.clone();
            cx.background_spawn(async move { ledger.stop_backups() })
        })
        .detach();
        cx.open_window(window_frame::options(bounds(cx)), |window, cx| {
            window_frame::hide_system_controls(window);
            cx.new(|cx| Shell::new(ledger, window, cx))
        })
    });
    if opened {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

pub fn run_unopened(unopened: Unopened) -> ExitCode {
    let application = gpui_platform::application().with_quit_mode(QuitMode::LastWindowClosed);
    launch(application, move |cx| {
        cx.open_window(window_frame::options(bounds(cx)), |window, cx| {
            window_frame::hide_system_controls(window);
            cx.new(|cx| UnopenedView::new(unopened, window, cx))
        })
    });
    ExitCode::FAILURE
}

fn launch<W: 'static, E: Display + 'static>(
    application: Application,
    open: impl FnOnce(&mut App) -> Task<Result<W, E>> + 'static,
) -> bool {
    let failed = Rc::new(Cell::new(false));
    let fails = failed.clone();
    application.run(move |cx: &mut App| {
        if cx.compositor_name() == NO_DISPLAY {
            end_unless_opened(ready(Err::<W, _>(NEEDS_WAYLAND)), fails, cx);
            return;
        }
        prepare(cx);
        let opening = open(cx);
        let opening = async move {
            opening
                .await
                .map_err(|err| format!("could not open a window: {err:#}"))
        };
        end_unless_opened(opening, fails, cx);
        cx.activate(true);
    });
    !failed.get()
}

fn end_unless_opened<W: 'static, E: Display + 'static>(
    opening: impl Future<Output = Result<W, E>> + 'static,
    failed: Rc<Cell<bool>>,
    cx: &App,
) {
    cx.spawn(async move |cx| {
        if let Err(problem) = opening.await {
            eprintln!("stacktite: {problem}");
            if cfg!(target_os = "macos") {
                std::process::exit(1);
            }
            failed.set(true);
            cx.update(|cx| cx.quit());
        }
    })
    .detach();
}

fn prepare(cx: &mut App) {
    if let Err(err) = theme::load_fonts(cx) {
        eprintln!("stacktite: could not load the embedded fonts: {err:#}");
    }
    bind_all_keys(cx);
}

fn bounds(cx: &App) -> Bounds<Pixels> {
    Bounds::centered(None, size(px(1200.), px(800.)), cx)
}

pub fn bind_all_keys(cx: &mut App) {
    bind_keys(cx);
    input::bind_keys(cx);
    button::bind_keys(cx);
    segmented::bind_keys(cx);
    select::bind_keys(cx);
    search_field::bind_keys(cx);
    category_combobox::bind_keys(cx);
    transfer_menu::bind_keys(cx);
    period_picker::bind_keys(cx);
    places::bind_keys(cx);
    places::accounts::bind_keys(cx);
    sidebar::bind_keys(cx);
    dialog::bind_keys(cx);
    settings::bind_keys(cx);
    import_sheet::bind_keys(cx);
    review::bind_keys(cx);
    rule_offer::bind_keys(cx);
}

fn bind_keys(cx: &mut App) {
    let (import, settings) = if cfg!(target_os = "macos") {
        ("cmd-i", "cmd-,")
    } else {
        ("ctrl-i", "ctrl-,")
    };
    cx.bind_keys([
        KeyBinding::new("tab", FocusNext, None),
        KeyBinding::new("shift-tab", FocusPrevious, None),
        KeyBinding::new(import, ImportFile, None),
        KeyBinding::new(settings, OpenSettings, None),
    ]);
}

struct Shell {
    watch: Entity<LedgerWatch>,
    import: Option<Entity<ImportSheet>>,
    choosing_file: bool,
    import_failure: Option<SharedString>,
    import_focus: FocusHandle,
    focus_before_import: Option<FocusHandle>,
    settings: Option<Entity<Settings>>,
    settings_focus: FocusHandle,
    focus_before_settings: Option<FocusHandle>,
    review: Option<Entity<ReviewSheet>>,
    review_focus: FocusHandle,
    focus_before_review: Option<FocusHandle>,
    review_count: Entity<ReviewCount>,
    period: Entity<AppPeriod>,
    period_picker: Entity<PeriodPicker>,
    changes: Entity<Changes>,
    rule_offer: Entity<RuleOffer>,
    ledger: Entity<LedgerView>,
    drilled: Option<Entity<LedgerView>>,
    period_before_drill: Option<Choice>,
    accounts: Entity<AccountsView>,
    not_built: Entity<NotBuiltView>,
    focus: FocusHandle,
    nav_focus: [FocusHandle; 4],
    quit_focus: FocusHandle,
    current: Place,
    _refocus: Subscription,
    _outdated: Subscription,
    _account_opened: Subscription,
    _review_counted: Subscription,
    _rule_offered: [Subscription; 2],
}

impl Shell {
    fn new(ledger: Ledger, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let refocus = cx.on_focus_lost(window, Self::focus_lost);
        let watch = cx.new(|cx| LedgerWatch::new(ledger, cx));
        let outdated = cx.observe(&watch, |_: &mut Shell, watch, cx| {
            if watch.read(cx).is_outdated() {
                cx.notify();
            }
        });
        let period = cx.new(|cx| AppPeriod::new(watch.clone(), cx));
        let period_picker = cx.new(|cx| PeriodPicker::new(period.clone(), window, cx));
        let changes = cx.new(|_| Changes::new(watch.clone()));
        let rule_offer = cx.new(|cx| RuleOffer::new(watch.clone(), changes.clone(), window, cx));
        let rule_offered = [
            cx.observe(&rule_offer, |_: &mut Shell, _, cx| cx.notify()),
            cx.subscribe_in(
                &rule_offer,
                window,
                |shell: &mut Shell, _, _, window, cx| {
                    if shell.review.is_none() {
                        shell.in_the_ledger(cx, |view, cx| view.focus_rows(window, cx));
                    }
                },
            ),
        ];
        let accounts = cx.new(|cx| AccountsView::new(watch.clone(), cx));
        let account_opened = cx.subscribe_in(
            &accounts,
            window,
            |shell: &mut Shell, _, opened: &AccountOpened, window, cx| {
                shell.drill(Drill::from_account(opened, Place::Accounts), window, cx)
            },
        );
        let review_count = cx.new(|cx| ReviewCount::new(watch.clone(), period.clone(), cx));
        let review_counted = cx.observe(&review_count, |_: &mut Shell, _, cx| cx.notify());
        Shell {
            ledger: cx.new(|cx| {
                let (period, picker) = (period.clone(), period_picker.clone());
                LedgerView::new(watch.clone(), period, picker, changes.clone(), window, cx)
            }),
            drilled: None,
            period_before_drill: None,
            accounts,
            not_built: cx.new(|cx| NotBuiltView::new(watch.clone(), Place::FIRST, cx)),
            watch,
            import: None,
            choosing_file: false,
            import_failure: None,
            import_focus: cx.focus_handle(),
            focus_before_import: None,
            settings: None,
            settings_focus: cx.focus_handle(),
            focus_before_settings: None,
            review: None,
            review_focus: cx.focus_handle(),
            focus_before_review: None,
            review_count,
            period,
            period_picker,
            changes,
            rule_offer,
            focus,
            nav_focus: std::array::from_fn(|_| cx.focus_handle()),
            quit_focus: cx.focus_handle(),
            current: Place::FIRST,
            _refocus: refocus,
            _outdated: outdated,
            _account_opened: account_opened,
            _review_counted: review_counted,
            _rule_offered: rule_offered,
        }
    }

    fn focus_lost(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let outdated = self.watch.read(cx).is_outdated();
        if let Some(settings) = self.settings.clone().filter(|_| !outdated) {
            return settings.update(cx, |settings, cx| settings.focus_lost(window, cx));
        }
        match self.review.clone().filter(|_| !outdated) {
            Some(review) => review.update(cx, |review, cx| review.focus_lost(window, cx)),
            None => window.focus(&self.focus, cx),
        }
    }

    fn dialog(&self, cx: &App) -> Option<AnyView> {
        if let Some(settings) = &self.settings {
            return Some(settings.clone().into());
        }
        if let Some(review) = &self.review {
            return Some(review.clone().into());
        }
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
                shell.file_chosen(chosen, window, cx)
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn file_chosen(
        &mut self,
        chosen: Result<Option<PathBuf>, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.choosing_file = false;
        if self.watch.read(cx).is_outdated() {
            return;
        }
        match chosen {
            Ok(Some(_)) if self.dialog(cx).is_some() => {
                self.import_failure = Some(DIALOG_WAS_OPEN.into());
            }
            Ok(Some(path)) => self.open_sheet(path, window, cx),
            Ok(None) => {}
            Err(message) => self.import_failure = Some(message.into()),
        }
        cx.notify();
    }

    fn open_sheet(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let watch = self.watch.clone();
        let sheet = cx.new(|cx| ImportSheet::new(path, watch, window, cx));
        cx.subscribe_in(&sheet, window, |shell, _sheet, event, window, cx| {
            shell.import = None;
            let back = shell
                .focus_before_import
                .take()
                .unwrap_or_else(|| shell.focus.clone());
            window.focus(&back, cx);
            if let ImportSheetEvent::Imported(committed) = *event {
                shell.open_review(Some(committed), window, cx);
            }
            cx.notify();
        })
        .detach();
        self.import = Some(sheet);
    }

    fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_covered(cx) {
            return;
        }
        self.focus_before_settings = window.focused(cx);
        let (watch, changes) = (self.watch.clone(), self.changes.clone());
        let settings = cx.new(|cx| Settings::new(watch, changes, window, cx));
        cx.subscribe_in(&settings, window, |shell, _, event, window, cx| {
            if *event == SettingsEvent::Closed {
                shell.settings = None;
                let back = shell
                    .focus_before_settings
                    .take()
                    .unwrap_or_else(|| shell.focus.clone());
                window.focus(&back, cx);
                cx.notify();
            }
        })
        .detach();
        self.settings = Some(settings);
        cx.notify();
    }

    fn open_review(
        &mut self,
        import: Option<Committed>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_covered(cx) {
            return;
        }
        self.period_picker.update(cx, |picker, cx| picker.close(cx));
        self.rule_offer
            .update(cx, |offer, cx| offer.forget_made(cx));
        self.focus_before_review = window.focused(cx);
        let (watch, period) = (self.watch.clone(), self.period.clone());
        let (offer, behind) = (self.rule_offer.clone(), self.current);
        let review =
            cx.new(|cx| ReviewSheet::new(watch, period, offer, behind, import, window, cx));
        cx.subscribe_in(&review, window, |shell, _, event, window, cx| {
            shell.review = None;
            let back = shell
                .focus_before_review
                .take()
                .unwrap_or_else(|| shell.focus.clone());
            window.focus(&back, cx);
            if *event == ReviewSheetEvent::ImportInstead {
                shell.import_file(window, cx);
            }
            cx.notify();
        })
        .detach();
        self.review = Some(review);
        cx.notify();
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
        self.period_picker.update(cx, |picker, cx| picker.close(cx));
        self.rule_offer
            .update(cx, |offer, cx| offer.forget_made(cx));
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
        self.period_picker.update(cx, |picker, cx| picker.close(cx));
        self.period_before_drill = self.period.read(cx).choice();
        let watch = self.watch.clone();
        let (period, picker) = (self.period.clone(), self.period_picker.clone());
        let changes = self.changes.clone();
        let view =
            cx.new(|cx| LedgerView::drilled(watch, period, picker, changes, drill, window, cx));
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

    fn step_period(&self, step: Step, cx: &mut Context<Self>) {
        self.period.update(cx, |period, cx| period.step(step, cx));
    }

    fn in_the_ledger(
        &self,
        cx: &mut Context<Self>,
        act: impl FnOnce(&mut LedgerView, &mut Context<LedgerView>),
    ) {
        if self.current == Place::Ledger {
            self.drilled
                .as_ref()
                .unwrap_or(&self.ledger)
                .update(cx, act);
        }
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
        if let Some(before) = self.period_before_drill.take() {
            self.period
                .update(cx, |period, cx| period.return_to(before, cx));
        }
        if let Some(account) = drill.account().filter(|_| drill.from == Place::Accounts) {
            self.accounts
                .update(cx, |view, cx| view.focus_account(account, window, cx));
        }
    }

    fn render_ledger_foot(
        &self,
        ledger: &Entity<LedgerView>,
        window: &Window,
        cx: &App,
    ) -> Option<Div> {
        let keys_work = !ledger.read(cx).is_typing(window, cx);
        let foot = rule_offer::foot(&self.rule_offer, keys_work, cx)
            .or_else(|| rule_offer::made(&self.rule_offer, cx))?;
        Some(
            foot.mx(-theme::SPACING_8)
                .rounded_br(window_frame::corners(window).bottom_right),
        )
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.watch.read(cx).is_outdated() {
            return only_quit(
                ground().track_focus(&self.focus),
                outdated::message(),
                &self.quit_focus,
                window,
            );
        }
        let dialog = self.dialog(cx);
        let sheet_top = self.is_covered(cx).then_some(sheet::ABOVE_SHEET);
        let title_strip = || TitleStrip::new().above_sheet(sheet_top);
        let ledger = self.drilled.as_ref().unwrap_or(&self.ledger);
        let in_the_ledger = self.current == Place::Ledger && self.review.is_none();
        let foot = in_the_ledger
            .then(|| self.render_ledger_foot(ledger, window, cx))
            .flatten();
        let content = ground()
            .track_focus(&self.focus)
            .key_context(places::KEY_CONTEXT)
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
            .on_action(
                cx.listener(|this, _: &OpenSettings, window, cx| this.open_settings(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &OpenReview, window, cx| this.open_review(None, window, cx)),
            )
            .when(sheet_top.is_none(), |content| {
                content
                    .on_action(
                        cx.listener(|this, _: &StepBack, _, cx| this.step_period(Step::Back, cx)),
                    )
                    .on_action(cx.listener(|this, _: &StepForward, _, cx| {
                        this.step_period(Step::Forward, cx)
                    }))
                    .on_action(cx.listener(|this, _: &FocusRowAbove, window, cx| {
                        this.in_the_ledger(cx, |view, cx| view.step(false, window, cx));
                    }))
                    .on_action(cx.listener(|this, _: &FocusRowBelow, window, cx| {
                        this.in_the_ledger(cx, |view, cx| view.step(true, window, cx));
                    }))
                    .on_action(cx.listener(|this, _: &SearchLedger, window, cx| {
                        this.in_the_ledger(cx, |view, cx| view.focus_search(window, cx));
                    }))
                    .on_action(cx.listener(|this, _: &UndoLastChange, _, cx| {
                        this.in_the_ledger(cx, |view, cx| view.undo(cx));
                    }))
                    .child(title_strip())
            })
            .when(in_the_ledger && sheet_top.is_none(), |content| {
                rule_offer::takes_keys(content, &self.rule_offer, cx)
            })
            .child(
                Sidebar::new(
                    self.current,
                    self.nav_focus.clone(),
                    self.review_focus.clone(),
                    self.import_focus.clone(),
                    self.settings_focus.clone(),
                )
                .to_review(self.review_count.read(cx).count())
                .import_failure(self.import_failure.clone()),
            )
            .child(main(
                self.current,
                &self.period_picker,
                content(self.current, ledger, &self.accounts, &self.not_built),
                foot,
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

fn ground() -> Div {
    div()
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
}

fn only_quit(
    ground: Div,
    message: EmptyState,
    quit_focus: &FocusHandle,
    window: &mut Window,
) -> AnyElement {
    let quit =
        Button::primary("quit", "Quit Stacktite", quit_focus).on_press(|_window, cx| cx.quit());
    let content = ground
        .child(TitleStrip::new())
        .child(
            div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .child(message.action(quit)),
        )
        .child(window_frame::controls(false, window.window_controls()));
    window_frame::frame(content, window)
}

pub(crate) fn import_button(id: &'static str, focus: &FocusHandle) -> Button {
    Button::primary(id, "Import a file", focus)
        .key(IMPORT_KEY)
        .on_press(|window, cx| window.dispatch_action(Box::new(ImportFile), cx))
}

fn main(
    place: Place,
    period: &Entity<PeriodPicker>,
    content: AnyElement,
    foot: Option<Div>,
) -> impl IntoElement {
    div()
        .flex_1()
        .min_w_0()
        .h_full()
        .flex()
        .flex_col()
        .px(theme::SPACING_8)
        .overflow_hidden()
        .when(place != Place::Ledger, |main| {
            main.child(places::titled(place, period))
        })
        .child(content)
        .children(foot)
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

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use gpui::{Action, AnyWindowHandle, AsyncApp, Keystroke, WindowOptions};

    use super::*;

    pub(crate) struct Open {
        pub(crate) ledger: Ledger,
        pub(crate) shell: Entity<Shell>,
        pub(crate) window: AnyWindowHandle,
    }

    impl Open {
        pub(crate) fn draw(&self, cx: &mut AsyncApp) {
            self.window
                .update(cx, |_, window, cx| window.draw(cx).clear(cx))
                .unwrap();
        }

        pub(crate) fn press(&self, key: &'static str, cx: &mut AsyncApp) {
            let keystroke = Keystroke::parse(key).unwrap();
            self.window
                .update(cx, |_, window, cx| window.dispatch_keystroke(keystroke, cx))
                .unwrap();
            self.draw(cx);
        }

        fn takes(&self, action: &dyn Action, cx: &mut AsyncApp) -> bool {
            self.window
                .update(cx, |_, window, cx| window.is_action_available(action, cx))
                .unwrap()
        }

        fn takes_any_shortcut(&self, cx: &mut AsyncApp) -> bool {
            let shortcuts: [&dyn Action; 7] = [
                &OpenHome,
                &OpenLedger,
                &OpenTrends,
                &OpenAccounts,
                &GoBack,
                &ImportFile,
                &OpenSettings,
            ];
            shortcuts.iter().any(|action| self.takes(*action, cx))
        }

        pub(crate) fn open_sheet(&self, cx: &mut AsyncApp) {
            self.window
                .update(cx, |_, window, cx| {
                    self.shell.update(cx, |shell, cx| {
                        shell.open_sheet(PathBuf::from("no-such-file.csv"), window, cx)
                    })
                })
                .unwrap();
            self.draw(cx);
        }

        pub(crate) fn open_settings(&self, cx: &mut AsyncApp) -> Entity<Settings> {
            self.press("ctrl-,", cx);
            self.settings(cx).expect("Settings opens")
        }

        pub(crate) fn settings(&self, cx: &mut AsyncApp) -> Option<Entity<Settings>> {
            self.shell.read_with(cx, |shell, _| shell.settings.clone())
        }

        fn is_focused(&self, handle: &FocusHandle, cx: &mut AsyncApp) -> bool {
            self.window
                .update(cx, |_, window, _| handle.is_focused(window))
                .unwrap()
        }

        async fn edit_an_account(&self, cx: &mut AsyncApp) {
            let gbp = stacktite_core::Currency::new("GBP").unwrap();
            let kind = stacktite_core::AccountKind::Current;
            let account = stacktite_core::Account::new("Everyday", kind, gbp, None).unwrap();
            let opened = AccountOpened {
                account: self.ledger.create_account(&account).unwrap(),
                name: "Everyday".into(),
            };
            self.window
                .update(cx, |_, window, cx| {
                    self.shell.update(cx, |shell, cx| {
                        shell.drill(Drill::from_account(&opened, Place::Accounts), window, cx)
                    })
                })
                .unwrap();
            for _ in 0..200 {
                let editing = self
                    .window
                    .update(cx, |_, window, cx| {
                        self.shell.update(cx, |shell, cx| {
                            let view = shell.drilled.clone().unwrap();
                            view.update(cx, |view, cx| view.edit_account(window, cx));
                            shell.dialog(cx).is_some()
                        })
                    })
                    .unwrap();
                if editing {
                    self.draw(cx);
                    return;
                }
                let wait = std::time::Duration::from_millis(10);
                cx.background_executor().timer(wait).await;
            }
            panic!("the account never loaded");
        }

        pub(crate) fn upgrade_and_refuse_one_read(&self) {
            self.ledger.upgrade_as_a_newer_build_would().unwrap();
            self.ledger.list_accounts().unwrap_err();
        }
    }

    pub(crate) fn in_a_window(test: impl AsyncFnOnce(Open, &mut AsyncApp) + 'static) {
        in_a_window_over(Ledger::open_in_memory().unwrap(), test);
    }

    pub(crate) fn in_a_window_over(
        ledger: Ledger,
        test: impl AsyncFnOnce(Open, &mut AsyncApp) + 'static,
    ) {
        gpui_platform::headless().run(move |cx| {
            bind_all_keys(cx);
            cx.spawn(async move |cx| {
                let shown = ledger.clone();
                let opening = cx.update(|cx| {
                    cx.open_window(WindowOptions::default(), |window, cx| {
                        cx.new(|cx| Shell::new(shown, window, cx))
                    })
                });
                let window = opening.await.unwrap();
                let open = Open {
                    ledger,
                    shell: window.entity(cx).unwrap(),
                    window: window.into(),
                };
                open.draw(cx);
                test(open, cx).await;
                cx.update(|cx| cx.quit());
            })
            .detach();
        });
    }

    #[test]
    fn a_window_that_cannot_be_opened_ends_the_app_as_a_failure() {
        let failed = Rc::new(Cell::new(false));
        let fails = failed.clone();
        gpui_platform::headless().run(move |cx| {
            end_unless_opened(ready(Err::<(), _>("no graphics card")), fails, cx);
            cx.spawn(async move |cx| {
                let limit = std::time::Duration::from_secs(5);
                cx.background_executor().timer(limit).await;
                panic!("the app is still running");
            })
            .detach();
        });
        assert!(failed.get());
    }

    #[test]
    fn a_refused_call_replaces_the_place_shown_and_its_shortcuts() {
        in_a_window(async |open, cx| {
            for (key, place) in ["ctrl-1", "ctrl-2", "ctrl-3", "ctrl-4"]
                .into_iter()
                .zip(Place::ALL)
            {
                open.press(key, cx);
                assert_eq!(open.shell.read_with(cx, |shell, _| shell.current), place);
            }
            assert!(open.takes_any_shortcut(cx));

            open.upgrade_and_refuse_one_read();
            open.draw(cx);

            assert!(!open.takes_any_shortcut(cx));
            open.press("ctrl-1", cx);
            let current = open.shell.read_with(cx, |shell, _| shell.current);
            assert_eq!(current, Place::Accounts);
        });
    }

    #[test]
    fn an_open_import_sheet_is_covered_and_takes_no_keys() {
        in_a_window(async |open, cx| {
            open.open_sheet(cx);
            assert!(open.takes(&import_sheet::Cancel, cx));

            open.upgrade_and_refuse_one_read();
            open.draw(cx);

            assert!(!open.takes(&import_sheet::Cancel, cx));
            open.press("escape", cx);
            assert!(open.shell.read_with(cx, |shell, _| shell.import.is_some()));
        });
    }

    #[test]
    fn the_quit_button_waits_for_tab_and_is_the_only_stop() {
        in_a_window(async |open, cx| {
            open.open_sheet(cx);
            open.upgrade_and_refuse_one_read();
            open.draw(cx);

            let quit = open
                .shell
                .read_with(cx, |shell, _| shell.quit_focus.clone());
            let on_quit = |cx: &mut AsyncApp| {
                open.window
                    .update(cx, |_, window, _| quit.is_focused(window))
                    .unwrap()
            };
            assert!(!on_quit(cx));
            for _ in 0..2 {
                open.press("tab", cx);
                assert!(on_quit(cx));
            }
        });
    }

    #[test]
    fn a_file_chosen_while_a_dialog_is_open_waits_for_another_try() {
        in_a_window(async |open, cx| {
            open.edit_an_account(cx).await;

            open.window
                .update(cx, |_, window, cx| {
                    open.shell.update(cx, |shell, cx| {
                        shell.file_chosen(Ok(Some("dec.csv".into())), window, cx)
                    })
                })
                .unwrap();

            open.shell.read_with(cx, |shell, _| {
                assert!(shell.import.is_none());
                assert_eq!(shell.import_failure.as_deref(), Some(DIALOG_WAS_OPEN));
            });
        });
    }

    #[test]
    fn settings_opens_with_its_key_and_gives_the_focus_back() {
        in_a_window(async |open, cx| {
            let import = open
                .shell
                .read_with(cx, |shell, _| shell.import_focus.clone());
            open.window
                .update(cx, |_, window, cx| window.focus(&import, cx))
                .unwrap();

            open.open_settings(cx);

            assert!(!open.is_focused(&import, cx));
            for key in ["ctrl-1", "ctrl-i"] {
                open.press(key, cx);
            }
            open.shell.read_with(cx, |shell, _| {
                assert_eq!(shell.current, Place::FIRST);
                assert!(!shell.choosing_file);
            });

            open.press("escape", cx);
            assert!(open.settings(cx).is_none());
            assert!(open.is_focused(&import, cx));
        });
    }

    #[test]
    fn settings_never_opens_over_the_import_sheet() {
        in_a_window(async |open, cx| {
            open.open_sheet(cx);
            open.press("ctrl-,", cx);
            assert!(open.settings(cx).is_none());
        });
    }

    #[test]
    fn settings_never_opens_over_another_dialog() {
        in_a_window(async |open, cx| {
            open.edit_an_account(cx).await;
            open.press("ctrl-,", cx);
            assert!(open.settings(cx).is_none());
        });
    }

    #[test]
    fn a_file_chosen_while_settings_is_open_waits_for_another_try() {
        in_a_window(async |open, cx| {
            open.open_settings(cx);
            open.window
                .update(cx, |_, window, cx| {
                    open.shell.update(cx, |shell, cx| {
                        shell.file_chosen(Ok(Some("dec.csv".into())), window, cx)
                    })
                })
                .unwrap();
            open.shell.read_with(cx, |shell, _| {
                assert!(shell.import.is_none());
                assert_eq!(shell.import_failure.as_deref(), Some(DIALOG_WAS_OPEN));
            });
        });
    }

    #[test]
    fn an_outdated_ledger_covers_settings() {
        in_a_window(async |open, cx| {
            open.open_settings(cx);
            assert!(open.takes(&dialog::Cancel, cx));

            open.upgrade_and_refuse_one_read();
            open.draw(cx);

            assert!(!open.takes(&dialog::Cancel, cx));
        });
    }
}
