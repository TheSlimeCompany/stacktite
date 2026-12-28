// https://app.paper.design/file/01M9KXSZTZJCSFPMXKHQN434RN/p-1-0/aL27

mod categories;
mod data;

use gpui::{
    AnyView, App, Context, Entity, EventEmitter, FocusHandle, IntoElement, Pixels, Subscription,
    Window, div, prelude::*, px,
};

use crate::button;
use crate::changes::Changes;
use crate::dialog;
use crate::focus;
use crate::icon::Icon;
use crate::popover::top_highlight;
use crate::sheet::focus_ring;
use crate::theme;
use crate::watch::LedgerWatch;
use crate::{FocusNext, FocusPrevious};
use categories::CategoriesPage;
use data::DataPage;
pub(crate) use data::shown_path;

const WIDTH: Pixels = px(1120.);
const HEIGHT: Pixels = px(720.);
const NAV: Pixels = px(240.);

pub fn bind_keys(cx: &mut App) {
    categories::bind_keys(cx);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsEvent {
    Closed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Page {
    Categories,
    Data,
}

impl Page {
    const ALL: [Page; 2] = [Page::Categories, Page::Data];

    fn title(self) -> &'static str {
        match self {
            Page::Categories => "Categories & rules",
            Page::Data => "Data",
        }
    }

    fn group(self) -> &'static str {
        match self {
            Page::Categories => "Money",
            Page::Data => "This computer",
        }
    }

    fn icon(self) -> Icon {
        match self {
            Page::Categories => Icon::Tag,
            Page::Data => Icon::Storage,
        }
    }
}

pub struct Settings {
    page: Page,
    categories: Entity<CategoriesPage>,
    data: Entity<DataPage>,
    focus: FocusHandle,
    nav_focus: [FocusHandle; Page::ALL.len()],
    close_focus: FocusHandle,
    _pages: [Subscription; 2],
}

impl EventEmitter<SettingsEvent> for Settings {}

impl Settings {
    pub fn new(
        watch: Entity<LedgerWatch>,
        changes: Entity<Changes>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let categories = cx.new(|cx| CategoriesPage::new(watch.clone(), changes, window, cx));
        let data = cx.new(|cx| DataPage::new(watch, cx));
        let pages = [
            cx.observe(&categories, |_, _, cx| cx.notify()),
            cx.observe(&data, |_, _, cx| cx.notify()),
        ];
        let settings = Settings {
            page: Page::Categories,
            categories,
            data,
            focus: cx.focus_handle(),
            nav_focus: std::array::from_fn(|_| cx.focus_handle()),
            close_focus: cx.focus_handle(),
            _pages: pages,
        };
        settings.focus_page(window, cx);
        settings
    }

    fn focus_page(&self, window: &mut Window, cx: &mut Context<Self>) {
        let start = match self.page {
            Page::Categories => self.categories.read(cx).start(),
            Page::Data => self.focus.clone(),
        };
        window.focus(&start, cx);
    }

    pub(crate) fn focus_lost(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.dialog(cx).is_none() {
            self.focus_page(window, cx);
        }
    }

    fn dialog(&self, cx: &App) -> Option<AnyView> {
        match self.page {
            Page::Categories => self.categories.read(cx).dialog(),
            Page::Data => self.data.read(cx).dialog().map(AnyView::from),
        }
    }

    fn is_busy(&self, cx: &App) -> bool {
        self.data.read(cx).is_busy()
    }

    fn open(&mut self, page: Page, cx: &mut Context<Self>) {
        if !self.is_busy(cx) && self.page != page {
            self.page = page;
            cx.notify();
        }
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if !self.is_busy(cx) {
            cx.emit(SettingsEvent::Closed);
        }
    }

    fn move_focus(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_busy(cx) {
            return;
        }
        let mut order = self.nav_focus.to_vec();
        order.push(self.close_focus.clone());
        order.extend(match self.page {
            Page::Categories => self.categories.read(cx).focus_order(cx),
            Page::Data => self.data.read(cx).focus_order(),
        });
        dialog::move_focus(&order, forward, window, cx);
        if self.page == Page::Categories {
            self.categories
                .update(cx, |page, cx| page.show_focused(window, cx));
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
                    .child(
                        step(self.page.title(), theme::COLOR_INK)
                            .font_weight(theme::FONT_WEIGHT_MEDIUM),
                    ),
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
                    .track_focus(focus::control(&self.close_focus, self.is_busy(cx)))
                    .size(theme::SPACING_ICON_BUTTON)
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(theme::RADIUS_MD)
                    .when(self.is_busy(cx), |close| {
                        close.opacity(theme::OPACITY_DISABLED)
                    })
                    .when(!self.is_busy(cx), |close| {
                        close
                            .cursor_pointer()
                            .hover(|style| style.bg(theme::COLOR_SURFACE_HOVER))
                    })
                    .focus_visible(|style| style.shadow(vec![focus_ring()]))
                    .on_click(move |_, _window, cx| {
                        close.update(cx, |settings, cx| settings.close(cx))
                    })
                    .on_action(move |_: &button::Press, _window, cx| {
                        close_on_key.update(cx, |settings, cx| settings.close(cx))
                    })
                    .child(Icon::Close.render(theme::SPACING_ICON, theme::COLOR_MUTED)),
            )
    }

    fn nav(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let items = Page::ALL.into_iter().flat_map(|page| {
            [
                nav_group(page.group()).into_any_element(),
                self.nav_item(page, cx).into_any_element(),
            ]
        });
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
            .children(items)
    }

    fn nav_item(&self, page: Page, cx: &mut Context<Self>) -> impl IntoElement {
        let current = self.page == page;
        let busy = self.is_busy(cx);
        let (icon, ink) = if current {
            (theme::COLOR_INK, theme::COLOR_INK)
        } else {
            (theme::COLOR_MUTED, theme::COLOR_INK_2)
        };
        div()
            .id(page.title())
            .key_context(button::KEY_CONTEXT)
            .track_focus(focus::control(&self.nav_focus[page as usize], busy))
            .h(theme::SPACING_ROW)
            .flex_none()
            .flex()
            .items_center()
            .gap(theme::SPACING_2_5)
            .px(theme::SPACING_2)
            .rounded(theme::RADIUS_MD)
            .text_color(ink)
            .when(current, |item| {
                item.bg(theme::COLOR_SURFACE_HOVER)
                    .shadow(vec![top_highlight()])
                    .font_weight(theme::FONT_WEIGHT_MEDIUM)
            })
            .when(!current && !busy, |item| {
                item.cursor_pointer()
                    .hover(|style| style.bg(theme::COLOR_SURFACE_HOVER))
            })
            .focus_visible(|style| style.shadow(vec![focus_ring()]))
            .on_click(cx.listener(move |settings, _, _, cx| settings.open(page, cx)))
            .on_action(
                cx.listener(move |settings, _: &button::Press, _, cx| settings.open(page, cx)),
            )
            .child(page.icon().render(theme::SPACING_ICON, icon))
            .child(page.title())
    }
}

impl Render for Settings {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(dialog) = self.dialog(cx) {
            return dialog.into_any_element();
        }
        let page: AnyView = match self.page {
            Page::Categories => self.categories.clone().into(),
            Page::Data => self.data.clone().into(),
        };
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
            .child(self.nav(cx))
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

fn nav_group(name: &'static str) -> impl IntoElement {
    div()
        .px(theme::SPACING_2)
        .pt(theme::SPACING_3)
        .pb(theme::SPACING_1_5)
        .text_size(theme::TEXT_META)
        .line_height(theme::LEADING_LABEL)
        .text_color(theme::COLOR_FAINT)
        .child(name)
}
