//! Puts keyboard focus back on the input field the user was in when recording
//! started, so dictated text lands there even after they moved to another app.

use std::time::Duration;

use super::cache::wait_until;

/// The platform steps a restore is built from, kept apart so the order and the
/// give-up rules can be tested without a real desktop.
pub(crate) trait FocusSteps {
    /// The saved field (or, when none was saved, its window) has keyboard focus,
    /// and the browser shows the saved tab.
    fn has_focus(&self) -> bool;
    fn window_gone(&self) -> bool;
    fn field_gone(&self) -> bool;
    fn has_tab(&self) -> bool;
    fn activate_app(&self) -> bool;
    /// Asks the browser to switch back to the saved tab; false when it was closed.
    fn select_tab(&self) -> bool;
    /// The browser shows the saved tab; true when no tab was saved.
    fn on_saved_tab(&self) -> bool;
    fn raise_window(&self);
    fn focus_field(&self);
    /// After a tab switch the page may hand out a new object for the same field;
    /// the page itself puts focus back on it.
    fn page_focus_is_text_field(&self) -> bool;
    fn restore_selection(&self);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FocusRestore {
    AlreadyThere,
    Restored,
    /// The field, its window or its tab was closed.
    Gone,
    /// Everything still exists, but focus did not land on the field.
    Failed,
}

impl FocusRestore {
    pub(crate) fn landed(self) -> bool {
        matches!(self, Self::AlreadyThere | Self::Restored)
    }
}

pub(crate) fn restore(steps: &impl FocusSteps, wait: Duration, poll: Duration) -> FocusRestore {
    if steps.has_focus() {
        return FocusRestore::AlreadyThere;
    }
    if steps.window_gone() {
        return FocusRestore::Gone;
    }
    let field_gone = steps.field_gone();
    // Only switching back to its tab can bring a vanished field back.
    if field_gone && !steps.has_tab() {
        return FocusRestore::Gone;
    }
    if !steps.activate_app() {
        return FocusRestore::Failed;
    }
    if steps.has_tab() {
        match switch_to_saved_tab(steps, wait, poll) {
            Some(true) => {}
            Some(false) => return FocusRestore::Failed,
            None => return FocusRestore::Gone,
        }
    }
    steps.raise_window();
    if field_gone {
        return if wait_until(wait, poll, || steps.page_focus_is_text_field()) {
            FocusRestore::Restored
        } else {
            FocusRestore::Failed
        };
    }
    steps.focus_field();
    if !wait_until(wait, poll, || steps.has_focus()) {
        return FocusRestore::Failed;
    }
    // Some fields select all of their text when focused; typing would replace it.
    steps.restore_selection();
    FocusRestore::Restored
}

/// Chrome has answered a switch it did not make, so the tab is checked after
/// each request. `None` when the tab was closed; `Some(false)` when the browser
/// still shows another tab after asking twice.
fn switch_to_saved_tab(steps: &impl FocusSteps, wait: Duration, poll: Duration) -> Option<bool> {
    const ATTEMPTS: usize = 2;
    for attempt in 1..=ATTEMPTS {
        if !steps.select_tab() {
            return None;
        }
        if wait_until(wait, poll, || steps.on_saved_tab()) {
            return Some(true);
        }
        tracing::info!(
            "Focus restore: saved tab still not shown after request {attempt}/{ATTEMPTS}"
        );
    }
    Some(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    #[derive(Default)]
    struct FakeDesktop {
        focused: Cell<bool>,
        window_gone: bool,
        field_gone: bool,
        tab: bool,
        tab_closed: bool,
        /// How many tab switch requests the browser answers without switching.
        tab_switches_ignored: Cell<usize>,
        tab_shown: Cell<bool>,
        activation_refused: bool,
        focus_ignored: bool,
        page_refocuses: bool,
        calls: RefCell<Vec<&'static str>>,
    }

    impl FakeDesktop {
        fn calls(&self) -> Vec<&'static str> {
            self.calls.borrow().clone()
        }
    }

    impl FocusSteps for FakeDesktop {
        fn has_focus(&self) -> bool {
            self.focused.get() && self.on_saved_tab()
        }
        fn window_gone(&self) -> bool {
            self.window_gone
        }
        fn field_gone(&self) -> bool {
            self.field_gone
        }
        fn has_tab(&self) -> bool {
            self.tab
        }
        fn activate_app(&self) -> bool {
            self.calls.borrow_mut().push("activate");
            !self.activation_refused
        }
        fn select_tab(&self) -> bool {
            self.calls.borrow_mut().push("tab");
            if self.tab_closed {
                return false;
            }
            match self.tab_switches_ignored.get() {
                0 => self.tab_shown.set(true),
                ignored => self.tab_switches_ignored.set(ignored - 1),
            }
            true
        }
        fn on_saved_tab(&self) -> bool {
            !self.tab || self.tab_shown.get()
        }
        fn raise_window(&self) {
            self.calls.borrow_mut().push("raise");
        }
        fn focus_field(&self) {
            self.calls.borrow_mut().push("focus");
            self.focused.set(!self.focus_ignored);
        }
        fn page_focus_is_text_field(&self) -> bool {
            self.page_refocuses
        }
        fn restore_selection(&self) {
            self.calls.borrow_mut().push("selection");
        }
    }

    fn run(desktop: &FakeDesktop) -> FocusRestore {
        restore(desktop, Duration::from_millis(20), Duration::from_millis(5))
    }

    #[test]
    fn leaves_focus_alone_when_the_cursor_never_left_the_field() {
        let desktop = FakeDesktop {
            focused: Cell::new(true),
            ..FakeDesktop::default()
        };
        assert_eq!(run(&desktop), FocusRestore::AlreadyThere);
        assert!(desktop.calls().is_empty());
    }

    #[test]
    fn brings_back_app_tab_window_and_field_in_order() {
        let desktop = FakeDesktop {
            tab: true,
            ..FakeDesktop::default()
        };
        assert_eq!(run(&desktop), FocusRestore::Restored);
        assert_eq!(
            desktop.calls(),
            ["activate", "tab", "raise", "focus", "selection"]
        );
    }

    #[test]
    fn gives_up_without_touching_anything_when_the_window_or_field_is_gone() {
        for desktop in [
            FakeDesktop {
                window_gone: true,
                ..FakeDesktop::default()
            },
            FakeDesktop {
                field_gone: true,
                ..FakeDesktop::default()
            },
        ] {
            assert_eq!(run(&desktop), FocusRestore::Gone);
            assert!(desktop.calls().is_empty());
        }
    }

    #[test]
    fn reports_a_closed_tab_as_gone() {
        let desktop = FakeDesktop {
            tab: true,
            tab_closed: true,
            ..FakeDesktop::default()
        };
        assert_eq!(run(&desktop), FocusRestore::Gone);
        assert_eq!(desktop.calls(), ["activate", "tab"]);
    }

    #[test]
    fn asks_again_when_the_browser_reports_a_tab_switch_it_did_not_make() {
        let desktop = FakeDesktop {
            tab: true,
            tab_switches_ignored: Cell::new(1),
            ..FakeDesktop::default()
        };
        assert_eq!(run(&desktop), FocusRestore::Restored);
        assert_eq!(
            desktop.calls(),
            ["activate", "tab", "tab", "raise", "focus", "selection"]
        );
    }

    #[test]
    fn never_types_into_another_tab_when_the_switch_does_not_happen() {
        let desktop = FakeDesktop {
            tab: true,
            tab_switches_ignored: Cell::new(usize::MAX),
            ..FakeDesktop::default()
        };
        assert_eq!(run(&desktop), FocusRestore::Failed);
        assert_eq!(desktop.calls(), ["activate", "tab", "tab"]);

        // Focus on the field inside a hidden tab is not focus the user's typing reaches.
        let hidden = FakeDesktop {
            tab: true,
            focused: Cell::new(true),
            tab_switches_ignored: Cell::new(usize::MAX),
            ..FakeDesktop::default()
        };
        assert_eq!(run(&hidden), FocusRestore::Failed);
    }

    #[test]
    fn accepts_the_page_putting_focus_back_after_a_tab_switch() {
        let rebuilt = FakeDesktop {
            tab: true,
            field_gone: true,
            page_refocuses: true,
            ..FakeDesktop::default()
        };
        assert_eq!(run(&rebuilt), FocusRestore::Restored);
        assert_eq!(rebuilt.calls(), ["activate", "tab", "raise"]);

        let no_field = FakeDesktop {
            tab: true,
            field_gone: true,
            ..FakeDesktop::default()
        };
        assert_eq!(run(&no_field), FocusRestore::Failed);
    }

    #[test]
    fn fails_when_the_app_or_the_field_refuses_focus() {
        let refused = FakeDesktop {
            activation_refused: true,
            ..FakeDesktop::default()
        };
        assert_eq!(run(&refused), FocusRestore::Failed);
        assert_eq!(refused.calls(), ["activate"]);

        let ignored = FakeDesktop {
            focus_ignored: true,
            ..FakeDesktop::default()
        };
        assert_eq!(run(&ignored), FocusRestore::Failed);
        assert_eq!(ignored.calls(), ["activate", "raise", "focus"]);
    }

    #[test]
    fn only_already_there_and_restored_count_as_landed() {
        assert!(FocusRestore::AlreadyThere.landed());
        assert!(FocusRestore::Restored.landed());
        assert!(!FocusRestore::Gone.landed());
        assert!(!FocusRestore::Failed.landed());
    }
}
