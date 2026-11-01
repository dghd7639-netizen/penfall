use std::sync::Arc;

use super::focus::FocusRestore;
use super::types::ContextSignals;
use super::types::TargetAppGuard;
use super::types::{BrowserAccessStatus, BrowserTarget};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
mod macos_focus;
#[cfg(target_os = "windows")]
mod windows;

#[cfg(target_os = "macos")]
pub(crate) use macos_focus::SavedFocus;

/// Only macOS can name the focused input field; elsewhere the target is the app.
#[cfg(not(target_os = "macos"))]
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum SavedFocus {}

pub(crate) trait ContextSignalSource: Send + Sync + 'static {
    fn collect(&self) -> Option<ContextSignals>;
}

pub(crate) fn default_source() -> Arc<dyn ContextSignalSource> {
    #[cfg(target_os = "macos")]
    {
        Arc::new(macos::MacOsContextSource)
    }
    #[cfg(target_os = "windows")]
    {
        Arc::new(windows::WindowsContextSource)
    }
    #[cfg(target_os = "linux")]
    {
        Arc::new(linux::LinuxContextSource)
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        Arc::new(UnsupportedContextSource)
    }
}

pub(crate) fn restore_target_application(target: &TargetAppGuard) -> bool {
    #[cfg(target_os = "macos")]
    {
        macos::restore_target_application(target)
    }
    #[cfg(target_os = "windows")]
    {
        windows::restore_target_application(target)
    }
    #[cfg(target_os = "linux")]
    {
        linux::restore_target_application(target)
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        let _ = target;
        false
    }
}

/// Where keyboard input goes right now, read fresh rather than from the cache: the
/// app and, on macOS, the focused field, its window and browser tab. An empty guard
/// when Penfall itself is in front; `None` when the system cannot say.
pub(crate) fn capture_recording_target() -> Option<TargetAppGuard> {
    #[cfg(target_os = "macos")]
    {
        macos_focus::capture_recording_target()
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

pub(crate) fn restore_focus(focus: &SavedFocus) -> FocusRestore {
    #[cfg(target_os = "macos")]
    {
        macos_focus::restore(focus)
    }
    #[cfg(not(target_os = "macos"))]
    {
        match *focus {}
    }
}

pub(crate) fn request_browser_access(target: BrowserTarget) -> BrowserAccessStatus {
    #[cfg(target_os = "macos")]
    {
        macos::request_browser_access(target)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = target;
        BrowserAccessStatus::NotApplicable
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
struct UnsupportedContextSource;

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
impl ContextSignalSource for UnsupportedContextSource {
    fn collect(&self) -> Option<ContextSignals> {
        None
    }
}
