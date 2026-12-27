use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    Anchor, AnchoredPositionMode, App, Bounds, BoxShadow, Context, Div, ElementId, Hsla, Pixels,
    Point, Rgba, Stateful, anchored, canvas, deferred, div, point, prelude::*, px, rgba,
};

use crate::theme;

pub(crate) const GAP: Pixels = theme::SPACING_1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldSize {
    LedgerCell,
    ReviewField,
}

impl FieldSize {
    pub(crate) fn height(self) -> Pixels {
        match self {
            FieldSize::LedgerCell => theme::SPACING_CELL_EDITOR,
            FieldSize::ReviewField => theme::SPACING_CONTROL,
        }
    }

    pub(crate) fn padding(self) -> Pixels {
        match self {
            FieldSize::LedgerCell => theme::SPACING_2,
            FieldSize::ReviewField => theme::SPACING_2_5,
        }
    }

    pub(crate) fn radius(self) -> Pixels {
        match self {
            FieldSize::LedgerCell => theme::RADIUS_SM,
            FieldSize::ReviewField => theme::RADIUS_MD,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Side {
    Below,
    Above,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Placement {
    field: Rc<Cell<Option<Bounds<Pixels>>>>,
    popover: Rc<Cell<Option<Bounds<Pixels>>>>,
}

impl Placement {
    pub(crate) fn field(&self) -> Option<Bounds<Pixels>> {
        self.field.get()
    }

    #[cfg(test)]
    pub(crate) fn popover(&self) -> Option<Bounds<Pixels>> {
        self.popover.get()
    }

    pub(crate) fn reopened(&mut self) {
        self.popover = Rc::default();
    }

    fn side(&self) -> Side {
        match (self.field.get(), self.popover.get()) {
            (Some(field), Some(popover)) if popover.top() < field.top() => Side::Above,
            _ => Side::Below,
        }
    }

    pub(crate) fn measure_field(&self) -> impl IntoElement + use<> {
        let field = self.field.clone();
        measure(move |bounds, _| field.set(Some(bounds)))
    }

    pub(crate) fn follow_field<V: 'static>(
        &self,
        cx: &mut Context<V>,
    ) -> impl IntoElement + use<V> {
        let field = self.field.clone();
        let view = cx.weak_entity();
        measure(move |bounds, cx| {
            if field.replace(Some(bounds)) != Some(bounds) {
                let view = view.clone();
                cx.defer(move |cx| {
                    view.update(cx, |_, cx| cx.notify()).ok();
                });
            }
        })
    }

    pub(crate) fn beside_field(&self, size: FieldSize, panel: Stateful<Div>) -> Div {
        let (corner, anchor, gap) = match (size, self.side()) {
            (FieldSize::LedgerCell, Side::Below) => (Anchor::BottomLeft, Anchor::TopLeft, GAP),
            (FieldSize::LedgerCell, Side::Above) => (Anchor::TopLeft, Anchor::BottomLeft, -GAP),
            (FieldSize::ReviewField, Side::Below) => (Anchor::BottomRight, Anchor::TopRight, GAP),
            (FieldSize::ReviewField, Side::Above) => (Anchor::TopRight, Anchor::BottomRight, -GAP),
        };
        let target = Bounds::new(Point::default(), gpui::size(px(0.), size.height()));
        let popover = self.popover.clone();
        let corner_of_field = match size {
            FieldSize::LedgerCell => div().left_0(),
            FieldSize::ReviewField => div().right_0(),
        };
        corner_of_field.absolute().top_0().size_0().child(deferred(
            anchored()
                .position_mode(AnchoredPositionMode::Local)
                .anchor(anchor)
                .attach(target, corner)
                .offset(point(px(0.), gap))
                .snap_to_window_with_margin(theme::SPACING_2)
                .child(
                    panel
                        .relative()
                        .child(measure(move |bounds, _| popover.set(Some(bounds)))),
                ),
        ))
    }
}

fn measure(report: impl Fn(Bounds<Pixels>, &mut App) + 'static) -> impl IntoElement {
    canvas(
        move |bounds, _window, cx| report(bounds, cx),
        |_bounds, (), _window, _cx| {},
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

pub(crate) fn separator() -> Div {
    div()
        .flex_none()
        .h(px(1.))
        .my(theme::SPACING_1)
        .bg(theme::COLOR_HAIRLINE)
}

pub(crate) fn panel(id: impl Into<ElementId>) -> Stateful<Div> {
    div()
        .id(id)
        .occlude()
        .w(theme::CONTAINER_POPOVER)
        .flex()
        .flex_col()
        .p(theme::SPACING_1)
        .rounded(theme::RADIUS_LG)
        .bg(theme::COLOR_SURFACE)
        .shadow(shadow())
}

pub(crate) fn option(id: impl Into<ElementId>, highlighted: bool) -> Stateful<Div> {
    div()
        .id(id)
        .h(theme::SPACING_CONTROL)
        .flex_none()
        .flex()
        .items_center()
        .gap(theme::SPACING_2)
        .px(theme::SPACING_2)
        .rounded(theme::RADIUS_SM)
        .cursor_pointer()
        .when(highlighted, |option| option.bg(theme::COLOR_SURFACE_HOVER))
}

pub(crate) fn label(colour: Rgba) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .overflow_hidden()
        .whitespace_nowrap()
        .text_ellipsis()
        .text_size(theme::TEXT_LABEL)
        .line_height(theme::LEADING_LABEL)
        .text_color(colour)
}

pub(crate) fn detail() -> Div {
    div()
        .flex_none()
        .text_size(theme::TEXT_META)
        .line_height(theme::LEADING_LABEL)
        .text_color(theme::COLOR_FAINT)
}

pub(crate) fn hint(keys: impl IntoIterator<Item = &'static str>) -> Div {
    div()
        .flex()
        .gap(theme::SPACING_3)
        .pt(theme::SPACING_2)
        .pb(theme::SPACING_1)
        .px(theme::SPACING_2)
        .border_t_1()
        .border_color(theme::COLOR_HAIRLINE)
        .text_size(theme::TEXT_META)
        .line_height(theme::LEADING_LABEL)
        .text_color(theme::COLOR_FAINT)
        .children(keys)
}

pub(crate) fn ring(colour: impl Into<Hsla>, spread: f32, inset: bool) -> BoxShadow {
    BoxShadow {
        color: colour.into(),
        offset: point(px(0.), px(0.)),
        blur_radius: px(0.),
        spread_radius: px(spread),
        inset,
    }
}

pub(crate) fn top_highlight() -> BoxShadow {
    BoxShadow {
        offset: point(px(0.), px(1.)),
        ..ring(theme::COLOR_HIGHLIGHT, 0., true)
    }
}

fn shadow() -> Vec<BoxShadow> {
    vec![
        BoxShadow {
            color: rgba(0x0000008C).into(),
            offset: point(px(0.), px(16.)),
            blur_radius: px(48.),
            spread_radius: px(0.),
            inset: false,
        },
        top_highlight(),
        ring(theme::COLOR_HAIRLINE_STRONG, 1., true),
    ]
}
