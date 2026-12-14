//! Saves the input field that has keyboard focus when recording starts, and puts
//! focus back on it before the text is typed.

use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use super::macos::{activate_process, automation_permission_status, supported_browser};
use crate::app_detector::cache::wait_until;
use crate::app_detector::focus::{self, FocusRestore, FocusSteps};
use crate::app_detector::types::{BrowserTarget, TargetAppGuard};
use crate::macos_ax::{
    frontmost_application, keyboard_focus, CfValue, Element, K_AX_ERROR_SUCCESS,
};

/// A hung app must not hold up recording or output for the 6 s AX default.
const AX_TIMEOUT_SECONDS: f32 = 0.5;
/// Chromium and Electron build their accessibility tree only once asked, which
/// recording start does, so the first reading of the focused field can be empty.
const FIELD_ATTEMPTS: usize = 3;
const FIELD_RETRY: Duration = Duration::from_millis(50);
const FOCUS_WAIT: Duration = Duration::from_millis(800);
const FOCUS_POLL: Duration = Duration::from_millis(25);
const TEXT_ROLES: [&str; 5] = [
    "AXTextField",
    "AXSecureTextField",
    "AXTextArea",
    "AXComboBox",
    "AXSearchField",
];

pub(crate) struct SavedFocus {
    pid: i32,
    window: Option<Element>,
    field: Option<Element>,
    selection: Option<CfValue>,
    tab: Option<BrowserTab>,
}

/// Each recording saves its own focus; two are the same only if they are one.
impl PartialEq for SavedFocus {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self, other)
    }
}

impl Eq for SavedFocus {}

impl std::fmt::Debug for SavedFocus {
    // Leaves out the tab's address, like the other context signals.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SavedFocus")
            .field("pid", &self.pid)
            .field("window", &self.window.is_some())
            .field("field", &self.field.is_some())
            .field("tab", &self.tab.is_some())
            .finish()
    }
}

enum BrowserTab {
    /// Chrome, Edge and Brave give every window and tab a lasting id.
    Chromium {
        app: &'static str,
        window_id: String,
        tab_id: String,
    },
    /// Safari tabs have no id: the position, checked against the address.
    Safari {
        window_id: String,
        tab_index: String,
        url: String,
    },
}

/// Where keyboard input goes right now. An empty guard when Penfall itself is in
/// front, so that its own window is never brought back for typing.
pub(crate) fn capture_recording_target() -> Option<TargetAppGuard> {
    let (pid, bundle_id) = frontmost_application()?;
    let process_id = u32::try_from(pid).ok()?;
    if process_id == std::process::id() {
        return Some(TargetAppGuard::default());
    }
    let focus = capture_focus(pid, bundle_id.as_deref());
    tracing::debug!("Recording target: pid {pid}, {focus:?}");
    Some(TargetAppGuard {
        process_id: Some(process_id),
        native_identity: bundle_id,
        focus: focus.map(Arc::new),
    })
}

fn capture_focus(pid: i32, bundle_id: Option<&str>) -> Option<SavedFocus> {
    let app = Element::application(pid)?;
    app.set_messaging_timeout(AX_TIMEOUT_SECONDS);
    let mut field = None;
    for attempt in 0..FIELD_ATTEMPTS {
        if attempt > 0 {
            std::thread::sleep(FIELD_RETRY);
        }
        if let Ok(element) = app.element_attribute("AXFocusedUIElement") {
            field = Some(element);
            break;
        }
    }
    let window = app.element_attribute("AXFocusedWindow").ok();
    if field.is_none() && window.is_none() {
        return None;
    }
    for element in field.iter().chain(window.iter()) {
        element.set_messaging_timeout(AX_TIMEOUT_SECONDS);
    }
    let selection = field
        .as_ref()
        .and_then(|field| field.value_attribute("AXSelectedTextRange"));
    let tab = bundle_id.and_then(capture_browser_tab);
    Some(SavedFocus {
        pid,
        window,
        field,
        selection,
        tab,
    })
}

pub(crate) fn restore(saved: &SavedFocus) -> FocusRestore {
    let Some(app) = Element::application(saved.pid) else {
        return FocusRestore::Gone;
    };
    app.set_messaging_timeout(AX_TIMEOUT_SECONDS);
    let outcome = focus::restore(&MacFocus { saved, app }, FOCUS_WAIT, FOCUS_POLL);
    tracing::info!("Focus restore: {outcome:?} ({saved:?})");
    outcome
}

struct MacFocus<'a> {
    saved: &'a SavedFocus,
    app: Element,
}

impl MacFocus<'_> {
    fn in_saved_window(&self) -> bool {
        self.saved.window.as_ref().is_none_or(|window| {
            self.app
                .element_attribute("AXFocusedWindow")
                .is_ok_and(|current| current == *window)
        })
    }

    /// A browser keeps a focused field in every tab, so the window alone does not
    /// show that the user is still where they started.
    fn on_saved_tab(&self) -> bool {
        self.saved.tab.as_ref().is_none_or(|saved| {
            current_browser_tab(saved).is_some_and(|current| current.same_tab(saved))
        })
    }

    fn keyboard_focus_here(&self) -> Option<Element> {
        keyboard_focus().filter(|current| current.pid() == Some(self.saved.pid))
    }
}

impl FocusSteps for MacFocus<'_> {
    fn has_focus(&self) -> bool {
        let Some(current) = self.keyboard_focus_here() else {
            return false;
        };
        // A field in a hidden tab can hold the browser's focus while typing goes
        // to the tab on screen, so the tab is checked in every case.
        let check = match &self.saved.field {
            Some(field) if current == *field => "same element",
            Some(field)
                if field.bool_attribute("AXFocused") == Some(true) && self.in_saved_window() =>
            {
                "field reports focus"
            }
            Some(_) => return false,
            None if self.in_saved_window() => "saved window",
            None => return false,
        };
        let on_tab = self.on_saved_tab();
        if on_tab {
            tracing::debug!("Focus check passed: {check}");
        }
        on_tab
    }

    fn window_gone(&self) -> bool {
        self.saved.window.as_ref().is_some_and(Element::is_gone)
    }

    fn field_gone(&self) -> bool {
        let gone = self.saved.field.as_ref().is_some_and(Element::is_gone);
        if gone {
            tracing::info!("Focus restore: saved field no longer exists");
        }
        gone
    }

    fn has_tab(&self) -> bool {
        self.saved.tab.is_some()
    }

    fn activate_app(&self) -> bool {
        let pid = self.saved.pid;
        if self.app.set_bool("AXFrontmost", true) != K_AX_ERROR_SUCCESS && !activate_process(pid) {
            return false;
        }
        wait_until(FOCUS_WAIT, FOCUS_POLL, || {
            frontmost_application().is_some_and(|(front, _)| front == pid)
        })
    }

    fn select_tab(&self) -> bool {
        self.saved.tab.as_ref().is_some_and(select_browser_tab)
    }

    fn on_saved_tab(&self) -> bool {
        MacFocus::on_saved_tab(self)
    }

    fn raise_window(&self) {
        if let Some(window) = &self.saved.window {
            window.set_bool("AXMain", true);
            window.perform("AXRaise");
        }
    }

    fn focus_field(&self) {
        if let Some(field) = &self.saved.field {
            field.set_bool("AXFocused", true);
        }
    }

    fn page_focus_is_text_field(&self) -> bool {
        self.keyboard_focus_here().is_some_and(|current| {
            current
                .role()
                .is_ok_and(|role| TEXT_ROLES.contains(&role.as_str()))
                || current.value_attribute("AXSelectedTextRange").is_some()
        }) && self.in_saved_window()
            && self.on_saved_tab()
    }

    fn restore_selection(&self) {
        if let (Some(field), Some(selection)) = (&self.saved.field, &self.saved.selection) {
            field.set_value("AXSelectedTextRange", selection);
        }
    }
}

const FIELD_SEPARATOR: char = '\u{1f}';

fn capture_browser_tab(bundle_id: &str) -> Option<BrowserTab> {
    let browser = supported_browser(Some(bundle_id), "")?;
    // Never ask for Automation access here; the browser settings card does that.
    if automation_permission_status(browser.bundle_id, false) != 0 {
        return None;
    }
    match browser.target {
        BrowserTarget::Safari => read_safari_tab(),
        BrowserTarget::Chrome | BrowserTarget::Edge | BrowserTarget::Brave => {
            read_chromium_tab(browser.script_name)
        }
        // Arc scripts its tabs differently; its window and field are still restored.
        BrowserTarget::Arc => None,
    }
}

/// The tab in front of the same browser the saved tab belongs to.
fn current_browser_tab(saved: &BrowserTab) -> Option<BrowserTab> {
    match saved {
        BrowserTab::Chromium { app, .. } => read_chromium_tab(app),
        BrowserTab::Safari { .. } => read_safari_tab(),
    }
}

fn read_chromium_tab(app: &'static str) -> Option<BrowserTab> {
    let fields = run_script(&CHROMIUM_CURRENT_TAB.replace("{app}", app), &[])?;
    let [window_id, tab_id] = <[String; 2]>::try_from(fields).ok()?;
    Some(BrowserTab::Chromium {
        app,
        window_id,
        tab_id,
    })
}

fn read_safari_tab() -> Option<BrowserTab> {
    let fields = run_script(SAFARI_CURRENT_TAB, &[])?;
    let [window_id, tab_index, url] = <[String; 3]>::try_from(fields).ok()?;
    Some(BrowserTab::Safari {
        window_id,
        tab_index,
        url,
    })
}

impl BrowserTab {
    fn same_tab(&self, other: &Self) -> bool {
        match (self, other) {
            (
                Self::Chromium {
                    app,
                    window_id,
                    tab_id,
                },
                Self::Chromium {
                    app: other_app,
                    window_id: other_window,
                    tab_id: other_tab,
                },
            ) => app == other_app && window_id == other_window && tab_id == other_tab,
            (
                Self::Safari {
                    window_id,
                    tab_index,
                    url,
                },
                Self::Safari {
                    window_id: other_window,
                    tab_index: other_index,
                    url: other_url,
                },
            ) => window_id == other_window && tab_index == other_index && url == other_url,
            _ => false,
        }
    }
}

fn select_browser_tab(tab: &BrowserTab) -> bool {
    let output = match tab {
        BrowserTab::Chromium {
            app,
            window_id,
            tab_id,
        } => run_script(
            &CHROMIUM_SELECT_TAB.replace("{app}", app),
            &[window_id, tab_id],
        ),
        BrowserTab::Safari {
            window_id,
            tab_index,
            url,
        } => run_script(SAFARI_SELECT_TAB, &[window_id, tab_index, url]),
    };
    let answer = match output.as_deref() {
        Some([answer]) => answer.as_str(),
        Some(_) => "unexpected output",
        None => "script failed",
    };
    tracing::info!("Focus restore: tab switch request answered {answer:?}");
    answer == "ok"
}

/// Runs an AppleScript; values travel as arguments, never inside the script text.
fn run_script(script: &str, args: &[&str]) -> Option<Vec<String>> {
    let output = Command::new("/usr/bin/osascript")
        .arg("-e")
        .arg(script)
        .args(args)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8(output.stdout).ok()?;
    Some(
        text.trim_end_matches('\n')
            .split(FIELD_SEPARATOR)
            .map(str::to_string)
            .collect(),
    )
}

const CHROMIUM_CURRENT_TAB: &str = r#"
tell application "{app}"
    set frontWindow to front window
    return (id of frontWindow as text) & (ASCII character 31) & (id of active tab of frontWindow as text)
end tell
"#;

const CHROMIUM_SELECT_TAB: &str = r#"
on run argv
    set windowId to (item 1 of argv) as integer
    set tabId to item 2 of argv
    tell application "{app}"
        set targetWindow to window id windowId
        set tabIndex to 0
        repeat with candidate in tabs of targetWindow
            set tabIndex to tabIndex + 1
            if (id of candidate as text) is tabId then
                set active tab index of targetWindow to tabIndex
                set index of targetWindow to 1
                return "ok"
            end if
        end repeat
    end tell
    return "missing"
end run
"#;

const SAFARI_CURRENT_TAB: &str = r#"
tell application "Safari"
    set frontWindow to front window
    set currentTab to current tab of frontWindow
    return (id of frontWindow as text) & (ASCII character 31) & (index of currentTab as text) & (ASCII character 31) & (URL of currentTab)
end tell
"#;

const SAFARI_SELECT_TAB: &str = r#"
on run argv
    set windowId to (item 1 of argv) as integer
    set tabIndex to (item 2 of argv) as integer
    set tabUrl to item 3 of argv
    tell application "Safari"
        set targetWindow to window id windowId
        set targetTab to missing value
        if tabIndex is less than or equal to (count of tabs of targetWindow) then
            if URL of tab tabIndex of targetWindow is tabUrl then set targetTab to tab tabIndex of targetWindow
        end if
        if targetTab is missing value then
            repeat with candidate in tabs of targetWindow
                if URL of candidate is tabUrl then
                    set targetTab to contents of candidate
                    exit repeat
                end if
            end repeat
        end if
        if targetTab is missing value then return "missing"
        set current tab of targetWindow to targetTab
        set index of targetWindow to 1
        return "ok"
    end tell
end run
"#;

#[cfg(test)]
mod tests {
    use super::*;

    fn chrome(window_id: &str, tab_id: &str) -> BrowserTab {
        BrowserTab::Chromium {
            app: "Google Chrome",
            window_id: window_id.to_string(),
            tab_id: tab_id.to_string(),
        }
    }

    fn safari(window_id: &str, tab_index: &str, url: &str) -> BrowserTab {
        BrowserTab::Safari {
            window_id: window_id.to_string(),
            tab_index: tab_index.to_string(),
            url: url.to_string(),
        }
    }

    #[test]
    fn another_tab_in_the_same_window_is_not_the_saved_tab() {
        assert!(chrome("1", "10").same_tab(&chrome("1", "10")));
        assert!(!chrome("1", "11").same_tab(&chrome("1", "10")));
        assert!(!chrome("2", "10").same_tab(&chrome("1", "10")));
        let edge = BrowserTab::Chromium {
            app: "Microsoft Edge",
            window_id: "1".to_string(),
            tab_id: "10".to_string(),
        };
        assert!(!edge.same_tab(&chrome("1", "10")));

        let saved = safari("5", "2", "https://example.com/a");
        assert!(safari("5", "2", "https://example.com/a").same_tab(&saved));
        assert!(!safari("5", "3", "https://example.com/a").same_tab(&saved));
        // A closed tab before it shifts another page into the same position.
        assert!(!safari("5", "2", "https://example.com/b").same_tab(&saved));
        assert!(!chrome("5", "2").same_tab(&saved));
    }
}
