//! Voice-triggered accounts & passwords vault.
//!
//! Security guarantees:
//! - Passwords are encrypted at rest with AES-256-GCM using a single Keychain master key.
//! - Floating picker payloads NEVER contain passwords; secrets are decrypted only in Rust
//!   at the moment the user clicks an entry to fill.
//! - Vault fills skip LLM polish, skip dictation history, skip correction learning, and
//!   never log secret values.

pub mod auth;
pub mod crypto;
pub mod intent;
pub mod store;

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

use crate::app_detector::types::TargetAppGuard;
use crate::app_detector::ContextDetectorHandle;
use crate::output::clipboard::{ClipboardOutput, ClipboardOutputOptions, PasteShortcut};
use crate::output::keyboard::KeyboardOutput;
use crate::output::{InsertionStrategy, TextOutput};
use crate::storage::AppConfig;

use self::auth::{AuthGate, VaultPasswordAuthPolicy};
use self::intent::VaultFieldKind;
use self::store::{rank_entries_for_picker, ActiveContextHints, VaultPickerItem, VaultStore};

/// How long the most recently filled username entry gets the "recently filled" badge in password mode.
const RECENT_ACCOUNT_BOOST_TTL: Duration = Duration::from_secs(120);

#[derive(Clone, Debug, Serialize)]
pub struct VaultPickerPayload {
    pub session_id: u64,
    pub kind: VaultFieldKind,
    pub raw_text: String,
    pub query: Option<String>,
    pub items: Vec<VaultPickerItem>,
}

struct ActivePickerSession {
    session_id: u64,
    kind: VaultFieldKind,
    raw_text: String,
    target_guard: TargetAppGuard,
    paste_shortcut: String,
    restore_clipboard_after_paste: bool,
}

pub struct VaultPickerState {
    next_session_id: AtomicU64,
    active: Mutex<Option<ActivePickerSession>>,
    last_filled_account: Mutex<Option<(i64, Instant)>>,
    auth_gate: Arc<AuthGate>,
}

impl Default for VaultPickerState {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Debug, serde::Deserialize)]
pub struct FillVaultEntryInput {
    pub session_id: u64,
    pub entry_id: i64,
    pub field: VaultFieldKind,
}

pub(crate) struct OpenPickerInput<'a> {
    pub kind: VaultFieldKind,
    pub raw_text: String,
    pub query: Option<String>,
    pub target_guard: TargetAppGuard,
    pub ctx_hints: &'a ActiveContextHints,
    pub config: &'a AppConfig,
    pub entries: &'a [store::VaultEntrySummary],
}

impl VaultPickerState {
    pub fn new() -> Self {
        Self {
            next_session_id: AtomicU64::new(1),
            active: Mutex::new(None),
            last_filled_account: Mutex::new(None),
            auth_gate: Arc::new(AuthGate::new()),
        }
    }

    pub fn auth_gate(&self) -> Arc<AuthGate> {
        self.auth_gate.clone()
    }

    pub fn recent_account_entry_id(&self) -> Option<i64> {
        let guard = self
            .last_filled_account
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        guard
            .filter(|(_, at)| at.elapsed() <= RECENT_ACCOUNT_BOOST_TTL)
            .map(|(id, _)| id)
    }

    pub fn record_filled_account(&self, entry_id: i64) {
        *self
            .last_filled_account
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some((entry_id, Instant::now()));
    }

    /// Opens a floating picker session on the Capsule and emits `vault:picker`.
    pub(crate) fn open_picker(&self, app_handle: &AppHandle, input: OpenPickerInput<'_>) {
        let session_id = self.next_session_id.fetch_add(1, Ordering::SeqCst);
        let items = rank_entries_for_picker(
            input.entries,
            input.kind,
            input.query.as_deref(),
            input.ctx_hints,
            self.recent_account_entry_id(),
        );

        *self.active.lock().unwrap_or_else(|e| e.into_inner()) = Some(ActivePickerSession {
            session_id,
            kind: input.kind,
            raw_text: input.raw_text.clone(),
            target_guard: input.target_guard,
            paste_shortcut: input.config.paste_shortcut.clone(),
            restore_clipboard_after_paste: input.config.restore_clipboard_after_paste,
        });

        let payload = VaultPickerPayload {
            session_id,
            kind: input.kind,
            raw_text: input.raw_text,
            query: input.query,
            items,
        };
        let _ = app_handle.emit("vault:picker", &payload);
    }

    pub fn dismiss(&self, app_handle: &AppHandle, session_id: Option<u64>) {
        let cleared = {
            let mut active = self.active.lock().unwrap_or_else(|e| e.into_inner());
            match (active.as_ref(), session_id) {
                (Some(current), Some(id)) if current.session_id == id => {
                    active.take();
                    true
                }
                (Some(_), None) => {
                    active.take();
                    true
                }
                _ => false,
            }
        };
        if cleared {
            if let Some(tracker) = app_handle.try_state::<crate::CapsulePointerTracker>() {
                tracker.stop();
            }
            let _ = app_handle.emit("vault:picker_closed", ());
        }
    }

    /// Decrypts (if password) and fills the chosen entry directly into the saved target field.
    pub async fn fill_entry(
        &self,
        app_handle: &AppHandle,
        store: &VaultStore,
        context_detector: &ContextDetectorHandle,
        config: &AppConfig,
        input: FillVaultEntryInput,
    ) -> Result<(), String> {
        let FillVaultEntryInput {
            session_id,
            entry_id,
            field: kind,
        } = input;
        let session = {
            let active = self.active.lock().unwrap_or_else(|e| e.into_inner());
            let current = active
                .as_ref()
                .filter(|s| s.session_id == session_id)
                .ok_or_else(|| "vault_session_expired".to_string())?;
            (
                current.target_guard.clone(),
                current.paste_shortcut.clone(),
                current.restore_clipboard_after_paste,
                current.kind,
            )
        };
        let (target_guard, paste_shortcut, restore_clipboard_after_paste, _session_kind) = session;

        if kind == VaultFieldKind::Password {
            let policy = VaultPasswordAuthPolicy::from_id(&config.vault_password_auth)
                .unwrap_or(VaultPasswordAuthPolicy::None);
            let gate = self.auth_gate.clone();
            tokio::task::spawn_blocking(move || {
                gate.verify(policy, "验证身份以填入 Penfall 中保存的密码")
            })
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())?;
        }

        let secret = store
            .read_field_value(entry_id, kind)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "vault_field_empty".to_string())?;

        // Close picker visually before typing so the target field is unobstructed.
        self.dismiss(app_handle, Some(session_id));

        // Restore focus to the original input field (including AXSecureTextField) if needed.
        if !target_guard.is_empty() {
            let detector = context_detector.clone();
            let guard = target_guard.clone();
            let restored =
                tokio::task::spawn_blocking(move || detector.restore_target_application(&guard))
                    .await
                    .unwrap_or(false);
            if !restored && kind == VaultFieldKind::Password {
                return Err("vault_target_lost".to_string());
            }
        }

        let result = type_vault_value(
            app_handle,
            VaultOutputRequest {
                value: &secret,
                is_credential: true,
                is_secret: kind == VaultFieldKind::Password,
                native_identity: target_guard.native_identity.as_deref(),
                paste_shortcut: &paste_shortcut,
                restore_clipboard_after_paste,
            },
        )
        .await?;

        tracing::info!(
            "Vault fill completed: field={:?}, chars={}, strategy={:?}, status={:?}",
            kind,
            secret.chars().count(),
            result.strategy_used,
            result.status
        );

        let _ = store.touch_last_used(entry_id);
        if kind == VaultFieldKind::Username {
            self.record_filled_account(entry_id);
        }
        Ok(())
    }

    /// Escape hatch: types the original spoken phrase ("我的账号") if the user actually
    /// meant to dictate those literal words.
    pub async fn type_raw_text(
        &self,
        app_handle: &AppHandle,
        context_detector: &ContextDetectorHandle,
        session_id: u64,
    ) -> Result<(), String> {
        let session = {
            let mut active = self.active.lock().unwrap_or_else(|e| e.into_inner());
            match active.as_ref() {
                Some(current) if current.session_id == session_id => active.take(),
                _ => None,
            }
        }
        .ok_or_else(|| "vault_session_expired".to_string())?;

        let _ = app_handle.emit("vault:picker_closed", ());

        if !session.target_guard.is_empty() {
            let detector = context_detector.clone();
            let guard = session.target_guard.clone();
            let _ =
                tokio::task::spawn_blocking(move || detector.restore_target_application(&guard))
                    .await;
        }

        type_vault_value(
            app_handle,
            VaultOutputRequest {
                value: &session.raw_text,
                is_credential: false,
                is_secret: false,
                native_identity: session.target_guard.native_identity.as_deref(),
                paste_shortcut: &session.paste_shortcut,
                restore_clipboard_after_paste: session.restore_clipboard_after_paste,
            },
        )
        .await
        .map(|_| ())
    }
}

struct VaultOutputRequest<'a> {
    value: &'a str,
    is_credential: bool,
    is_secret: bool,
    native_identity: Option<&'a str>,
    paste_shortcut: &'a str,
    restore_clipboard_after_paste: bool,
}

/// Decides whether a vault insertion should use clipboard paste instead of simulated keystrokes.
///
/// On macOS, `enigo::Keyboard::text()` posts up to 20 characters in a single `CGEvent` with
/// `keycode = 0` via `CGEventKeyboardSetUnicodeString`. In Chromium/Electron `<input type="password">`,
/// `<input type="tel">`, `<input type="number">`, and native `NSSecureTextField` (where IME is disabled
/// and `EnableSecureEventInput()` is active), multi-character `CGEventKeyboardSetUnicodeString` payloads
/// are truncated (e.g., Blink's `WebKeyboardEvent::text[4]` 3-char cap) or mangled by active modifiers.
/// Using a concealed, transient `NSPasteboard` write + native `Cmd+V` + lossless clipboard restore
/// guarantees byte-for-byte fidelity across every browser and app while keeping clipboard history clean.
fn should_use_clipboard_for_vault(is_credential: bool, strategy: InsertionStrategy) -> bool {
    if cfg!(target_os = "macos") && is_credential {
        return true;
    }
    strategy == InsertionStrategy::ClipboardPaste
}

async fn type_vault_value(
    app_handle: &AppHandle,
    req: VaultOutputRequest<'_>,
) -> Result<crate::output::InsertResult, String> {
    let strategy = InsertionStrategy::Auto.for_target(req.native_identity);
    let use_clipboard = should_use_clipboard_for_vault(req.is_credential, strategy);

    if use_clipboard {
        let options = ClipboardOutputOptions {
            restore_after_paste: req.restore_clipboard_after_paste || req.is_credential,
            paste_shortcut: PasteShortcut::from_config_value(req.paste_shortcut),
            auto_paste: true,
        };
        #[cfg(target_os = "macos")]
        let output = if req.is_secret {
            ClipboardOutput::with_concealed_options(options)
        } else {
            ClipboardOutput::with_options(options)
        };
        #[cfg(not(target_os = "macos"))]
        let output = ClipboardOutput::with_options(options);

        return output.type_text(req.value).await.map_err(|e| e.to_string());
    }

    let keyboard = KeyboardOutput::new(app_handle);
    match keyboard.type_text(req.value).await {
        Ok(res) => Ok(res),
        Err(kb_err) => {
            if req.is_secret {
                #[cfg(target_os = "macos")]
                {
                    let options = ClipboardOutputOptions {
                        restore_after_paste: true,
                        paste_shortcut: PasteShortcut::from_config_value(req.paste_shortcut),
                        auto_paste: true,
                    };
                    let output = ClipboardOutput::with_concealed_options(options);
                    output
                        .type_text(req.value)
                        .await
                        .map_err(|e| format!("{kb_err}; {e}"))
                }
                #[cfg(not(target_os = "macos"))]
                {
                    Err(kb_err.to_string())
                }
            } else {
                let options = ClipboardOutputOptions {
                    restore_after_paste: req.restore_clipboard_after_paste,
                    paste_shortcut: PasteShortcut::from_config_value(req.paste_shortcut),
                    auto_paste: true,
                };
                ClipboardOutput::with_options(options)
                    .type_text(req.value)
                    .await
                    .map_err(|e| format!("{kb_err}; {e}"))
            }
        }
    }
}

/// Convenience helper used by `pipeline.rs` to check whether a finalized transcript
/// should open the floating vault picker instead of running LLM polish & typing.
pub fn try_intercept_dictation(
    app_handle: &AppHandle,
    raw_text: &str,
    config: &AppConfig,
    target_guard: &TargetAppGuard,
    app_label: &str,
    context_detector: &ContextDetectorHandle,
) -> bool {
    if !config.vault_enabled {
        return false;
    }
    let Some(store) = app_handle.try_state::<VaultStore>() else {
        return false;
    };
    let Some(picker_state) = app_handle.try_state::<VaultPickerState>() else {
        return false;
    };

    let entries = match store.list_summaries() {
        Ok(entries) => entries,
        Err(error) => {
            tracing::warn!("Failed to read vault summaries for trigger check: {error}");
            return false;
        }
    };

    let Some(matched) = intent::match_vault_trigger(
        raw_text,
        &entries,
        &config.vault_account_triggers,
        &config.vault_password_triggers,
    ) else {
        return false;
    };

    let candidate_value = context_detector
        .latest_mapping_candidate()
        .map(|c| c.display_value)
        .unwrap_or_default();
    let hints = ActiveContextHints {
        app_label: app_label.to_string(),
        native_identity: target_guard.native_identity.clone().unwrap_or_default(),
        candidate_value,
    };

    picker_state.open_picker(
        app_handle,
        OpenPickerInput {
            kind: matched.kind,
            raw_text: raw_text.to_string(),
            query: matched.query,
            target_guard: target_guard.clone(),
            ctx_hints: &hints,
            config,
            entries: &entries,
        },
    );
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn macos_credential_fills_always_use_concealed_transient_clipboard_paste() {
        let chrome_strategy = InsertionStrategy::Auto.for_target(Some("com.google.Chrome"));
        let wechat_strategy = InsertionStrategy::Auto.for_target(Some("com.tencent.xinWeChat"));

        #[cfg(target_os = "macos")]
        {
            assert!(should_use_clipboard_for_vault(true, chrome_strategy));
            assert!(should_use_clipboard_for_vault(true, wechat_strategy));
            // Raw spoken phrase escape hatch still respects normal target strategy.
            assert!(!should_use_clipboard_for_vault(false, chrome_strategy));
            assert!(should_use_clipboard_for_vault(false, wechat_strategy));
        }

        #[cfg(not(target_os = "macos"))]
        {
            assert!(!should_use_clipboard_for_vault(true, chrome_strategy));
            assert!(should_use_clipboard_for_vault(
                true,
                InsertionStrategy::ClipboardPaste
            ));
        }
    }
}
