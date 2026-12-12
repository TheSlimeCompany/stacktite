//! The GPUI desktop app, built on raw GPUI to the stacktite design in Paper
//! (<https://app.paper.design/file/01M9KXSZTZJCSFPMXKHQN434RN/p-1-0>): four places
//! (Home, Ledger, Trends, Accounts), with Review as a sheet over any of them and
//! Review, Import and Settings as actions at the foot of the sidebar.
//!
//! Views read and write only through `stacktite_ledger::Ledger`. Database work runs
//! on the background executor and comes back as small view models. Every colour,
//! size, space and font comes from [`theme`], which mirrors the Paper tokens.

pub mod input;
pub mod theme;

use gpui::{App, Bounds, Context, Window, WindowBounds, WindowOptions, div, prelude::*, px, size};
use stacktite_ledger::Ledger;

/// Opens the main window and runs the app until it quits.
pub fn run(ledger: Ledger) {
    gpui_platform::application().run(move |cx: &mut App| {
        // Without the embedded fonts the app still works, in a fallback face.
        if let Err(err) = theme::load_fonts(cx) {
            eprintln!("stacktite: could not load the embedded fonts: {err:#}");
        }
        input::bind_keys(cx);
        let bounds = Bounds::centered(None, size(px(1200.), px(800.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            |_, cx| cx.new(|_| Shell { _ledger: ledger }),
        )
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}

/// The root view. It sets the theme's ground, ink, face and tabular figures,
/// which every child inherits. Page navigation comes next.
struct Shell {
    _ledger: Ledger,
}

impl Render for Shell {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .bg(theme::COLOR_GROUND)
            .text_color(theme::COLOR_INK)
            .font_family(theme::FONT_SANS)
            .font_weight(theme::FONT_WEIGHT_REGULAR)
            .font_features(theme::font_features())
            .text_size(theme::TEXT_BODY)
            .line_height(theme::LEADING_BODY)
            .flex()
            .items_center()
            .justify_center()
            .child("Stacktite")
    }
}
