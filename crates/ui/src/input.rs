//! A single-line text input, drawn to the Inputs spec in the Paper design
//! file: a well with a ground fill and a hairline edge, which lights up with
//! an accent edge and a soft accent glow when focused. An input the form has
//! marked invalid keeps a broken edge, focused or not, and its focus glow is
//! broken-edge instead of accent-soft (the "Inputs · focused with error"
//! board, option A).
//!
//! It handles typing, input-method composition (IME), caret movement by
//! grapheme and by word, selection with the mouse and the keyboard, copy, cut
//! and paste, and scrolls sideways to keep the caret in view. It knows nothing
//! about what the text means: labels, validation and error messages belong to
//! the form that uses it, which reads the text and listens for
//! [`TextInputEvent`]s.
//!
//! Call [`bind_keys`] once at start-up so its keyboard shortcuts work.
//!
//! The editing rules live in [`edit`], apart from GPUI, so they can be tested
//! without a window. This module adapts them to GPUI: actions, mouse
//! handling, the platform input handler and painting.
//!
//! The structure follows the `input` example in the GPUI repository
//! (Apache-2.0, <https://github.com/zed-industries/gpui>). The component is
//! kept small so it can be swapped for `gpui-base`'s input if that crate moves
//! to official `gpui`.

mod edit;

use std::ops::Range;

use gpui::{
    App, Bounds, BoxShadow, ClipboardItem, ContentMask, Context, CursorStyle, DispatchPhase,
    ElementId, ElementInputHandler, Entity, EntityInputHandler, EventEmitter, FocusHandle,
    Focusable, GlobalElementId, KeyBinding, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, PaintQuad, Pixels, Point, ShapedLine, SharedString, Style, Subscription,
    TextAlign, TextRun, UTF16Selection, UnderlineStyle, Window, actions, div, fill, point,
    prelude::*, px, relative, size,
};

use crate::theme;
use edit::{EditState, right_align_offset, scroll_to_show};

/// The key context the input's shortcuts are bound in.
pub const KEY_CONTEXT: &str = "TextInput";

/// Width of the caret, from the Paper Inputs board.
const CARET_WIDTH: Pixels = px(1.);
/// Height of the caret, from the Paper Inputs board; it is centred on the line.
const CARET_HEIGHT: Pixels = px(14.);
/// Height of a [`TextInput::compact`] field, from the "Import sheet" board.
const COMPACT_HEIGHT: Pixels = px(26.);

actions!(
    text_input,
    [
        /// Deletes the selection, or the grapheme before the caret.
        Backspace,
        /// Deletes the selection, or the grapheme after the caret.
        Delete,
        /// Deletes the selection, or the word before the caret.
        DeleteWordLeft,
        /// Deletes the selection, or the word after the caret.
        DeleteWordRight,
        /// Moves the caret back one grapheme, or to the start of the selection.
        Left,
        /// Moves the caret on one grapheme, or to the end of the selection.
        Right,
        /// Moves the caret to the start of the word before it.
        WordLeft,
        /// Moves the caret to the end of the word after it.
        WordRight,
        /// Extends the selection back one grapheme.
        SelectLeft,
        /// Extends the selection on one grapheme.
        SelectRight,
        /// Extends the selection to the start of the word before the caret.
        SelectWordLeft,
        /// Extends the selection to the end of the word after the caret.
        SelectWordRight,
        /// Moves the caret to the start of the text.
        Home,
        /// Moves the caret to the end of the text.
        End,
        /// Extends the selection to the start of the text.
        SelectToHome,
        /// Extends the selection to the end of the text.
        SelectToEnd,
        /// Selects the whole text.
        SelectAll,
        /// Copies the selection to the clipboard.
        Copy,
        /// Copies the selection to the clipboard and deletes it.
        Cut,
        /// Replaces the selection with the clipboard's text, on one line.
        Paste,
        /// Emits [`TextInputEvent::Submitted`], for the form to act on.
        Submit,
        /// Opens the platform's character palette, where it has one.
        ShowCharacterPalette,
    ]
);

/// Registers the input's keyboard shortcuts. Call it once at start-up.
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys(key_bindings());
}

/// The input's keyboard shortcuts, following each platform's own conventions:
/// ⌘ and ⌥ on macOS, Ctrl elsewhere.
fn key_bindings() -> Vec<KeyBinding> {
    let context = Some(KEY_CONTEXT);
    let mut bindings = vec![
        KeyBinding::new("backspace", Backspace, context),
        KeyBinding::new("shift-backspace", Backspace, context),
        KeyBinding::new("delete", Delete, context),
        KeyBinding::new("left", Left, context),
        KeyBinding::new("right", Right, context),
        KeyBinding::new("shift-left", SelectLeft, context),
        KeyBinding::new("shift-right", SelectRight, context),
        KeyBinding::new("home", Home, context),
        KeyBinding::new("end", End, context),
        KeyBinding::new("shift-home", SelectToHome, context),
        KeyBinding::new("shift-end", SelectToEnd, context),
        KeyBinding::new("enter", Submit, context),
    ];
    if cfg!(target_os = "macos") {
        bindings.extend([
            KeyBinding::new("alt-backspace", DeleteWordLeft, context),
            KeyBinding::new("alt-delete", DeleteWordRight, context),
            KeyBinding::new("alt-left", WordLeft, context),
            KeyBinding::new("alt-right", WordRight, context),
            KeyBinding::new("alt-shift-left", SelectWordLeft, context),
            KeyBinding::new("alt-shift-right", SelectWordRight, context),
            KeyBinding::new("cmd-left", Home, context),
            KeyBinding::new("cmd-right", End, context),
            KeyBinding::new("cmd-shift-left", SelectToHome, context),
            KeyBinding::new("cmd-shift-right", SelectToEnd, context),
            KeyBinding::new("cmd-a", SelectAll, context),
            KeyBinding::new("cmd-c", Copy, context),
            KeyBinding::new("cmd-x", Cut, context),
            KeyBinding::new("cmd-v", Paste, context),
            KeyBinding::new("ctrl-cmd-space", ShowCharacterPalette, context),
        ]);
    } else {
        bindings.extend([
            KeyBinding::new("ctrl-backspace", DeleteWordLeft, context),
            KeyBinding::new("ctrl-delete", DeleteWordRight, context),
            KeyBinding::new("ctrl-left", WordLeft, context),
            KeyBinding::new("ctrl-right", WordRight, context),
            KeyBinding::new("ctrl-shift-left", SelectWordLeft, context),
            KeyBinding::new("ctrl-shift-right", SelectWordRight, context),
            KeyBinding::new("ctrl-a", SelectAll, context),
            KeyBinding::new("ctrl-c", Copy, context),
            KeyBinding::new("ctrl-insert", Copy, context),
            KeyBinding::new("ctrl-x", Cut, context),
            KeyBinding::new("shift-delete", Cut, context),
            KeyBinding::new("ctrl-v", Paste, context),
            KeyBinding::new("shift-insert", Paste, context),
        ]);
    }
    bindings
}

/// What a [`TextInput`] tells the view that owns it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextInputEvent {
    /// The text changed, by typing, deleting, pasting, composing or [`TextInput::set_text`].
    Changed,
    /// The user pressed Enter.
    Submitted,
    /// The input lost focus.
    Blurred,
}

/// A single-line text input. Create it with `cx.new(|cx| TextInput::new(window, cx))`,
/// render it as a child, and read it with [`TextInput::text`].
///
/// It fills the width its parent gives it and is [`theme::SPACING_CONTROL`]
/// tall, or 26px when [`compact`](TextInput::compact). A disabled input shows at [`theme::OPACITY_DISABLED`], cannot take
/// focus and ignores the mouse and keyboard. An invalid input (see
/// [`TextInput::set_invalid`]) draws a broken edge. An enabled input is a
/// tab stop.
///
/// For money, the Inputs board's labelled field puts the currency symbol
/// before the text as a faint prefix ([`TextInput::with_prefix`]) and
/// right-aligns the figure ([`TextInput::align_right`]).
pub struct TextInput {
    focus_handle: FocusHandle,
    state: EditState,
    placeholder: SharedString,
    /// Faint text before the field's text, such as a currency symbol.
    prefix: Option<SharedString>,
    /// Whether the text sits against the right edge, as money does.
    align_right: bool,
    /// Whether the field is the compact one set inside a line of text.
    compact: bool,
    disabled: bool,
    invalid: bool,
    /// How far the text is scrolled left to keep the caret in view.
    scroll_x: Pixels,
    /// How far right-aligned text that fits is moved right, from the last frame.
    align_x: Pixels,
    /// The line and where it was painted, from the last frame, for mapping
    /// pointer positions and input-method queries to offsets.
    last_layout: Option<ShapedLine>,
    last_bounds: Option<Bounds<Pixels>>,
    /// True while the left button is held after pressing it in the input.
    is_selecting: bool,
    _blur: Subscription,
}

impl EventEmitter<TextInputEvent> for TextInput {}

impl Focusable for TextInput {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl TextInput {
    /// An empty, enabled input with no placeholder.
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus_handle = cx.focus_handle();
        let blur = cx.on_blur(&focus_handle, window, |input, _, cx| {
            input.is_selecting = false;
            cx.emit(TextInputEvent::Blurred);
            cx.notify();
        });
        TextInput {
            focus_handle,
            state: EditState::default(),
            placeholder: SharedString::default(),
            prefix: None,
            align_right: false,
            compact: false,
            disabled: false,
            invalid: false,
            scroll_x: px(0.),
            align_x: px(0.),
            last_layout: None,
            last_bounds: None,
            is_selecting: false,
            _blur: blur,
        }
    }

    /// Sets the placeholder, shown in faint ink while the input is empty. It
    /// says what goes there ("Account name"), never "Enter value".
    pub fn with_placeholder(mut self, placeholder: impl Into<SharedString>) -> Self {
        self.placeholder = placeholder.into();
        self
    }

    /// Sets faint text shown before the field's text, such as "£". It is
    /// not part of the text.
    pub fn with_prefix(mut self, prefix: impl Into<SharedString>) -> Self {
        self.prefix = Some(prefix.into());
        self
    }

    /// Sets the text, the placeholder and the caret against the right edge,
    /// as money is on the Inputs board. Text too long for the field scrolls
    /// as it does when left-aligned.
    pub fn align_right(mut self) -> Self {
        self.align_right = true;
        self
    }

    /// Makes the field the compact one set inside a sentence, such as the
    /// import sheet's pending status: 26px tall with 8px sides, from the
    /// "Import sheet" board, rather than [`theme::SPACING_CONTROL`].
    pub fn compact(mut self) -> Self {
        self.compact = true;
        self
    }

    /// Sets the starting text, with the caret at its end.
    pub fn with_text(mut self, text: &str) -> Self {
        self.state = EditState::new(text);
        self
    }

    /// The text as typed. It is never trimmed and never holds a line break.
    pub fn text(&self) -> &str {
        self.state.text()
    }

    /// Replaces the text, puts the caret at its end and emits [`TextInputEvent::Changed`].
    pub fn set_text(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.state = EditState::new(text);
        self.text_changed(window, cx);
    }

    pub fn set_placeholder(
        &mut self,
        placeholder: impl Into<SharedString>,
        cx: &mut Context<Self>,
    ) {
        self.placeholder = placeholder.into();
        cx.notify();
    }

    /// Replaces the prefix, or removes it with `None`.
    pub fn set_prefix(&mut self, prefix: Option<SharedString>, cx: &mut Context<Self>) {
        self.prefix = prefix;
        cx.notify();
    }

    pub fn is_disabled(&self) -> bool {
        self.disabled
    }

    pub fn is_invalid(&self) -> bool {
        self.invalid
    }

    /// Marks the text as wrong, or right again. An invalid input draws a
    /// broken edge until it is cleared, whether or not it has focus; focus
    /// adds a broken-edge glow. The input never sets this itself, and it
    /// never shows why the text is wrong: the form that validates the text
    /// calls this and shows the error sentence and icon under the field, so
    /// colour is never the only cue.
    pub fn set_invalid(&mut self, invalid: bool, cx: &mut Context<Self>) {
        self.invalid = invalid;
        cx.notify();
    }

    /// Enables or disables the input. Disabling a focused input blurs it.
    pub fn set_disabled(&mut self, disabled: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.disabled = disabled;
        if disabled {
            self.is_selecting = false;
            if self.focus_handle.is_focused(window) {
                window.blur(cx);
            }
        }
        cx.notify();
    }

    /// Call after any change to the text: tells the platform, the owner and the renderer.
    fn text_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.notify_text_input_changed(&self.focus_handle);
        cx.emit(TextInputEvent::Changed);
        cx.notify();
    }

    /// Call after a change to the selection alone.
    fn selection_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    /// Applies a selection change made by `change`.
    fn select(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut EditState),
    ) {
        change(&mut self.state);
        self.selection_changed(window, cx);
    }

    /// Applies a deletion made by `delete`, which returns false when there
    /// was nothing to delete; then the platform's bell sounds instead.
    fn delete_with(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        delete: impl FnOnce(&mut EditState) -> bool,
    ) {
        if delete(&mut self.state) {
            self.text_changed(window, cx);
        } else {
            window.play_system_bell();
        }
    }

    fn backspace(&mut self, _: &Backspace, window: &mut Window, cx: &mut Context<Self>) {
        self.delete_with(window, cx, EditState::delete_backward);
    }

    fn delete(&mut self, _: &Delete, window: &mut Window, cx: &mut Context<Self>) {
        self.delete_with(window, cx, EditState::delete_forward);
    }

    fn delete_word_left(
        &mut self,
        _: &DeleteWordLeft,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.delete_with(window, cx, EditState::delete_word_backward);
    }

    fn delete_word_right(
        &mut self,
        _: &DeleteWordRight,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.delete_with(window, cx, EditState::delete_word_forward);
    }

    fn left(&mut self, _: &Left, window: &mut Window, cx: &mut Context<Self>) {
        self.select(window, cx, EditState::move_left);
    }

    fn right(&mut self, _: &Right, window: &mut Window, cx: &mut Context<Self>) {
        self.select(window, cx, EditState::move_right);
    }

    fn word_left(&mut self, _: &WordLeft, window: &mut Window, cx: &mut Context<Self>) {
        self.select(window, cx, |state| {
            state.move_to(state.previous_word_start(state.cursor()))
        });
    }

    fn word_right(&mut self, _: &WordRight, window: &mut Window, cx: &mut Context<Self>) {
        self.select(window, cx, |state| {
            state.move_to(state.next_word_end(state.cursor()))
        });
    }

    fn select_left(&mut self, _: &SelectLeft, window: &mut Window, cx: &mut Context<Self>) {
        self.select(window, cx, |state| {
            state.select_to(state.previous_grapheme(state.cursor()))
        });
    }

    fn select_right(&mut self, _: &SelectRight, window: &mut Window, cx: &mut Context<Self>) {
        self.select(window, cx, |state| {
            state.select_to(state.next_grapheme(state.cursor()))
        });
    }

    fn select_word_left(
        &mut self,
        _: &SelectWordLeft,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select(window, cx, |state| {
            state.select_to(state.previous_word_start(state.cursor()))
        });
    }

    fn select_word_right(
        &mut self,
        _: &SelectWordRight,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select(window, cx, |state| {
            state.select_to(state.next_word_end(state.cursor()))
        });
    }

    fn home(&mut self, _: &Home, window: &mut Window, cx: &mut Context<Self>) {
        self.select(window, cx, |state| state.move_to(0));
    }

    fn end(&mut self, _: &End, window: &mut Window, cx: &mut Context<Self>) {
        self.select(window, cx, |state| state.move_to(state.text().len()));
    }

    fn select_to_home(&mut self, _: &SelectToHome, window: &mut Window, cx: &mut Context<Self>) {
        self.select(window, cx, |state| state.select_to(0));
    }

    fn select_to_end(&mut self, _: &SelectToEnd, window: &mut Window, cx: &mut Context<Self>) {
        self.select(window, cx, |state| state.select_to(state.text().len()));
    }

    fn select_all(&mut self, _: &SelectAll, window: &mut Window, cx: &mut Context<Self>) {
        self.select(window, cx, EditState::select_all);
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        let selected = self.state.selected_text();
        if !selected.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(selected.to_owned()));
        }
    }

    fn cut(&mut self, _: &Cut, window: &mut Window, cx: &mut Context<Self>) {
        let selected = self.state.selected_text();
        if !selected.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(selected.to_owned()));
            self.state.replace(None, "");
            self.text_changed(window, cx);
        }
    }

    fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.state.replace(None, &text);
            self.text_changed(window, cx);
        }
    }

    fn submit(&mut self, _: &Submit, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(TextInputEvent::Submitted);
    }

    fn show_character_palette(
        &mut self,
        _: &ShowCharacterPalette,
        window: &mut Window,
        _: &mut Context<Self>,
    ) {
        window.show_character_palette();
    }

    /// One click places the caret (or, with Shift, extends the selection),
    /// two select a word and three select everything.
    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.is_selecting = true;
        window.request_virtual_keyboard();
        let offset = self.index_for_mouse_position(event.position);
        self.select(window, cx, |state| match event.click_count {
            1 if event.modifiers.shift => state.select_to(offset),
            1 => state.move_to(offset),
            2 => state.select_range(state.segment_at(offset)),
            _ => state.select_all(),
        });
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.is_selecting = false;
    }

    /// Extends a drag selection. It is called for moves anywhere in the
    /// window, so dragging past either end of the field keeps selecting and
    /// scrolls the text.
    fn on_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_selecting && event.dragging() {
            let offset = self.index_for_mouse_position(event.position);
            self.select(window, cx, |state| state.select_to(offset));
        }
    }

    /// The text offset nearest a pointer position, allowing for scrolling.
    fn index_for_mouse_position(&self, position: Point<Pixels>) -> usize {
        let (Some(bounds), Some(line)) = (self.last_bounds, self.last_layout.as_ref()) else {
            return 0;
        };
        if self.state.text().is_empty() || line.text.as_ref() != self.state.text() {
            return 0;
        }
        line.closest_index_for_x(position.x - bounds.left() + self.line_shift())
    }

    /// How far left of the text area's left edge the line starts: the scroll,
    /// less the room right-aligned text leaves before it.
    fn line_shift(&self) -> Pixels {
        self.scroll_x - self.align_x
    }

    /// The last painted line, if it still shows the current text (not the placeholder).
    fn current_layout(&self) -> Option<&ShapedLine> {
        self.last_layout
            .as_ref()
            .filter(|line| line.text.as_ref() == self.state.text())
    }

    /// The field's edge, drawn as box shadows as in the Paper spec: a 1px
    /// inset edge, plus a 3px glow when focused. The edge is a hairline, or
    /// accent when focused; an invalid field's edge is broken either way, and
    /// its glow is broken-edge, so focus never changes the edge's colour.
    fn edge(focused: bool, invalid: bool) -> Vec<BoxShadow> {
        let shadow = |colour: gpui::Rgba, spread: f32, inset: bool| BoxShadow {
            color: colour.into(),
            offset: point(px(0.), px(0.)),
            blur_radius: px(0.),
            spread_radius: px(spread),
            inset,
        };
        let (edge, glow) = match (invalid, focused) {
            (true, _) => (theme::COLOR_BROKEN, theme::COLOR_BROKEN_EDGE),
            (false, true) => (theme::COLOR_ACCENT, theme::COLOR_ACCENT_SOFT),
            (false, false) => (theme::COLOR_HAIRLINE, theme::COLOR_ACCENT_SOFT),
        };
        let mut shadows = vec![shadow(edge, 1., true)];
        if focused {
            shadows.push(shadow(glow, 3., false));
        }
        shadows
    }
}

impl EntityInputHandler for TextInput {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.state.range_from_utf16(&range_utf16);
        let range = range.start.min(range.end)..range.start.max(range.end);
        actual_range.replace(self.state.range_to_utf16(&range));
        Some(self.state.text()[range].to_owned())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.state.range_to_utf16(&self.state.selection()),
            reversed: self.state.is_reversed(),
        })
    }

    fn set_selected_text_range(
        &mut self,
        range_utf16: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = self.state.range_from_utf16(&range_utf16);
        self.select(window, cx, |state| state.select_range(range));
    }

    fn text_length_utf16(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(self.state.len_utf16())
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.state
            .marked()
            .map(|range| self.state.range_to_utf16(&range))
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.state.unmark();
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.disabled {
            return;
        }
        let range = range_utf16.map(|range| self.state.range_from_utf16(&range));
        self.state.replace(range, new_text);
        self.text_changed(window, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.disabled {
            return;
        }
        let range = range_utf16.map(|range| self.state.range_from_utf16(&range));
        self.state
            .replace_and_mark(range, new_text, new_selected_range_utf16);
        self.text_changed(window, cx);
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let line = self.current_layout()?;
        let range = self.state.range_from_utf16(&range_utf16);
        let left = bounds.left() - self.line_shift();
        Some(Bounds::from_corners(
            point(left + line.x_for_index(range.start), bounds.top()),
            point(left + line.x_for_index(range.end), bounds.bottom()),
        ))
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        let local = self.last_bounds?.localize(&point)?;
        let line = self.current_layout()?;
        let offset = line.closest_index_for_x(local.x + self.line_shift());
        Some(self.state.offset_to_utf16(offset))
    }
}

impl Render for TextInput {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = !self.disabled && self.focus_handle.is_focused(window);
        let field = div()
            .key_context(KEY_CONTEXT)
            .flex()
            .items_center()
            .w_full()
            .h(if self.compact {
                COMPACT_HEIGHT
            } else {
                theme::SPACING_CONTROL
            })
            .px(if self.compact {
                theme::SPACING_2
            } else {
                theme::SPACING_2_5
            })
            .bg(theme::COLOR_GROUND)
            .rounded(theme::RADIUS_MD)
            .shadow(Self::edge(focused, self.invalid))
            .font_family(theme::FONT_SANS)
            .font_weight(theme::FONT_WEIGHT_REGULAR)
            .text_size(theme::TEXT_LABEL)
            .line_height(theme::LEADING_LABEL)
            .text_color(theme::COLOR_INK)
            .when_some(self.prefix.clone(), |field, prefix| {
                field.gap(theme::SPACING_1_5).child(
                    div()
                        .flex_none()
                        .text_color(theme::COLOR_FAINT)
                        .child(prefix),
                )
            })
            .child(TextElement {
                input: cx.entity(),
                focused,
            });

        if self.disabled {
            return field.opacity(theme::OPACITY_DISABLED);
        }
        field
            .track_focus(&self.focus_handle)
            .tab_index(0)
            .cursor(CursorStyle::IBeam)
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::delete_word_left))
            .on_action(cx.listener(Self::delete_word_right))
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::word_left))
            .on_action(cx.listener(Self::word_right))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::select_word_left))
            .on_action(cx.listener(Self::select_word_right))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::select_to_home))
            .on_action(cx.listener(Self::select_to_end))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::submit))
            .on_action(cx.listener(Self::show_character_palette))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
    }
}

/// The line of text inside the field, with its selection and caret. It is
/// one line tall and takes the width the field's content box has left after
/// any prefix, and registers the input as the window's text input handler
/// while it is painted.
struct TextElement {
    input: Entity<TextInput>,
    focused: bool,
}

struct PrepaintState {
    line: ShapedLine,
    /// Where to paint the line: the element's origin, less the scroll.
    origin: Point<Pixels>,
    selection: Option<PaintQuad>,
    caret: Option<PaintQuad>,
}

impl Element for TextElement {
    type RequestLayoutState = ();
    type PrepaintState = PrepaintState;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style {
            flex_grow: 1.,
            flex_shrink: 1.,
            flex_basis: relative(0.).into(),
            ..Style::default()
        };
        style.min_size.width = px(0.).into();
        style.size.height = window.line_height().into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let input = self.input.read(cx);
        let state = &input.state;
        let style = window.text_style();

        let (display_text, colour): (SharedString, _) = if state.text().is_empty() {
            (input.placeholder.clone(), theme::COLOR_FAINT.into())
        } else {
            (state.text().to_owned().into(), style.color)
        };
        let run = TextRun {
            len: display_text.len(),
            font: style.font(),
            color: colour,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        // Text the input method is still composing is underlined.
        let runs = match state.marked() {
            Some(marked) => vec![
                TextRun {
                    len: marked.start,
                    ..run.clone()
                },
                TextRun {
                    len: marked.len(),
                    underline: Some(UnderlineStyle {
                        color: Some(run.color),
                        thickness: px(1.),
                        wavy: false,
                    }),
                    ..run.clone()
                },
                TextRun {
                    len: display_text.len() - marked.end,
                    ..run
                },
            ]
            .into_iter()
            .filter(|run| run.len > 0)
            .collect(),
            None => vec![run],
        };
        let font_size = style.font_size.to_pixels(window.rem_size());
        let line = window
            .text_system()
            .shape_line(display_text, font_size, &runs, None);

        let selection = state.selection();
        let (cursor_x, text_width) = if state.text().is_empty() {
            (px(0.), px(0.))
        } else {
            (line.x_for_index(state.cursor()), line.width)
        };
        let scroll_x = px(scroll_to_show(
            f32::from(input.scroll_x),
            f32::from(cursor_x),
            f32::from(CARET_WIDTH),
            f32::from(text_width),
            f32::from(bounds.size.width),
        ));
        // Right-aligned text that fits sits against the right edge, leaving
        // room for the caret after it. An empty field's caret sits there too.
        let align = |width: Pixels| {
            px(right_align_offset(
                f32::from(width),
                f32::from(CARET_WIDTH),
                f32::from(bounds.size.width),
            ))
        };
        let align_x = if input.align_right {
            align(text_width)
        } else {
            px(0.)
        };
        let left = bounds.left() - scroll_x + align_x;
        // The placeholder isn't the text, so it lines up on its own: against
        // the caret on the right, or at the start on the left.
        let line_left = if state.text().is_empty() && input.align_right {
            bounds.left() + align(line.width)
        } else {
            left
        };

        let selection_quad = (self.focused && !selection.is_empty()).then(|| {
            fill(
                Bounds::from_corners(
                    point(left + line.x_for_index(selection.start), bounds.top()),
                    point(left + line.x_for_index(selection.end), bounds.bottom()),
                ),
                theme::COLOR_ACCENT_SOFT,
            )
        });
        let caret = (self.focused && selection.is_empty()).then(|| {
            fill(
                Bounds::new(
                    point(
                        left + cursor_x,
                        bounds.top() + (bounds.size.height - CARET_HEIGHT) / 2.,
                    ),
                    size(CARET_WIDTH, CARET_HEIGHT),
                ),
                theme::COLOR_INK,
            )
        });

        self.input.update(cx, |input, _| {
            input.scroll_x = scroll_x;
            input.align_x = align_x;
        });
        PrepaintState {
            line,
            origin: point(line_left, bounds.top()),
            selection: selection_quad,
            caret,
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus_handle = self.input.read(cx).focus_handle.clone();
        if self.focused {
            window.handle_input(
                &focus_handle,
                ElementInputHandler::new(bounds, self.input.clone()),
                cx,
            );
        }
        if self.focused {
            let input = self.input.clone();
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                if phase == DispatchPhase::Bubble {
                    input.update(cx, |input, cx| input.on_mouse_move(event, window, cx));
                }
            });
        }
        // Text scrolled out of the field is clipped. The caret may sit just
        // past the last glyph, so the mask leaves room for it.
        let mask = ContentMask {
            bounds: Bounds::new(
                bounds.origin,
                size(bounds.size.width + CARET_WIDTH, bounds.size.height),
            ),
        };
        let line_height = window.line_height();
        window.with_content_mask(Some(mask), |window| {
            if let Some(selection) = prepaint.selection.take() {
                window.paint_quad(selection);
            }
            // Painting fails only if a glyph cannot be rasterised; the line
            // is then left out of this frame rather than taking the app down.
            prepaint
                .line
                .paint(
                    prepaint.origin,
                    line_height,
                    TextAlign::Left,
                    None,
                    window,
                    cx,
                )
                .ok();
            if let Some(caret) = prepaint.caret.take() {
                window.paint_quad(caret);
            }
        });

        let line = prepaint.line.clone();
        self.input.update(cx, |input, _| {
            input.last_layout = Some(line);
            input.last_bounds = Some(bounds);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_key_binding_parses() {
        // KeyBinding::new panics on a keystroke it cannot parse.
        let bindings = key_bindings();
        assert!(bindings.len() > 20);
    }

    #[test]
    fn copy_cut_and_paste_are_bound_on_this_platform() {
        let bindings = key_bindings();
        for action in [&Copy as &dyn gpui::Action, &Cut, &Paste, &SelectAll] {
            assert!(
                bindings
                    .iter()
                    .any(|binding| binding.action().partial_eq(action)),
                "{} has no shortcut",
                action.name()
            );
        }
    }

    fn colours(shadows: &[BoxShadow]) -> Vec<(gpui::Hsla, f32, bool)> {
        shadows
            .iter()
            .map(|s| (s.color, f32::from(s.spread_radius), s.inset))
            .collect()
    }

    #[test]
    fn a_valid_input_has_a_hairline_and_an_accent_ring_when_focused() {
        assert_eq!(
            colours(&TextInput::edge(false, false)),
            [(theme::COLOR_HAIRLINE.into(), 1., true)]
        );
        assert_eq!(
            colours(&TextInput::edge(true, false)),
            [
                (theme::COLOR_ACCENT.into(), 1., true),
                (theme::COLOR_ACCENT_SOFT.into(), 3., false)
            ]
        );
    }

    #[test]
    fn an_invalid_input_keeps_its_broken_edge_and_glows_broken_when_focused() {
        assert_eq!(
            colours(&TextInput::edge(false, true)),
            [(theme::COLOR_BROKEN.into(), 1., true)]
        );
        assert_eq!(
            colours(&TextInput::edge(true, true)),
            [
                (theme::COLOR_BROKEN.into(), 1., true),
                (theme::COLOR_BROKEN_EDGE.into(), 3., false)
            ]
        );
    }
}
