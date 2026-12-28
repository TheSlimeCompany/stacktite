use gpui::{Pixels, Rgba, Svg, prelude::*, svg};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Mark,
    Home,
    Ledger,
    LedgerLarge,
    Trends,
    Accounts,
    Storage,
    Review,
    Import,
    Settings,
    Plus,
    Check,
    Error,
    Restart,
    SortDown,
    Close,
    ChevronDown,
    ChevronLeft,
    ChevronRight,
    Transfer,
    Rule,
    Search,
    Tag,
    WindowClose,
    WindowMinimise,
    WindowMaximise,
}

impl Icon {
    #[cfg(test)]
    const ALL: [Icon; 26] = [
        Icon::Mark,
        Icon::Home,
        Icon::Ledger,
        Icon::LedgerLarge,
        Icon::Trends,
        Icon::Accounts,
        Icon::Storage,
        Icon::Review,
        Icon::Import,
        Icon::Settings,
        Icon::Plus,
        Icon::Check,
        Icon::Error,
        Icon::Restart,
        Icon::SortDown,
        Icon::Close,
        Icon::ChevronDown,
        Icon::ChevronLeft,
        Icon::ChevronRight,
        Icon::Transfer,
        Icon::Rule,
        Icon::Search,
        Icon::Tag,
        Icon::WindowClose,
        Icon::WindowMinimise,
        Icon::WindowMaximise,
    ];

    fn data(self) -> &'static [u8] {
        match self {
            Icon::Mark => include_bytes!("../assets/icons/mark.svg"),
            Icon::Home => include_bytes!("../assets/icons/home.svg"),
            Icon::Ledger => include_bytes!("../assets/icons/ledger.svg"),
            Icon::LedgerLarge => include_bytes!("../assets/icons/ledger-large.svg"),
            Icon::Trends => include_bytes!("../assets/icons/trends.svg"),
            Icon::Accounts => include_bytes!("../assets/icons/accounts.svg"),
            Icon::Storage => include_bytes!("../assets/icons/storage.svg"),
            Icon::Review => include_bytes!("../assets/icons/review.svg"),
            Icon::Import => include_bytes!("../assets/icons/import.svg"),
            Icon::Settings => include_bytes!("../assets/icons/settings.svg"),
            Icon::Plus => include_bytes!("../assets/icons/plus.svg"),
            Icon::Check => include_bytes!("../assets/icons/check.svg"),
            Icon::Error => include_bytes!("../assets/icons/error.svg"),
            Icon::Restart => include_bytes!("../assets/icons/restart.svg"),
            Icon::SortDown => include_bytes!("../assets/icons/sort-down.svg"),
            Icon::Close => include_bytes!("../assets/icons/close.svg"),
            Icon::ChevronDown => include_bytes!("../assets/icons/chevron-down.svg"),
            Icon::ChevronLeft => include_bytes!("../assets/icons/chevron-left.svg"),
            Icon::ChevronRight => include_bytes!("../assets/icons/chevron-right.svg"),
            Icon::Transfer => include_bytes!("../assets/icons/transfer.svg"),
            Icon::Rule => include_bytes!("../assets/icons/rule.svg"),
            Icon::Search => include_bytes!("../assets/icons/search.svg"),
            Icon::Tag => include_bytes!("../assets/icons/tag.svg"),
            Icon::WindowClose => include_bytes!("../assets/icons/window-close.svg"),
            Icon::WindowMinimise => include_bytes!("../assets/icons/window-minimise.svg"),
            Icon::WindowMaximise => include_bytes!("../assets/icons/window-maximise.svg"),
        }
    }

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
