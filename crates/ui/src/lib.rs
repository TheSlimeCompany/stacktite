//! The GPUI desktop app: the Orre 0.2 design (Home, Ledger, Import, Review,
//! Accounts, Settings · MCP) built on raw GPUI.
//!
//! Views read and write only through `stacktite_ledger::Ledger`. Database work runs
//! on the background executor and comes back as small view models.

use gpui::{App, Bounds, Context, Window, WindowBounds, WindowOptions, div, prelude::*, px, size};
use stacktite_ledger::Ledger;

/// Opens the main window and runs the app until it quits.
pub fn run(ledger: Ledger) {
    gpui_platform::application().run(move |cx: &mut App| {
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

/// The root view. Page navigation and the design's theme tokens come next.
struct Shell {
    _ledger: Ledger,
}

impl Render for Shell {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .child("Stacktite")
    }
}
