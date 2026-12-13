//! A window of text inputs in each state the Paper Inputs board shows, for
//! checking the input by hand: typing, selection, the clipboard and IME.
//!
//! Run it with `cargo run -p stacktite-ui --example text_input`. Click the
//! background to blur the inputs. The line under them shows the focused
//! input's text and the last event it sent.

use gpui::{
    App, Bounds, Context, Entity, FocusHandle, Focusable, SharedString, Window, WindowBounds,
    WindowOptions, div, prelude::*, px, size,
};
use stacktite_ui::input::TextInput;
use stacktite_ui::theme;

struct Demo {
    focus_handle: FocusHandle,
    name: Entity<TextInput>,
    payee: Entity<TextInput>,
    balance: Entity<TextInput>,
    disabled: Entity<TextInput>,
    status: SharedString,
}

impl Demo {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name = cx.new(|cx| TextInput::new(window, cx).with_placeholder("Joint saver"));
        let payee = cx.new(|cx| {
            TextInput::new(window, cx)
                .with_placeholder("Payee as it appears on the statement")
                .with_text("Corner shop · card 4417 · London, a long line that scrolls")
        });
        let balance = cx.new(|cx| {
            let mut input = TextInput::new(window, cx).with_text("2,184.36");
            input.set_invalid(true, cx);
            input
        });
        let disabled = cx.new(|cx| {
            let mut input = TextInput::new(window, cx).with_text("Current account");
            input.set_disabled(true, window, cx);
            input
        });
        for (label, input) in [
            ("Account name", &name),
            ("Payee", &payee),
            ("Balance", &balance),
        ] {
            cx.subscribe(input, move |demo, input, event, cx| {
                demo.status = format!("{label}: {event:?} · {:?}", input.read(cx).text()).into();
                cx.notify();
            })
            .detach();
        }
        let demo = Demo {
            focus_handle: cx.focus_handle(),
            name,
            payee,
            balance,
            disabled,
            status: "Click an input and type.".into(),
        };
        let name_focus = demo.name.focus_handle(cx);
        window.focus(&name_focus, cx);
        demo
    }
}

/// A field with a label above it in muted 12, as on the Paper Inputs board.
fn labelled(label: &'static str, input: &Entity<TextInput>) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .gap(theme::SPACING_1_5)
        .w(theme::CONTAINER_FIELD)
        .child(
            div()
                .text_size(theme::TEXT_META)
                .line_height(theme::LEADING_LABEL)
                .text_color(theme::COLOR_MUTED)
                .child(label),
        )
        .child(input.clone())
}

impl Render for Demo {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .track_focus(&self.focus_handle)
            .size_full()
            .bg(theme::COLOR_GROUND)
            .text_color(theme::COLOR_INK)
            .font_family(theme::FONT_SANS)
            .font_features(theme::font_features())
            .text_size(theme::TEXT_BODY)
            .line_height(theme::LEADING_BODY)
            .flex()
            .flex_col()
            .gap(theme::SPACING_6)
            .p(theme::SPACING_8)
            .child(labelled("Account name", &self.name))
            .child(labelled("Payee", &self.payee))
            .child(labelled("Balance (invalid)", &self.balance))
            .child(labelled("Disabled", &self.disabled))
            .child(
                div()
                    .text_size(theme::TEXT_META)
                    .text_color(theme::COLOR_FAINT)
                    .child(self.status.clone()),
            )
    }
}

fn main() {
    gpui_platform::application().run(|cx: &mut App| {
        if let Err(err) = theme::load_fonts(cx) {
            eprintln!("text_input: could not load the embedded fonts: {err:#}");
        }
        stacktite_ui::input::bind_keys(cx);
        let bounds = Bounds::centered(None, size(px(420.), px(440.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            |window, cx| cx.new(|cx| Demo::new(window, cx)),
        )
        .detach_and_log_err(cx);
        cx.on_window_closed(|cx, _| cx.quit()).detach();
        cx.activate(true);
    });
}
