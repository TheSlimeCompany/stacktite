// The structure follows the `input` example in the GPUI repository
// (Apache-2.0, https://github.com/zed-industries/gpui).

use gpui::{
    App, Bounds, ContentMask, DispatchPhase, ElementId, ElementInputHandler, Entity,
    GlobalElementId, LayoutId, MouseMoveEvent, PaintQuad, Pixels, Point, ShapedLine, SharedString,
    Style, TextAlign, TextRun, UnderlineStyle, Window, fill, point, prelude::*, px, relative, size,
};

use super::edit::{right_align_offset, scroll_to_show};
use super::{CARET_HEIGHT, CARET_WIDTH, TextInput};
use crate::theme;

pub(super) struct TextElement {
    pub(super) input: Entity<TextInput>,
    pub(super) focused: bool,
}

pub(super) struct PrepaintState {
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
