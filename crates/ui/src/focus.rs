use gpui::{BoxShadow, FocusHandle, point, px};

use crate::popover::ring;
use crate::theme;

pub(crate) fn tab_stop(handle: &FocusHandle, tab_stop: bool) -> &FocusHandle {
    handle.clone().tab_stop(tab_stop);
    handle
}

pub(crate) fn control(handle: &FocusHandle, disabled: bool) -> &FocusHandle {
    tab_stop(handle, takes_tab(disabled))
}

pub(crate) fn accent_bar() -> BoxShadow {
    BoxShadow {
        offset: point(px(2.), px(0.)),
        ..ring(theme::COLOR_ACCENT, 0., true)
    }
}

fn takes_tab(disabled: bool) -> bool {
    !disabled
}

pub(crate) fn cycle(current: Option<usize>, len: usize, forward: bool) -> usize {
    if len == 0 {
        return 0;
    }
    match (current, forward) {
        (Some(index), true) => (index + 1) % len,
        (Some(index), false) => (index + len - 1) % len,
        (None, true) => 0,
        (None, false) => len - 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_enabled_control_is_a_tab_stop() {
        assert!(takes_tab(false));
    }

    #[test]
    fn a_disabled_control_is_not_a_tab_stop() {
        assert!(!takes_tab(true));
    }

    #[test]
    fn tab_wraps_round_the_controls_it_is_given() {
        assert_eq!(cycle(Some(0), 3, true), 1);
        assert_eq!(cycle(Some(2), 3, true), 0);
        assert_eq!(cycle(Some(0), 3, false), 2);
        assert_eq!(cycle(None, 3, true), 0);
        assert_eq!(cycle(None, 3, false), 2);
        assert_eq!(cycle(None, 0, true), 0);
    }
}
