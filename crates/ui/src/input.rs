// The structure follows the `input` example in the GPUI repository
// (Apache-2.0, https://github.com/zed-industries/gpui).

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

use crate::focus;
use crate::theme;
use edit::{EditState, right_align_offset, scroll_to_show};

pub const KEY_CONTEXT: &str = "TextInput";

const CARET_WIDTH: Pixels = px(1.);
const CARET_HEIGHT: Pixels = px(14.);
const COMPACT_HEIGHT: Pixels = px(26.);

actions!(
    text_input,
    [
        Backspace,
        Delete,
        DeleteWordLeft,
        DeleteWordRight,
        Left,
        Right,
        WordLeft,
        WordRight,
        SelectLeft,
        SelectRight,
        SelectWordLeft,
        SelectWordRight,
        Home,
        End,
        SelectToHome,
        SelectToEnd,
        SelectAll,
        Copy,
        Cut,
        Paste,
        Submit,
        ShowCharacterPalette,
    ]
);

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys(key_bindings());
}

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextInputEvent {
    Changed,
    Submitted,
    Blurred,
}

pub struct TextInput {
    focus_handle: FocusHandle,
    state: EditState,
    placeholder: SharedString,
    prefix: Option<SharedString>,
    align_right: bool,
    compact: bool,
    disabled: bool,
    invalid: bool,
    scroll_x: Pixels,
    align_x: Pixels,
    last_layout: Option<ShapedLine>,
    last_bounds: Option<Bounds<Pixels>>,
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

    pub fn with_placeholder(mut self, placeholder: impl Into<SharedString>) -> Self {
        self.placeholder = placeholder.into();
        self
    }

    pub fn with_prefix(mut self, prefix: impl Into<SharedString>) -> Self {
        self.prefix = Some(prefix.into());
        self
    }

    pub fn align_right(mut self) -> Self {
        self.align_right = true;
        self
    }

    pub fn compact(mut self) -> Self {
        self.compact = true;
        self
    }

    pub fn with_text(mut self, text: &str) -> Self {
        self.state = EditState::new(text);
        self
    }

    pub fn text(&self) -> &str {
        self.state.text()
    }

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

    pub fn set_invalid(&mut self, invalid: bool, cx: &mut Context<Self>) {
        self.invalid = invalid;
        cx.notify();
    }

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

    fn text_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.notify_text_input_changed(&self.focus_handle);
        cx.emit(TextInputEvent::Changed);
        cx.notify();
    }

    fn selection_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    fn select(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut EditState),
    ) {
        change(&mut self.state);
        self.selection_changed(window, cx);
    }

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

    fn index_for_mouse_position(&self, position: Point<Pixels>) -> usize {
        let (Some(bounds), Some(line)) = (self.last_bounds, self.last_layout.as_ref()) else {
            return 0;
        };
        if self.state.text().is_empty() || line.text.as_ref() != self.state.text() {
            return 0;
        }
        line.closest_index_for_x(position.x - bounds.left() + self.line_shift())
    }

    fn line_shift(&self) -> Pixels {
        self.scroll_x - self.align_x
    }

    fn current_layout(&self) -> Option<&ShapedLine> {
        self.last_layout
            .as_ref()
            .filter(|line| line.text.as_ref() == self.state.text())
    }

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
            .track_focus(focus::control(&self.focus_handle, self.disabled))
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

struct TextElement {
    input: Entity<TextInput>,
    focused: bool,
}

struct PrepaintState {
    line: ShapedLine,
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
