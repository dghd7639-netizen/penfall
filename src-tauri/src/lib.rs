pub mod app_detector;
pub mod audio;
pub mod commands;
pub mod correction_learning;
pub mod credentials;
pub mod dictionary_io;
pub mod error;
pub mod hotkey;
#[cfg(target_os = "linux")]
mod linux_x11;
pub mod llm;
pub mod local_models;
pub mod logging;
#[cfg(target_os = "macos")]
mod macos_ax;
pub mod mouse_hotkey;
pub mod native_hotkey;
pub mod output;
pub mod pipeline;
pub mod platform;
pub mod polish_gate;
pub mod recording_deadline;
pub mod selection;
pub mod storage;
pub mod stt;
pub mod term_matcher;
pub mod tray;
pub mod vault;
pub mod voice_intent;

pub use hotkey::{default_ask_shortcut, default_shortcut, parse_hotkey};
pub use tray::{refresh_tray, TrayHandle};

use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{Emitter, Manager};
use tauri_plugin_autostart::MacosLauncher;
use tauri_plugin_store::StoreExt;

use std::sync::{Arc, Mutex};

/// Default cloud API base URL. Override with the `API_BASE_URL` environment variable.
pub const DEFAULT_API_BASE_URL: &str = "https://www.opentypeless.com";
pub const CLIENT_VERSION_HEADER: &str = "X-OpenTypeless-Version";
const HTTP_POOL_IDLE_TIMEOUT_SECS: u64 = 10 * 60;
const HTTP_TCP_KEEPALIVE_SECS: u64 = 60;
// Longer than llm::CONNECT_TIMEOUT: this client may connect through a proxy.
const HTTP_CONNECT_TIMEOUT_SECS: u64 = 10;

/// Settings of the shared client, also used for API clients that need their own redirect policy.
pub(crate) fn shared_http_client_builder() -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .pool_max_idle_per_host(2)
        .pool_idle_timeout(std::time::Duration::from_secs(HTTP_POOL_IDLE_TIMEOUT_SECS))
        .tcp_keepalive(std::time::Duration::from_secs(HTTP_TCP_KEEPALIVE_SECS))
        .connect_timeout(std::time::Duration::from_secs(HTTP_CONNECT_TIMEOUT_SECS))
        .timeout(std::time::Duration::from_secs(30))
}

fn build_shared_http_client() -> reqwest::Client {
    shared_http_client_builder()
        .build()
        .expect("Failed to create HTTP client")
}

/// Read the cloud API base URL from the environment, falling back to the compiled default.
pub fn api_base_url() -> String {
    std::env::var("API_BASE_URL").unwrap_or_else(|_| DEFAULT_API_BASE_URL.to_string())
}

pub fn desktop_client_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

pub fn with_desktop_client_version(request: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
    request.header(CLIENT_VERSION_HEADER, desktop_client_version())
}

/// Cached hotkey mode to avoid loading config from disk on every keypress.
/// Updated whenever config is saved.
pub struct HotkeyModeCache(pub Arc<Mutex<String>>);

/// Cached Ask Anything hotkey to route global-shortcut events without disk I/O.
pub struct AskHotkeyCache(pub Arc<Mutex<String>>);

/// Cached registered hotkey roles to route global-shortcut events without disk I/O.
pub struct HotkeyRoleCache(pub Arc<Mutex<hotkey::HotkeyRegistrationPlan>>);

/// Cached close_to_tray setting to avoid blocking I/O in the window close handler.
pub struct CloseToTrayCache(pub Arc<Mutex<bool>>);

/// Last global-hotkey registration error, if startup or settings registration failed.
pub struct HotkeyRegistrationError(pub Arc<Mutex<Option<String>>>);

/// In-memory copy of the system-vault-backed cloud session token.
/// The main renderer may restore it for authenticated API calls; native STT/LLM reads it directly.
pub struct SessionTokenStore(pub Arc<Mutex<String>>);

fn with_restored_session_token<R, V>(builder: tauri::Builder<R>, vault: &V) -> tauri::Builder<R>
where
    R: tauri::Runtime,
    V: credentials::CredentialSecretReader,
{
    let token = credentials::load_cloud_session_token(vault)
        .unwrap_or_else(|error| {
            tracing::warn!("Failed to restore cloud session from the system vault: {error}");
            None
        })
        .unwrap_or_default();

    builder.manage(SessionTokenStore(Arc::new(Mutex::new(token))))
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct AutoStartSyncOutcome {
    config_auto_start: bool,
    error: Option<String>,
}

fn reconcile_auto_start_preference(
    desired_enabled: bool,
    current_enabled: Result<bool, String>,
    apply: impl FnOnce(bool) -> Result<(), String>,
) -> AutoStartSyncOutcome {
    let current_enabled = match current_enabled {
        Ok(enabled) => enabled,
        Err(error) => {
            return AutoStartSyncOutcome {
                config_auto_start: desired_enabled,
                error: Some(format!("Failed to read launch at startup status: {error}")),
            };
        }
    };

    if current_enabled == desired_enabled {
        return AutoStartSyncOutcome {
            config_auto_start: desired_enabled,
            error: None,
        };
    }

    match apply(desired_enabled) {
        Ok(()) => AutoStartSyncOutcome {
            config_auto_start: desired_enabled,
            error: None,
        },
        Err(error) => {
            let action = if desired_enabled { "enable" } else { "disable" };
            AutoStartSyncOutcome {
                config_auto_start: current_enabled,
                error: Some(format!("Failed to {action} launch at startup: {error}")),
            }
        }
    }
}

fn sync_auto_start_preference(
    app: &tauri::AppHandle,
    config_manager: &storage::ConfigManager,
    config: &mut storage::AppConfig,
) {
    use tauri_plugin_autostart::ManagerExt;

    let autolaunch = app.autolaunch();
    let outcome = reconcile_auto_start_preference(
        config.auto_start,
        autolaunch.is_enabled().map_err(|e| e.to_string()),
        |enabled| {
            if enabled {
                autolaunch.enable()
            } else {
                autolaunch.disable()
            }
            .map_err(|e| e.to_string())
        },
    );

    if let Some(error) = &outcome.error {
        tracing::warn!("{error}");
    }

    if config.auto_start != outcome.config_auto_start {
        config.auto_start = outcome.config_auto_start;
        if let Err(error) = tauri::async_runtime::block_on(config_manager.save(config)) {
            tracing::warn!("Failed to persist launch at startup status after sync: {error}");
        }
    }
}

#[cfg(any(target_os = "macos", test))]
fn should_restore_main_window_on_reopen(_has_visible_windows: bool) -> bool {
    true
}

/// Configures the macOS capsule window so clicking it never activates the app (which would
/// raise the main window in front of what the user is working in), and places it at
/// `NSStatusWindowLevel` (above the Dock and app floating panels, below native pop-up menus
/// and Touch ID prompts) with `FullScreenAuxiliary` so pickers stay unobstructed.
#[cfg(target_os = "macos")]
fn configure_capsule_window(window: &tauri::WebviewWindow) {
    use objc2::runtime::{AnyObject, Bool, Sel};
    use objc2::{msg_send, sel};

    const NS_STATUS_WINDOW_LEVEL: isize = 25;
    const NS_WINDOW_COLLECTION_BEHAVIOR_FULL_SCREEN_AUXILIARY: usize = 1 << 8;

    let Ok(ptr) = window.ns_window() else { return };
    let ns_window = ptr as *mut AnyObject;
    let selector: Sel = sel!(_setPreventsActivation:);
    // SAFETY: `ns_window` is the live NSWindow of the capsule on the main thread during setup;
    // `_setPreventsActivation:` is only sent after verifying `respondsToSelector:`.
    unsafe {
        let responds: Bool = msg_send![ns_window, respondsToSelector: selector];
        if responds.as_bool() {
            let _: () = msg_send![ns_window, _setPreventsActivation: Bool::YES];
        } else {
            tracing::warn!("NSWindow does not support _setPreventsActivation:");
        }
        let _: () = msg_send![ns_window, setLevel: NS_STATUS_WINDOW_LEVEL];
        let behavior: usize = msg_send![ns_window, collectionBehavior];
        let _: () = msg_send![
            ns_window,
            setCollectionBehavior: behavior | NS_WINDOW_COLLECTION_BEHAVIOR_FULL_SCREEN_AUXILIARY
        ];
    }
}

#[cfg(target_os = "macos")]
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
struct CocoaPoint {
    x: f64,
    y: f64,
}

#[cfg(target_os = "macos")]
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
struct CocoaSize {
    width: f64,
    height: f64,
}

#[cfg(target_os = "macos")]
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
struct CocoaRect {
    origin: CocoaPoint,
    size: CocoaSize,
}

#[cfg(target_os = "macos")]
// SAFETY: `CocoaPoint`, `CocoaSize`, and `CocoaRect` have identical C layout and Obj-C type
// encodings to 64-bit macOS `CGPoint` / `CGSize` / `CGRect` (`NSPoint` / `NSSize` / `NSRect`).
unsafe impl objc2::Encode for CocoaPoint {
    const ENCODING: objc2::Encoding =
        objc2::Encoding::Struct("CGPoint", &[f64::ENCODING, f64::ENCODING]);
}

#[cfg(target_os = "macos")]
unsafe impl objc2::Encode for CocoaSize {
    const ENCODING: objc2::Encoding =
        objc2::Encoding::Struct("CGSize", &[f64::ENCODING, f64::ENCODING]);
}

#[cfg(target_os = "macos")]
unsafe impl objc2::Encode for CocoaRect {
    const ENCODING: objc2::Encoding =
        objc2::Encoding::Struct("CGRect", &[CocoaPoint::ENCODING, CocoaSize::ENCODING]);
}

#[cfg(target_os = "macos")]
fn top_left_rect_to_cocoa_rect(
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    primary_screen_height: f64,
) -> CocoaRect {
    CocoaRect {
        origin: CocoaPoint {
            x,
            y: primary_screen_height - (y + height),
        },
        size: CocoaSize { width, height },
    }
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize)]
struct CapsulePointerPayload {
    x: f64,
    y: f64,
    inside: bool,
}

#[derive(Default)]
pub(crate) struct CapsulePointerTracker {
    active_generation: Arc<std::sync::atomic::AtomicU64>,
}

impl CapsulePointerTracker {
    pub(crate) fn stop(&self) {
        self.active_generation
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }
}

#[cfg(target_os = "macos")]
fn cocoa_mouse_to_content_local(
    mouse: CocoaPoint,
    content_rect: CocoaRect,
) -> CapsulePointerPayload {
    let local_x = mouse.x - content_rect.origin.x;
    let local_y = (content_rect.origin.y + content_rect.size.height) - mouse.y;
    let inside = local_x >= 0.0
        && local_x <= content_rect.size.width
        && local_y >= 0.0
        && local_y <= content_rect.size.height;
    if inside {
        CapsulePointerPayload {
            x: local_x.round(),
            y: local_y.round(),
            inside: true,
        }
    } else {
        CapsulePointerPayload {
            x: -1.0,
            y: -1.0,
            inside: false,
        }
    }
}

/// Enables or disables real-time cursor-in-capsule tracking on macOS while a floating capsule
/// popover (Vault picker or context menu) is open.
///
/// Because the capsule window is non-activating (`_setPreventsActivation: YES`, `focusable: false`),
/// macOS `WKWebView`'s `NSTrackingActiveInKeyWindow` tracking area drops `mouseMoved:` events when
/// another app is frontmost. Sampling `[NSEvent mouseLocation]` against the capsule window's Cocoa
/// content rect while a popover is open emits `capsule:pointer` coordinates so hover highlights
/// stay responsive on every popup regardless of active application.
#[tauri::command]
async fn set_capsule_pointer_tracking(
    app: tauri::AppHandle,
    tracker: tauri::State<'_, CapsulePointerTracker>,
    enabled: bool,
) -> Result<(), String> {
    if !enabled {
        tracker.stop();
        return Ok(());
    }

    #[cfg(target_os = "macos")]
    {
        use objc2::rc::autoreleasepool;
        use objc2::runtime::{AnyObject, Bool};
        use objc2::{class, msg_send};

        let generation = tracker
            .active_generation
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
            + 1;
        let active_generation = tracker.active_generation.clone();

        tauri::async_runtime::spawn(async move {
            let mut last_emitted: Option<(i32, i32, bool)> = None;
            loop {
                if active_generation.load(std::sync::atomic::Ordering::SeqCst) != generation {
                    break;
                }
                let Some(window) = app.get_webview_window("capsule") else {
                    break;
                };

                let (tx, rx) = tokio::sync::oneshot::channel::<Option<CapsulePointerPayload>>();
                let win_for_main = window.clone();
                if window
                    .run_on_main_thread(move || {
                        let sample = autoreleasepool(|_| {
                            let ptr = win_for_main.ns_window().ok()?;
                            let ns_window = ptr as *mut AnyObject;
                            // SAFETY: `ns_window` is the live capsule NSWindow on the AppKit main
                            // thread; all selector encodings are verified by unit tests.
                            unsafe {
                                let visible: Bool = msg_send![ns_window, isVisible];
                                if !visible.as_bool() {
                                    return Some(CapsulePointerPayload {
                                        x: -1.0,
                                        y: -1.0,
                                        inside: false,
                                    });
                                }
                                let mouse: CocoaPoint = msg_send![class!(NSEvent), mouseLocation];
                                let frame: CocoaRect = msg_send![ns_window, frame];
                                let content: CocoaRect =
                                    msg_send![ns_window, contentRectForFrameRect: frame];
                                Some(cocoa_mouse_to_content_local(mouse, content))
                            }
                        });
                        let _ = tx.send(sample);
                    })
                    .is_err()
                {
                    break;
                }

                let Ok(Some(payload)) = rx.await else {
                    break;
                };

                if active_generation.load(std::sync::atomic::Ordering::SeqCst) != generation {
                    break;
                }

                let key = if payload.inside {
                    (payload.x as i32, payload.y as i32, true)
                } else {
                    (-1, -1, false)
                };
                if last_emitted != Some(key) {
                    last_emitted = Some(key);
                    let _ = app.emit_to("capsule", "capsule:pointer", payload);
                }

                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        });
    }

    #[cfg(not(target_os = "macos"))]
    {
        let _ = app;
    }

    Ok(())
}

/// Atomically updates the capsule window's position and size in top-left logical coordinates.
///
/// On macOS, calling Tauri's `setPosition` and `setSize` separately dispatches `setFrameTopLeftPoint:`
/// and `setContentSize:` asynchronously (`setContentSize:` keeps the bottom-left corner fixed!),
/// causing vertical jumps and coordinate drift whenever height changes. Calling
/// `-[NSWindow setFrame:display:]` on the main thread updates both in one atomic frame commit.
#[tauri::command]
async fn set_capsule_bounds(
    app: tauri::AppHandle,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
) -> Result<(), String> {
    if !x.is_finite()
        || !y.is_finite()
        || !width.is_finite()
        || !height.is_finite()
        || width <= 0.0
        || height <= 0.0
    {
        return Err("invalid_capsule_bounds".to_string());
    }

    let window = app
        .get_webview_window("capsule")
        .ok_or_else(|| "capsule_window_missing".to_string())?;

    #[cfg(target_os = "macos")]
    {
        use objc2::rc::autoreleasepool;
        use objc2::runtime::{AnyObject, Bool};
        use objc2::{class, msg_send};

        let (tx, rx) = tokio::sync::oneshot::channel::<Result<(), String>>();
        let win_for_main = window.clone();
        window
            .run_on_main_thread(move || {
                let outcome = autoreleasepool(|_| -> Result<(), String> {
                    let screens: *mut AnyObject = unsafe { msg_send![class!(NSScreen), screens] };
                    let primary_screen: *mut AnyObject = if screens.is_null() {
                        std::ptr::null_mut()
                    } else {
                        unsafe { msg_send![screens, firstObject] }
                    };
                    if primary_screen.is_null() {
                        win_for_main
                            .set_size(tauri::LogicalSize::new(width, height))
                            .map_err(|e| e.to_string())?;
                        win_for_main
                            .set_position(tauri::LogicalPosition::new(x, y))
                            .map_err(|e| e.to_string())?;
                        return Ok(());
                    }

                    let primary_frame: CocoaRect = unsafe { msg_send![primary_screen, frame] };
                    let target =
                        top_left_rect_to_cocoa_rect(x, y, width, height, primary_frame.size.height);

                    let ptr = win_for_main.ns_window().map_err(|e| e.to_string())?;
                    let ns_window = ptr as *mut AnyObject;
                    // SAFETY: `ns_window` is the live capsule NSWindow on the AppKit main thread,
                    // and `CocoaRect` matches `NSRect`/`CGRect` layout and Objective-C encoding.
                    unsafe {
                        let _: () = msg_send![ns_window, setFrame: target display: Bool::YES];
                    }
                    Ok(())
                });
                let _ = tx.send(outcome);
            })
            .map_err(|e| e.to_string())?;

        rx.await.map_err(|e| e.to_string())?
    }

    #[cfg(not(target_os = "macos"))]
    {
        window
            .set_size(tauri::LogicalSize::new(width, height))
            .map_err(|e| e.to_string())?;
        window
            .set_position(tauri::LogicalPosition::new(x, y))
            .map_err(|e| e.to_string())?;
        Ok(())
    }
}

fn restore_main_window(app: &tauri::AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

fn should_preserve_auxiliary_window_on_close(label: &str) -> bool {
    label == "ask"
}

fn attach_ask_window_close_handler(handle: &tauri::AppHandle, ask_window: &tauri::WebviewWindow) {
    let handle = handle.clone();
    ask_window.on_window_event(move |event| {
        if let tauri::WindowEvent::CloseRequested { api, .. } = event {
            if should_preserve_auxiliary_window_on_close("ask") {
                api.prevent_close();
                if let Some(w) = handle.get_webview_window("ask") {
                    let _ = w.hide();
                }
            }
        }
    });
}

fn build_ask_window(handle: &tauri::AppHandle) -> tauri::Result<tauri::WebviewWindow> {
    if let Some(config) = handle
        .config()
        .app
        .windows
        .iter()
        .find(|config| config.label == "ask")
    {
        return tauri::WebviewWindowBuilder::from_config(handle, config)?.build();
    }

    tauri::WebviewWindowBuilder::new(
        handle,
        "ask",
        tauri::WebviewUrl::App("index.html#ask".into()),
    )
    .title("Penfall Ask")
    .inner_size(400.0, 220.0)
    .min_inner_size(360.0, 180.0)
    .resizable(false)
    .decorations(false)
    .transparent(true)
    .shadow(false)
    .always_on_top(true)
    .skip_taskbar(true)
    .center()
    .visible(false)
    .build()
}

pub fn ensure_ask_window(handle: &tauri::AppHandle) -> tauri::Result<tauri::WebviewWindow> {
    if let Some(window) = handle.get_webview_window("ask") {
        return Ok(window);
    }

    match build_ask_window(handle) {
        Ok(window) => {
            attach_ask_window_close_handler(handle, &window);
            Ok(window)
        }
        Err(error) => {
            if let Some(window) = handle.get_webview_window("ask") {
                Ok(window)
            } else {
                Err(error)
            }
        }
    }
}

pub fn show_ask_popup_window(handle: &tauri::AppHandle) -> tauri::Result<tauri::WebviewWindow> {
    let window = ensure_ask_window(handle)?;
    let _ = window.unminimize();
    let _ = window.show();
    let _ = window.set_focus();
    Ok(window)
}

#[tauri::command]
async fn show_ask_window(
    app: tauri::AppHandle,
    state: tauri::State<'_, commands::ask::AskDictationState>,
    config_state: tauri::State<'_, storage::ConfigManager>,
    token_store: tauri::State<'_, SessionTokenStore>,
    client: tauri::State<'_, reqwest::Client>,
) -> Result<(), String> {
    commands::ask::start_ask_flow(app, state, config_state, token_store, client).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Result;

    fn text_mentions(text: &str, keywords: &[&str]) -> bool {
        let normalized = text.to_ascii_lowercase();
        keywords.iter().any(|keyword| normalized.contains(keyword))
    }

    #[test]
    fn dock_reopen_restores_main_window_when_no_windows_are_visible() {
        assert!(should_restore_main_window_on_reopen(false));
    }

    #[test]
    fn dock_reopen_restores_main_window_even_when_capsule_is_visible() {
        assert!(should_restore_main_window_on_reopen(true));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn top_left_rect_converts_to_cocoa_bottom_left_coordinates() {
        // Primary screen 1512x982: upward-expanded popover at y=523..883 -> Cocoa y=99..459
        let rect = top_left_rect_to_cocoa_rect(726.0, 523.0, 344.0, 360.0, 982.0);
        assert_eq!(rect.origin, CocoaPoint { x: 726.0, y: 99.0 });
        assert_eq!(
            rect.size,
            CocoaSize {
                width: 344.0,
                height: 360.0
            }
        );

        // Secondary display stacked above primary (top-left y = -1080, height = 300)
        let above = top_left_rect_to_cocoa_rect(100.0, -1080.0, 344.0, 300.0, 982.0);
        assert_eq!(
            above.origin,
            CocoaPoint {
                x: 100.0,
                y: 1762.0
            }
        );

        // Secondary display below primary (top-left y = 1762, height = 300)
        let below = top_left_rect_to_cocoa_rect(100.0, 1762.0, 344.0, 300.0, 982.0);
        assert_eq!(
            below.origin,
            CocoaPoint {
                x: 100.0,
                y: -1080.0
            }
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn cocoa_rect_encoding_matches_nsscreen_frame() {
        use objc2::rc::autoreleasepool;
        use objc2::runtime::{AnyObject, Bool};
        use objc2::{class, msg_send, sel};

        autoreleasepool(|_| unsafe {
            let screens: *mut AnyObject = msg_send![class!(NSScreen), screens];
            if !screens.is_null() {
                let primary: *mut AnyObject = msg_send![screens, firstObject];
                if !primary.is_null() {
                    let frame: CocoaRect = msg_send![primary, frame];
                    assert!(frame.size.width > 0.0);
                    assert!(frame.size.height > 0.0);
                }
            }

            // Verify NSWindow exposes `setFrame:display:`, `setLevel:`, and `collectionBehavior`
            // with the exact Rust ABI encodings used at runtime.
            let ns_window_cls = class!(NSWindow);
            assert_eq!(
                ns_window_cls.verify_sel::<(CocoaRect, Bool), ()>(sel!(setFrame:display:)),
                Ok(()),
                "CocoaRect encoding must match -[NSWindow setFrame:display:]"
            );
            assert_eq!(
                ns_window_cls.verify_sel::<(isize,), ()>(sel!(setLevel:)),
                Ok(()),
                "isize encoding must match -[NSWindow setLevel:]"
            );
            assert_eq!(
                ns_window_cls.verify_sel::<(), usize>(sel!(collectionBehavior)),
                Ok(()),
                "usize encoding must match -[NSWindow collectionBehavior]"
            );
            assert_eq!(
                ns_window_cls.verify_sel::<(usize,), ()>(sel!(setCollectionBehavior:)),
                Ok(()),
                "usize encoding must match -[NSWindow setCollectionBehavior:]"
            );
            assert_eq!(
                ns_window_cls.verify_sel::<(), Bool>(sel!(isVisible)),
                Ok(()),
                "Bool encoding must match -[NSWindow isVisible]"
            );
            assert_eq!(
                ns_window_cls.verify_sel::<(), CocoaRect>(sel!(frame)),
                Ok(()),
                "CocoaRect encoding must match -[NSWindow frame]"
            );
            assert_eq!(
                ns_window_cls.verify_sel::<(CocoaRect,), CocoaRect>(sel!(contentRectForFrameRect:)),
                Ok(()),
                "CocoaRect encoding must match -[NSWindow contentRectForFrameRect:]"
            );
            let mouse_location: CocoaPoint = msg_send![class!(NSEvent), mouseLocation];
            assert!(mouse_location.x.is_finite() && mouse_location.y.is_finite());
        });
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn cocoa_mouse_to_content_local_maps_cocoa_points_to_top_left_viewport() {
        let content = CocoaRect {
            origin: CocoaPoint { x: 200.0, y: 100.0 },
            size: CocoaSize {
                width: 344.0,
                height: 280.0,
            },
        };

        // Top-left corner of window is Cocoa y = origin.y + height = 380.
        assert_eq!(
            cocoa_mouse_to_content_local(CocoaPoint { x: 245.4, y: 330.2 }, content),
            CapsulePointerPayload {
                x: 45.0,
                y: 50.0,
                inside: true,
            }
        );

        // Outside window bounds returns inside = false.
        assert_eq!(
            cocoa_mouse_to_content_local(CocoaPoint { x: 199.0, y: 200.0 }, content),
            CapsulePointerPayload {
                x: -1.0,
                y: -1.0,
                inside: false,
            }
        );

        // Secondary display with negative Cocoa Y coordinates.
        let lower_display = CocoaRect {
            origin: CocoaPoint {
                x: 100.0,
                y: -600.0,
            },
            size: CocoaSize {
                width: 344.0,
                height: 200.0,
            },
        };
        assert_eq!(
            cocoa_mouse_to_content_local(
                CocoaPoint {
                    x: 180.0,
                    y: -440.0
                },
                lower_display
            ),
            CapsulePointerPayload {
                x: 80.0,
                y: 40.0,
                inside: true,
            }
        );
    }

    #[test]
    fn desktop_client_version_header_matches_frontend_contract() {
        assert_eq!(crate::CLIENT_VERSION_HEADER, "X-OpenTypeless-Version");
        assert_eq!(crate::desktop_client_version(), env!("CARGO_PKG_VERSION"));
    }

    struct StaticSessionVault(&'static str);

    impl credentials::CredentialSecretReader for StaticSessionVault {
        fn get_secret(&self, _namespace: &str, _provider: &str) -> Result<Option<String>> {
            Ok(Some(self.0.to_string()))
        }
    }

    #[test]
    fn cloud_session_state_is_managed_before_setup_and_window_scripts() {
        let app = with_restored_session_token(
            tauri::test::mock_builder(),
            &StaticSessionVault("restored-token"),
        )
        .build(tauri::test::mock_context(tauri::test::noop_assets()))
        .unwrap();

        let state = app.state::<SessionTokenStore>();
        assert_eq!(
            state.0.lock().unwrap_or_else(|e| e.into_inner()).as_str(),
            "restored-token"
        );
    }

    #[test]
    fn shared_http_pool_survives_normal_gaps_between_dictations() {
        const {
            assert!(HTTP_POOL_IDLE_TIMEOUT_SECS >= 10 * 60);
            assert!(HTTP_TCP_KEEPALIVE_SECS <= HTTP_POOL_IDLE_TIMEOUT_SECS);
        }
        let _client = build_shared_http_client();
    }

    #[test]
    fn cli_action_parser_supports_first_and_later_instance_arguments() {
        let toggle = vec!["/usr/bin/opentypeless".to_string(), "toggle".to_string()];
        let ask = vec!["OpenTypeless.exe".to_string(), "ask".to_string()];

        assert_eq!(parse_cli_action(&toggle), Some(CliAction::Toggle));
        assert_eq!(parse_cli_action(&ask), Some(CliAction::Ask));
    }

    #[test]
    fn cli_action_parser_does_not_hijack_deep_links_or_ambiguous_commands() {
        let deep_link = vec![
            "opentypeless".to_string(),
            "opentypeless://auth/callback?mode=toggle".to_string(),
        ];
        let ambiguous = vec![
            "opentypeless".to_string(),
            "toggle".to_string(),
            "ask".to_string(),
        ];

        assert_eq!(parse_cli_action(&deep_link), None);
        assert_eq!(parse_cli_action(&ambiguous), None);
    }

    #[test]
    fn ask_window_close_keeps_popup_available_for_future_results() {
        assert!(should_preserve_auxiliary_window_on_close("ask"));
        assert!(!should_preserve_auxiliary_window_on_close("main"));
    }

    #[test]
    fn ask_window_fallback_uses_ask_route() {
        let url = tauri::WebviewUrl::App("index.html#ask".into());
        match url {
            tauri::WebviewUrl::App(path) => assert_eq!(path.to_string_lossy(), "index.html#ask"),
            _ => panic!("expected app url"),
        }
    }

    #[test]
    fn ask_window_config_uses_floating_note_chrome() {
        let manifest_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let tauri_config: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(manifest_dir.join("tauri.conf.json")).unwrap(),
        )
        .unwrap();
        let ask = tauri_config["app"]["windows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|window| window["label"].as_str() == Some("ask"))
            .unwrap();

        assert_eq!(ask["decorations"].as_bool(), Some(false));
        assert_eq!(ask["transparent"].as_bool(), Some(true));
        assert_eq!(ask["shadow"].as_bool(), Some(false));
        assert_eq!(ask["resizable"].as_bool(), Some(false));
        assert_eq!(ask["width"].as_i64(), Some(400));
        assert_eq!(ask["height"].as_i64(), Some(220));
    }

    #[test]
    fn linux_launch_env_detects_nvidia_wayland_only_for_matching_tuple() {
        let base = LinuxLaunchEnv {
            session_type: "wayland".to_string(),
            wayland_display: Some("wayland-0".to_string()),
            display: Some(":0".to_string()),
            gdk_backend: None,
            webkit_disable_dmabuf: None,
            webkit_disable_compositing: None,
            webkit_force_sandbox: None,
            libgl_always_software: None,
            glx_vendor: None,
            xdg_runtime_dir_present: true,
            systemd_seats_present: false,
            systemd_users_present: false,
            nvidia_driver_present: false,
            amd_driver_present: true,
            intel_driver_present: false,
        };

        assert!(!base.is_nvidia_wayland());

        let mut nvidia = base.clone();
        nvidia.glx_vendor = Some("nvidia".to_string());
        assert!(nvidia.is_nvidia_wayland());

        let mut x11_nvidia = nvidia;
        x11_nvidia.session_type = "x11".to_string();
        assert!(!x11_nvidia.is_nvidia_wayland());
    }

    #[test]
    fn linux_launch_env_builds_only_requested_safe_workarounds() {
        let base = LinuxLaunchEnv {
            session_type: "wayland".to_string(),
            wayland_display: Some("wayland-0".to_string()),
            display: Some(":0".to_string()),
            gdk_backend: None,
            webkit_disable_dmabuf: None,
            webkit_disable_compositing: None,
            webkit_force_sandbox: None,
            libgl_always_software: None,
            glx_vendor: None,
            xdg_runtime_dir_present: true,
            systemd_seats_present: false,
            systemd_users_present: false,
            nvidia_driver_present: false,
            amd_driver_present: true,
            intel_driver_present: false,
        };

        assert_eq!(
            linux_workaround_plan(&base, false, false, false, false),
            LinuxWorkaroundPlan::default()
        );
        assert_eq!(
            linux_workaround_plan(&base, true, true, true, true),
            LinuxWorkaroundPlan {
                disable_dmabuf: true,
                disable_compositing: true,
                force_software_gl: true,
                force_gdk_x11: true,
            }
        );

        let mut without_x11 = base;
        without_x11.display = None;
        assert!(!linux_workaround_plan(&without_x11, false, false, true, false).force_gdk_x11);
    }

    #[test]
    fn auto_start_sync_uses_actual_state_when_enable_fails() {
        let outcome = reconcile_auto_start_preference(true, Ok(false), |_| {
            Err("Login item failed".to_string())
        });

        assert!(!outcome.config_auto_start);
        assert_eq!(
            outcome.error.as_deref(),
            Some("Failed to enable launch at startup: Login item failed")
        );
    }

    #[test]
    fn auto_start_sync_keeps_preference_when_apply_succeeds() {
        let outcome = reconcile_auto_start_preference(true, Ok(false), |_| Ok(()));

        assert!(outcome.config_auto_start);
        assert_eq!(outcome.error, None);
    }

    #[test]
    fn macos_bundle_merges_info_plist_with_local_speech_permissions() {
        let manifest_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let tauri_config: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(manifest_dir.join("tauri.conf.json")).unwrap(),
        )
        .unwrap();

        assert_eq!(
            tauri_config
                .pointer("/bundle/macOS/infoPlist")
                .and_then(serde_json::Value::as_str),
            Some("./Info.plist")
        );

        let info_plist = plist::Value::from_file(manifest_dir.join("Info.plist")).unwrap();
        let info_plist = info_plist.as_dictionary().unwrap();
        let microphone_usage = info_plist
            .get("NSMicrophoneUsageDescription")
            .and_then(plist::Value::as_string)
            .unwrap_or_default();
        let speech_usage = info_plist
            .get("NSSpeechRecognitionUsageDescription")
            .and_then(plist::Value::as_string)
            .unwrap_or_default();

        assert!(text_mentions(
            microphone_usage,
            &["microphone", "voice", "speech"]
        ));
        assert!(text_mentions(
            speech_usage,
            &["speech", "transcrib", "dictation", "voice"]
        ));
    }
}

/// Persisted window position and size.
#[derive(serde::Serialize, serde::Deserialize, Clone)]
struct WindowState {
    x: i32,
    y: i32,
    width: u32,
    height: u32,
}

#[tauri::command]
async fn start_recording(state: tauri::State<'_, pipeline::PipelineHandle>) -> Result<(), String> {
    state.start().await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn stop_recording(state: tauri::State<'_, pipeline::PipelineHandle>) -> Result<(), String> {
    state.stop().await.map_err(|e| e.to_string())
}

#[tauri::command]
fn abort_recording(state: tauri::State<'_, pipeline::PipelineHandle>) -> Result<(), String> {
    state.abort();
    Ok(())
}

#[tauri::command]
async fn retry_last_audio(
    use_local: Option<bool>,
    state: tauri::State<'_, pipeline::PipelineHandle>,
) -> Result<(), String> {
    state
        .retry_last_audio(use_local.unwrap_or(false))
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn dismiss_last_audio(state: tauri::State<'_, pipeline::PipelineHandle>) -> Result<(), String> {
    state.dismiss_last_audio();
    Ok(())
}

#[cfg(any(target_os = "linux", test))]
#[derive(Debug, Clone, PartialEq, Eq)]
struct LinuxLaunchEnv {
    session_type: String,
    wayland_display: Option<String>,
    display: Option<String>,
    gdk_backend: Option<String>,
    webkit_disable_dmabuf: Option<String>,
    webkit_disable_compositing: Option<String>,
    webkit_force_sandbox: Option<String>,
    libgl_always_software: Option<String>,
    glx_vendor: Option<String>,
    xdg_runtime_dir_present: bool,
    systemd_seats_present: bool,
    systemd_users_present: bool,
    nvidia_driver_present: bool,
    amd_driver_present: bool,
    intel_driver_present: bool,
}

#[cfg(any(target_os = "linux", test))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct LinuxWorkaroundPlan {
    disable_dmabuf: bool,
    disable_compositing: bool,
    force_software_gl: bool,
    force_gdk_x11: bool,
}

#[cfg(any(target_os = "linux", test))]
fn linux_workaround_plan(
    env: &LinuxLaunchEnv,
    disable_dmabuf: bool,
    disable_compositing: bool,
    force_gdk_x11: bool,
    force_software_gl: bool,
) -> LinuxWorkaroundPlan {
    LinuxWorkaroundPlan {
        disable_dmabuf: env.is_nvidia_wayland() || disable_dmabuf,
        disable_compositing,
        force_software_gl,
        force_gdk_x11: force_gdk_x11 && env.display.is_some(),
    }
}

#[cfg(any(target_os = "linux", test))]
impl LinuxLaunchEnv {
    #[cfg(target_os = "linux")]
    fn current() -> Self {
        Self {
            session_type: crate::platform::current_session_type(),
            wayland_display: std::env::var("WAYLAND_DISPLAY").ok(),
            display: std::env::var("DISPLAY").ok(),
            gdk_backend: std::env::var("GDK_BACKEND").ok(),
            webkit_disable_dmabuf: std::env::var("WEBKIT_DISABLE_DMABUF_RENDERER").ok(),
            webkit_disable_compositing: std::env::var("WEBKIT_DISABLE_COMPOSITING_MODE").ok(),
            webkit_force_sandbox: std::env::var("WEBKIT_FORCE_SANDBOX").ok(),
            libgl_always_software: std::env::var("LIBGL_ALWAYS_SOFTWARE").ok(),
            glx_vendor: std::env::var("__GLX_VENDOR_LIBRARY_NAME").ok(),
            xdg_runtime_dir_present: std::env::var("XDG_RUNTIME_DIR")
                .is_ok_and(|value| !value.trim().is_empty()),
            systemd_seats_present: std::path::Path::new("/run/systemd/seats").exists(),
            systemd_users_present: std::path::Path::new("/run/systemd/users").exists(),
            nvidia_driver_present: std::path::Path::new("/proc/driver/nvidia").exists()
                || linux_drm_vendor_present("0x10de"),
            amd_driver_present: linux_drm_vendor_present("0x1002"),
            intel_driver_present: linux_drm_vendor_present("0x8086"),
        }
    }

    fn is_nvidia_wayland(&self) -> bool {
        self.session_type == "wayland"
            && (self.nvidia_driver_present
                || self
                    .glx_vendor
                    .as_deref()
                    .is_some_and(|value| value.eq_ignore_ascii_case("nvidia")))
    }
}

#[cfg(target_os = "linux")]
fn linux_drm_vendor_present(expected_vendor: &str) -> bool {
    std::fs::read_dir("/sys/class/drm")
        .into_iter()
        .flatten()
        .flatten()
        .any(|entry| {
            std::fs::read_to_string(entry.path().join("device/vendor"))
                .is_ok_and(|vendor| vendor.trim().eq_ignore_ascii_case(expected_vendor))
        })
}

#[cfg(target_os = "linux")]
fn env_flag_enabled(name: &str) -> bool {
    std::env::var(name).is_ok_and(|value| matches!(value.as_str(), "1" | "true" | "TRUE" | "yes"))
}

/// Apply Linux WebKit/GTK environment workarounds before any WebView is created.
fn apply_linux_workarounds() {
    #[cfg(target_os = "linux")]
    {
        let env = LinuxLaunchEnv::current();
        let plan = linux_workaround_plan(
            &env,
            env_flag_enabled("OPENTYPELESS_DISABLE_WEBKIT_DMABUF"),
            env_flag_enabled("OPENTYPELESS_DISABLE_WEBKIT_COMPOSITING"),
            env_flag_enabled("OPENTYPELESS_FORCE_GDK_X11"),
            env_flag_enabled("OPENTYPELESS_FORCE_SOFTWARE_GL"),
        );

        if plan.disable_dmabuf {
            std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1");
        }
        if plan.disable_compositing {
            std::env::set_var("WEBKIT_DISABLE_COMPOSITING_MODE", "1");
        }
        if plan.force_software_gl {
            std::env::set_var("LIBGL_ALWAYS_SOFTWARE", "1");
        }
        if plan.force_gdk_x11 {
            std::env::set_var("GDK_BACKEND", "x11");
        }
    }
}

#[cfg(target_os = "linux")]
fn log_linux_launch_diagnostics(xinitthreads_status: linux_x11::XInitThreadsStatus) {
    let env = LinuxLaunchEnv::current();
    tracing::debug!(
        ?xinitthreads_status,
        session_type = %env.session_type,
        wayland_display_present = env.wayland_display.is_some(),
        display_present = env.display.is_some(),
        gdk_backend = ?env.gdk_backend,
        webkit_disable_dmabuf = ?env.webkit_disable_dmabuf,
        webkit_disable_compositing = ?env.webkit_disable_compositing,
        webkit_force_sandbox = ?env.webkit_force_sandbox,
        libgl_always_software = ?env.libgl_always_software,
        glx_vendor = ?env.glx_vendor,
        xdg_runtime_dir_present = env.xdg_runtime_dir_present,
        systemd_seats_present = env.systemd_seats_present,
        systemd_users_present = env.systemd_users_present,
        nvidia_driver_present = env.nvidia_driver_present,
        amd_driver_present = env.amd_driver_present,
        intel_driver_present = env.intel_driver_present,
        "Linux launch diagnostics"
    );
}

fn set_hotkey_registration_error_state(app: &tauri::AppHandle, message: Option<String>) {
    if let Some(state) = app.try_state::<HotkeyRegistrationError>() {
        *state.0.lock().unwrap_or_else(|e| e.into_inner()) = message;
    }
}

fn record_hotkey_registration_result(
    app: &tauri::AppHandle,
    supervisor: &hotkey::HotkeySupervisor,
    generation: u64,
    result: Result<(), String>,
) -> Result<(), String> {
    if !supervisor.is_current_generation(generation) {
        return Err(commands::misc::HOTKEY_REGISTRATION_SUPERSEDED_ERROR.to_string());
    }

    match result {
        Ok(()) => {
            supervisor.record_registration_success(generation);
            set_hotkey_registration_error_state(app, None);
            let _ = app.emit("hotkey:registration-recovered", ());
            Ok(())
        }
        Err(message) => {
            supervisor.record_registration_failure(generation, message.clone());
            set_hotkey_registration_error_state(app, Some(message.clone()));
            let _ = app.emit("hotkey:registration-failed", message.clone());
            Err(message)
        }
    }
}

fn spawn_hotkey_supervisor(app_handle: tauri::AppHandle) {
    tauri::async_runtime::spawn(async move {
        loop {
            let delay = app_handle
                .state::<hotkey::HotkeySupervisor>()
                .next_retry_delay()
                .unwrap_or_else(|| {
                    std::time::Duration::from_secs(hotkey::HOTKEY_SUPERVISOR_RETRY_DELAY_SECS)
                });
            tokio::time::sleep(delay).await;

            let supervisor = app_handle.state::<hotkey::HotkeySupervisor>();
            let Some(generation) = supervisor.begin_retry_registration_attempt() else {
                continue;
            };

            let config = match app_handle.state::<storage::ConfigManager>().load().await {
                Ok(config) => config,
                Err(error) => {
                    if !supervisor.is_current_generation(generation) {
                        continue;
                    }
                    let message = format!("Failed to load hotkey config for retry: {error}");
                    supervisor.record_registration_failure(generation, message.clone());
                    set_hotkey_registration_error_state(&app_handle, Some(message.clone()));
                    let _ = app_handle.emit("hotkey:registration-failed", message);
                    continue;
                }
            };

            if !supervisor.is_current_generation(generation) {
                continue;
            }

            let result = commands::misc::register_configured_shortcuts_for_generation(
                &app_handle,
                &config,
                &supervisor,
                generation,
            );
            if let Err(message) =
                record_hotkey_registration_result(&app_handle, &supervisor, generation, result)
            {
                tracing::warn!("Hotkey supervisor retry failed: {message}");
            } else {
                tracing::info!("Hotkey supervisor recovered global shortcut registration");
            }
        }
    });
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CliAction {
    Toggle,
    Ask,
}

fn parse_cli_action(args: &[String]) -> Option<CliAction> {
    let mut actions = args.iter().filter_map(|argument| match argument.as_str() {
        "toggle" => Some(CliAction::Toggle),
        "ask" => Some(CliAction::Ask),
        _ => None,
    });
    let action = actions.next()?;
    actions.next().is_none().then_some(action)
}

fn dispatch_cli_action(app: &tauri::AppHandle, action: CliAction) {
    match action {
        CliAction::Toggle => {
            let app_handle = app.clone();
            tauri::async_runtime::spawn(async move {
                let Some(pipeline) = app_handle.try_state::<pipeline::PipelineHandle>() else {
                    tracing::warn!("Ignoring CLI toggle before the recording pipeline is ready");
                    return;
                };
                let result = if pipeline.current_state() == pipeline::PipelineState::Idle {
                    pipeline.start().await
                } else {
                    pipeline.stop().await
                };
                if let Err(error) = result {
                    tracing::error!("CLI toggle failed: {error}");
                }
            });
        }
        CliAction::Ask => {
            let app_handle = app.clone();
            tauri::async_runtime::spawn(async move {
                if app_handle
                    .try_state::<commands::ask::AskDictationState>()
                    .is_none()
                {
                    tracing::warn!("Ignoring CLI ask before Ask Anything is ready");
                    return;
                }
                let ask_state = app_handle.state::<commands::ask::AskDictationState>();
                let config_state = app_handle.state::<storage::ConfigManager>();
                let token_store = app_handle.state::<SessionTokenStore>();
                let client = app_handle.state::<reqwest::Client>();
                if let Err(error) = commands::ask::start_ask_flow(
                    app_handle.clone(),
                    ask_state,
                    config_state,
                    token_store,
                    client,
                )
                .await
                {
                    tracing::error!("CLI ask failed: {error}");
                }
            });
        }
    }
}

pub fn run() {
    #[cfg(target_os = "linux")]
    let xinitthreads_status = linux_x11::init_xlib_threads();

    apply_linux_workarounds();

    logging::init_logging();

    #[cfg(target_os = "linux")]
    log_linux_launch_diagnostics(xinitthreads_status);

    #[cfg(target_os = "linux")]
    match xinitthreads_status {
        linux_x11::XInitThreadsStatus::Enabled => {
            tracing::debug!("Initialized Xlib thread support with XInitThreads");
        }
        linux_x11::XInitThreadsStatus::Unavailable => {
            tracing::debug!("libX11 unavailable; skipping XInitThreads");
        }
        linux_x11::XInitThreadsStatus::Failed => {
            tracing::warn!("XInitThreads returned failure; Xlib thread support may be unavailable");
        }
    }

    // Builder-managed state exists before Tauri creates configured webviews.
    // Registering this in `.setup(...)` races the main renderer's first invoke on WebView2.
    let builder = with_restored_session_token(
        tauri::Builder::default(),
        &credentials::SystemCredentialVault,
    );

    builder
        .plugin(tauri_plugin_store::Builder::default().build())
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_autostart::init(
            MacosLauncher::LaunchAgent,
            None,
        ))
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            if let Some(action) = parse_cli_action(&args) {
                dispatch_cli_action(app, action);
                return;
            }
            // Deep-link URL forwarding is handled automatically by the
            // "deep-link" feature of single-instance plugin.
            // Just focus the main window so the user sees the result.
            restore_main_window(app);
        }))
        .plugin(tauri_plugin_deep_link::init())
        .setup(|app| {
            // Open devtools only when the "devtools" feature is explicitly enabled
            #[cfg(feature = "devtools")]
            {
                if let Some(window) = app.get_webview_window("main") {
                    window.open_devtools();
                }
                if let Some(window) = app.get_webview_window("capsule") {
                    window.open_devtools();
                }
                if let Some(window) = app.get_webview_window("ask") {
                    window.open_devtools();
                }
            }

            #[cfg(target_os = "macos")]
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.set_effects(
                    tauri::window::EffectsBuilder::new()
                        .effect(tauri::window::Effect::Sidebar)
                        .state(tauri::window::EffectState::FollowsWindowActiveState)
                        .build(),
                );
            }

            #[cfg(target_os = "macos")]
            if let Some(window) = app.get_webview_window("capsule") {
                configure_capsule_window(&window);
            }

            let app_handle = app.handle().clone();

            // Initialize data directory and database
            let data_dir = app.path().app_data_dir()?;
            std::fs::create_dir_all(&data_dir)?;
            #[cfg(target_os = "macos")]
            {
                let event_app = app_handle.clone();
                app.manage(local_models::LocalModels::new(
                    &data_dir,
                    Arc::new(move |model, state| {
                        let _ = event_app.emit(
                            "local-model:progress",
                            local_models::LocalModelProgress {
                                model: model.to_string(),
                                state,
                            },
                        );
                    }),
                ));
            }
            let db_path = data_dir.join("opentypeless.db");

            // Initialize stores
            let config_manager = storage::ConfigManager::new(app_handle.clone());
            let history_store = storage::HistoryStore::new(db_path.clone())
                .map_err(|e| anyhow::anyhow!("Failed to init history store: {}", e))?;
            let dictionary_store = storage::DictionaryStore::new(db_path.clone())
                .map_err(|e| anyhow::anyhow!("Failed to init dictionary store: {}", e))?;
            let vault_store = vault::store::VaultStore::new(db_path)
                .map_err(|e| anyhow::anyhow!("Failed to init vault store: {}", e))?;

            let shared_client = build_shared_http_client();

            let app_registry = app_detector::registry::AppRegistry::builtin()
                .map_err(|error| anyhow::anyhow!("Failed to init app registry: {error}"))?;
            let app_mapping_store = app_detector::user_mappings::UserAppMappingStore::new(
                app_handle.clone(),
                app_registry,
            );
            let context_detector =
                app_detector::ContextDetectorHandle::start_default(app_mapping_store.clone());
            let pipeline_handle = pipeline::PipelineHandle::new(
                app_handle.clone(),
                shared_client.clone(),
                context_detector.clone(),
            );

            // Load initial config to get hotkey
            let mut initial_config =
                tauri::async_runtime::block_on(config_manager.load()).unwrap_or_default();
            sync_auto_start_preference(&app_handle, &config_manager, &mut initial_config);
            audio::cue::set_preset(&initial_config.cue_sound);
            audio::output_control::set_behavior(&initial_config.recording_audio_behavior);
            app.manage(config_manager);
            app.manage(history_store);
            app.manage(dictionary_store);
            app.manage(vault_store);
            app.manage(vault::VaultPickerState::new());
            app.manage(CapsulePointerTracker::default());
            app.manage(app_mapping_store);
            app.manage(shared_client);
            app.manage(context_detector);
            app.manage(pipeline_handle);
            app.manage(audio::monitor::MicMonitorState::default());
            app.manage(commands::ask::AskDictationState::default());
            app.manage(stt::aliyun_vocabulary::AliyunVocabularySync::default());
            app.manage(HotkeyModeCache(Arc::new(Mutex::new(
                initial_config.hotkey_mode.clone(),
            ))));
            app.manage(AskHotkeyCache(Arc::new(Mutex::new(
                initial_config.ask_hotkey.clone(),
            ))));
            app.manage(HotkeyRoleCache(Arc::new(Mutex::new(
                hotkey::hotkey_registration_plan_from_config(&initial_config.hotkeys)
                    .unwrap_or_default(),
            ))));
            app.manage(native_hotkey::NativeHotkeyRuntime::default());
            app.manage(mouse_hotkey::MouseHotkeyRuntime::default());
            let hotkey_registration_error = Arc::new(Mutex::new(None));
            app.manage(HotkeyRegistrationError(hotkey_registration_error.clone()));
            let hotkey_supervisor = hotkey::HotkeySupervisor::default();
            app.manage(hotkey_supervisor.clone());
            app.manage(CloseToTrayCache(Arc::new(Mutex::new(
                initial_config.close_to_tray,
            ))));
            // Register global shortcut from config
            let handler = hotkey::build_shortcut_handler(app_handle.clone());
            app.handle().plugin(
                tauri_plugin_global_shortcut::Builder::new()
                    .with_handler(handler)
                    .build(),
            )?;
            let generation = hotkey_supervisor.begin_registration_attempt();
            if let Err(message) = record_hotkey_registration_result(
                &app_handle,
                &hotkey_supervisor,
                generation,
                commands::misc::register_configured_shortcuts(&app_handle, &initial_config),
            ) {
                tracing::warn!("Initial global shortcut registration failed: {message}");
            }
            spawn_hotkey_supervisor(app_handle.clone());

            // System tray
            let tray_menu =
                tray::build_tray_menu(&app_handle, false, true, initial_config.capsule_auto_hide)
                    .map_err(|e| anyhow::anyhow!("Failed to build tray menu: {}", e))?;

            // macOS menu bars get a single-colour template icon the system tints for light
            // and dark mode; other platforms keep the full-colour app icon.
            #[cfg(target_os = "macos")]
            let tray_icon =
                tauri::image::Image::from_bytes(include_bytes!("../icons/tray-template.png"))?;
            #[cfg(not(target_os = "macos"))]
            let tray_icon = app
                .default_window_icon()
                .expect("default window icon missing")
                .clone();
            let tray = TrayIconBuilder::new()
                .icon(tray_icon)
                .icon_as_template(cfg!(target_os = "macos"))
                .menu(&tray_menu)
                .tooltip("Penfall")
                .on_menu_event(move |app, event| match event.id.as_ref() {
                    "quit" => {
                        app.exit(0);
                    }
                    "show_hide" => {
                        if let Some(window) = app.get_webview_window("main") {
                            let visible = window.is_visible().unwrap_or(false);
                            if visible {
                                let _ = window.hide();
                            } else {
                                let _ = window.show();
                                let _ = window.set_focus();
                            }
                            refresh_tray(app);
                        }
                    }
                    "record" => {
                        let handle = app.clone();
                        tauri::async_runtime::spawn(async move {
                            let pipeline = handle.state::<pipeline::PipelineHandle>();
                            if pipeline.current_state() == pipeline::PipelineState::Idle {
                                if let Err(e) = pipeline.start().await {
                                    tracing::error!("Tray start recording failed: {}", e);
                                }
                            } else if pipeline.current_state() == pipeline::PipelineState::Recording
                            {
                                if let Err(e) = pipeline.stop().await {
                                    tracing::error!("Tray stop recording failed: {}", e);
                                }
                            }
                        });
                    }
                    "toggle_capsule_auto_hide" => {
                        let handle = app.clone();
                        tauri::async_runtime::spawn(async move {
                            let config_state = handle.state::<storage::ConfigManager>();
                            let enabled = config_state
                                .load()
                                .await
                                .map(|config| !config.capsule_auto_hide)
                                .unwrap_or(true);
                            if let Err(e) = commands::config::save_capsule_auto_hide(
                                &handle,
                                &config_state,
                                enabled,
                            )
                            .await
                            {
                                tracing::error!("Tray capsule visibility toggle failed: {}", e);
                            }
                        });
                    }
                    "settings" => {
                        if let Some(window) = app.get_webview_window("main") {
                            let _ = window.emit("tray:settings", ());
                            let _ = window.show();
                            let _ = window.set_focus();
                            refresh_tray(app);
                        }
                    }
                    "history" => {
                        if let Some(window) = app.get_webview_window("main") {
                            let _ = window.emit("tray:history", ());
                            let _ = window.show();
                            let _ = window.set_focus();
                            refresh_tray(app);
                        }
                    }
                    "account" => {
                        if let Some(window) = app.get_webview_window("main") {
                            let _ = window.emit("navigate", "#/account");
                            let _ = window.show();
                            let _ = window.set_focus();
                            refresh_tray(app);
                        }
                    }
                    "about" => {
                        if let Some(window) = app.get_webview_window("main") {
                            let _ = window.emit("tray:about", ());
                            let _ = window.show();
                            let _ = window.set_focus();
                            refresh_tray(app);
                        }
                    }
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    let should_show = matches!(
                        event,
                        TrayIconEvent::Click {
                            button: MouseButton::Left,
                            button_state: MouseButtonState::Up,
                            ..
                        } | TrayIconEvent::DoubleClick {
                            button: MouseButton::Left,
                            ..
                        }
                    );
                    if should_show {
                        let app = tray.app_handle();
                        if let Some(window) = app.get_webview_window("main") {
                            let _ = window.show();
                            let _ = window.set_focus();
                            refresh_tray(app);
                        }
                    }
                })
                .build(app)?;

            app.manage(TrayHandle {
                tray: Mutex::new(tray),
            });

            // Close-to-tray: intercept window close
            if let Some(main_window) = app.get_webview_window("main") {
                let handle = app.handle().clone();
                main_window.on_window_event(move |event| {
                    if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                        if let Some(monitor) = handle.try_state::<audio::monitor::MicMonitorState>()
                        {
                            monitor.stop();
                        }
                        let close_to_tray = *handle
                            .state::<CloseToTrayCache>()
                            .0
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        if close_to_tray {
                            api.prevent_close();
                            // Save window state before hiding (skip if minimized)
                            if let Some(w) = handle.get_webview_window("main") {
                                if let (Ok(pos), Ok(size)) = (w.outer_position(), w.outer_size()) {
                                    if pos.x > -1000
                                        && pos.y > -1000
                                        && size.width >= 720
                                        && size.height >= 480
                                    {
                                        let ws = WindowState {
                                            x: pos.x,
                                            y: pos.y,
                                            width: size.width,
                                            height: size.height,
                                        };
                                        if let Ok(store) = handle.store("settings.json") {
                                            if let Ok(val) = serde_json::to_value(&ws) {
                                                store.set("window_state", val);
                                                let _ = store.save();
                                            }
                                        }
                                    }
                                }
                                let _ = w.hide();
                            }
                            refresh_tray(&handle);
                        }
                    }
                });
            }

            if let Some(ask_window) = app.get_webview_window("ask") {
                attach_ask_window_close_handler(app.handle(), &ask_window);
            }

            // Restore window state from previous session
            if let Ok(store) = app.handle().store("settings.json") {
                if let Some(val) = store.get("window_state") {
                    if let Ok(ws) = serde_json::from_value::<WindowState>(val.clone()) {
                        // Validate: skip if coordinates are off-screen (e.g. -32000 from minimized state)
                        if ws.x > -1000 && ws.y > -1000 && ws.width >= 720 && ws.height >= 480 {
                            if let Some(window) = app.get_webview_window("main") {
                                let _ = window.set_position(tauri::Position::Physical(
                                    tauri::PhysicalPosition::new(ws.x, ws.y),
                                ));
                                let _ = window.set_size(tauri::Size::Physical(
                                    tauri::PhysicalSize::new(ws.width, ws.height),
                                ));
                            }
                        }
                    }
                }
            }

            // Start minimized: only show window if not configured to start minimized
            if !initial_config.start_minimized {
                if let Some(window) = app.get_webview_window("main") {
                    let _ = window.show();
                    let _ = window.set_focus();
                }
            }

            tracing::info!("Penfall started");

            // P1-2: Pre-warm HTTP connection pool in background
            let warm_handle = app_handle.clone();
            tauri::async_runtime::spawn(async move {
                let pipeline = warm_handle.state::<pipeline::PipelineHandle>();
                pipeline.pre_warm().await;
            });

            if stt::aliyun_vocabulary::should_sync_config(&initial_config) {
                stt::aliyun_vocabulary::trigger_sync(&app_handle);
            }

            let startup_args = std::env::args().collect::<Vec<_>>();
            if let Some(action) = parse_cli_action(&startup_args) {
                dispatch_cli_action(&app_handle, action);
            }

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            start_recording,
            stop_recording,
            abort_recording,
            retry_last_audio,
            dismiss_last_audio,
            commands::ask::ask_anything,
            commands::ask::start_ask_dictation,
            commands::ask::stop_ask_dictation,
            commands::ask::start_ask_flow,
            commands::ask::stop_ask_flow,
            commands::ask::abort_ask_dictation,
            commands::ask::take_pending_ask_message,
            commands::translation::set_active_translation_target,
            commands::app_mappings::get_latest_mapping_candidate,
            commands::app_mappings::list_custom_app_mappings,
            commands::app_mappings::save_custom_app_mapping,
            commands::app_mappings::update_custom_app_mapping,
            commands::app_mappings::set_custom_app_mapping_enabled,
            commands::app_mappings::delete_custom_app_mapping,
            commands::app_mappings::reset_custom_app_mappings,
            commands::app_mappings::set_family_scene_assignment,
            show_ask_window,
            set_capsule_bounds,
            set_capsule_pointer_tracking,
            commands::misc::check_accessibility_permission,
            commands::misc::request_accessibility_permission,
            commands::misc::request_browser_access,
            commands::config::get_config,
            commands::local_models::get_local_model_status,
            commands::local_models::start_local_model_download,
            commands::local_models::cancel_local_model_download,
            commands::local_models::delete_local_model,
            commands::config::update_config,
            commands::credentials::get_credential_status,
            commands::credentials::read_credential,
            commands::credentials::read_backup_credential,
            commands::credentials::set_credential,
            commands::credentials::clear_credential,
            commands::credentials::migrate_legacy_credentials,
            commands::stt::get_stt_provider_diagnostics,
            commands::stt::get_stt_recording_capability,
            commands::stt::cache_managed_stt_capability,
            commands::stt::clear_managed_stt_capability,
            commands::stt::test_stt_connection,
            commands::llm::test_llm_connection,
            commands::llm::bench_llm_connection,
            commands::llm::get_llm_model_capability,
            commands::stt::bench_stt_connection,
            commands::stt::fetch_stt_models,
            commands::stt::probe_stt_model,
            commands::llm::fetch_llm_models,
            commands::history::get_history,
            commands::history::clear_history,
            commands::history::delete_history_entry,
            commands::backup::restore_backup_data,
            commands::dictionary::get_dictionary,
            commands::dictionary::add_dictionary_entry,
            commands::dictionary::update_dictionary_entry,
            commands::dictionary::remove_dictionary_entry,
            commands::dictionary::get_correction_rules,
            commands::dictionary::add_correction_rule,
            commands::dictionary::update_correction_rule,
            commands::dictionary::remove_correction_rule,
            commands::vault::list_vault_entries,
            commands::vault::create_vault_entry,
            commands::vault::update_vault_entry,
            commands::vault::delete_vault_entry,
            commands::vault::reveal_vault_password,
            commands::vault::fill_vault_entry,
            commands::vault::vault_type_raw_text,
            commands::vault::dismiss_vault_picker,
            commands::dictionary::set_correction_rule_enabled,
            commands::dictionary::preview_dictionary_import,
            commands::dictionary::commit_dictionary_import,
            commands::dictionary::export_dictionary_json,
            commands::dictionary::export_dictionary_csv,
            commands::misc::update_hotkey,
            commands::misc::update_ask_hotkey,
            commands::misc::pause_hotkey,
            commands::misc::resume_hotkey,
            commands::misc::refresh_tray_labels,
            commands::misc::capture_mouse_button,
            commands::misc::preview_cue_sound,
            commands::misc::open_recordings_dir,
            commands::misc::start_mic_level_monitor,
            commands::misc::stop_mic_level_monitor,
            commands::misc::get_platform_capabilities,
            commands::misc::get_hotkey_registration_error,
            commands::misc::get_hotkey_status,
            commands::misc::get_system_diagnostics,
            commands::config::set_auto_start,
            commands::config::set_capsule_auto_hide,
            commands::config::get_session_token,
            commands::config::set_session_token,
        ])
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|_app, _event| {
            if matches!(
                _event,
                tauri::RunEvent::Exit | tauri::RunEvent::ExitRequested { .. }
            ) {
                audio::output_control::end_recording_session();
            }
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Reopen {
                has_visible_windows,
                ..
            } = _event
            {
                if should_restore_main_window_on_reopen(has_visible_windows) {
                    restore_main_window(_app);
                    refresh_tray(_app);
                }
            }
        });
}
