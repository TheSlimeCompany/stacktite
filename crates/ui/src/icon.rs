//! The design's icons, embedded in the binary as SVG.
//!
//! Each file in `assets/icons/` is copied from its Paper board, with its stroke
//! width as drawn there. GPUI paints an SVG as a mask in one colour, so the
//! files are drawn in black and the colour comes from the view, which takes it
//! from [`theme`](crate::theme). An icon drawn at two stroke widths in the
//! design, such as the import arrow in the sidebar and in an empty state, gets
//! one file per width.
//!
//! This module holds the icons and nothing else: no layout or state.

use gpui::{Pixels, Rgba, Svg, prelude::*, svg};

/// An icon from the design.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    /// The Stacktite mark, beside the wordmark. 16 px grid, filled.
    Mark,
    /// Home, in the sidebar. 24 px grid, 1.5 stroke.
    Home,
    /// The Ledger, in the sidebar. 24 px grid, 1.5 stroke.
    Ledger,
    /// Trends, in the sidebar. 24 px grid, 1.5 stroke.
    Trends,
    /// Accounts, in the sidebar. 24 px grid, 1.5 stroke.
    Accounts,
    /// The storage line at the foot of the sidebar. 24 px grid, 1.75 stroke.
    Storage,
    /// A file coming in, in the "nothing yet" empty state. 24 px grid, 2 stroke.
    Import,
    /// Add, in a quiet button such as "Add an account". 24 px grid, 1.75 stroke.
    Plus,
    /// A field's error, before the sentence under it. 24 px grid, 2 stroke.
    Error,
    /// The column a list is sorted by, newest first, beside its head, as in
    /// the Ledger's "Date". 24 px grid, 2 stroke.
    SortDown,
    /// Closes a sheet, in the corner of its header. 24 px grid, 1.5 stroke.
    Close,
    /// Opens a menu, at the end of a select such as the import sheet's
    /// account. 24 px grid, 1.75 stroke.
    ChevronDown,
}

impl Icon {
    /// Every icon, so the tests can check each one parses.
    #[cfg(test)]
    const ALL: [Icon; 12] = [
        Icon::Mark,
        Icon::Home,
        Icon::Ledger,
        Icon::Trends,
        Icon::Accounts,
        Icon::Storage,
        Icon::Import,
        Icon::Plus,
        Icon::Error,
        Icon::SortDown,
        Icon::Close,
        Icon::ChevronDown,
    ];

    /// The SVG source.
    fn data(self) -> &'static [u8] {
        match self {
            Icon::Mark => include_bytes!("../assets/icons/mark.svg"),
            Icon::Home => include_bytes!("../assets/icons/home.svg"),
            Icon::Ledger => include_bytes!("../assets/icons/ledger.svg"),
            Icon::Trends => include_bytes!("../assets/icons/trends.svg"),
            Icon::Accounts => include_bytes!("../assets/icons/accounts.svg"),
            Icon::Storage => include_bytes!("../assets/icons/storage.svg"),
            Icon::Import => include_bytes!("../assets/icons/import.svg"),
            Icon::Plus => include_bytes!("../assets/icons/plus.svg"),
            Icon::Error => include_bytes!("../assets/icons/error.svg"),
            Icon::SortDown => include_bytes!("../assets/icons/sort-down.svg"),
            Icon::Close => include_bytes!("../assets/icons/close.svg"),
            Icon::ChevronDown => include_bytes!("../assets/icons/chevron-down.svg"),
        }
    }

    /// The icon as an element, `size` square and painted in `colour`.
    /// Style it further, for example with `group_hover`, like any SVG element.
    pub fn render(self, size: Pixels, colour: Rgba) -> Svg {
        svg()
            .data(self.data())
            .size(size)
            .flex_none()
            .text_color(colour)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// GPUI parses an icon only when it first paints it and logs a bad one
    /// rather than failing, so a broken file would show as a gap. Parse each
    /// one here with the same renderer.
    #[test]
    fn every_icon_is_an_svg_the_renderer_can_parse() {
        let renderer = gpui::SvgRenderer::new(std::sync::Arc::new(()));
        for icon in Icon::ALL {
            assert!(
                renderer.render_single_frame(icon.data(), 1.0).is_ok(),
                "{icon:?} does not parse"
            );
        }
    }
}
