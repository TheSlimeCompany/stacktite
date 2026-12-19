use gpui::FocusHandle;

pub(crate) fn tab_stop(handle: &FocusHandle, tab_stop: bool) -> &FocusHandle {
    handle.clone().tab_stop(tab_stop);
    handle
}

pub(crate) fn control(handle: &FocusHandle, disabled: bool) -> &FocusHandle {
    tab_stop(handle, takes_tab(disabled))
}

fn takes_tab(disabled: bool) -> bool {
    !disabled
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
}
