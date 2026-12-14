//! Optional macOS Touch ID / Apple Watch / login-password authentication gate
//! for filling or revealing vault passwords.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::Result;

const SESSION_UNLOCK_TTL: Duration = Duration::from_secs(5 * 60);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VaultPasswordAuthPolicy {
    /// Fill or reveal passwords without biometric prompt (default per user preference).
    None,
    /// Prompt Touch ID / system password once, then keep unlocked for 5 minutes.
    Session5m,
    /// Prompt Touch ID / system password on every password fill or reveal.
    Always,
}

impl VaultPasswordAuthPolicy {
    pub const DEFAULT_ID: &'static str = "none";

    pub fn id(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Session5m => "session_5m",
            Self::Always => "always",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        match id {
            "none" => Some(Self::None),
            "session_5m" => Some(Self::Session5m),
            "always" => Some(Self::Always),
            _ => None,
        }
    }
}

pub struct AuthGate {
    unlocked_until: Mutex<Option<Instant>>,
}

impl Default for AuthGate {
    fn default() -> Self {
        Self::new()
    }
}

impl AuthGate {
    pub const fn new() -> Self {
        Self {
            unlocked_until: Mutex::new(None),
        }
    }

    pub fn clear_session(&self) {
        *self
            .unlocked_until
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = None;
    }

    pub fn verify_with(
        &self,
        policy: VaultPasswordAuthPolicy,
        now: Instant,
        prompt: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        match policy {
            VaultPasswordAuthPolicy::None => Ok(()),
            VaultPasswordAuthPolicy::Session5m => {
                {
                    let guard = self
                        .unlocked_until
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    if guard.is_some_and(|until| now < until) {
                        return Ok(());
                    }
                }
                prompt()?;
                *self
                    .unlocked_until
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = Some(Instant::now() + SESSION_UNLOCK_TTL);
                Ok(())
            }
            VaultPasswordAuthPolicy::Always => prompt(),
        }
    }

    pub fn verify(&self, policy: VaultPasswordAuthPolicy, reason: &str) -> Result<()> {
        self.verify_with(policy, Instant::now(), || {
            platform::authenticate_device_owner(reason)
        })
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use std::ffi::c_void;
    use std::sync::mpsc;
    use std::time::Duration;

    use anyhow::{anyhow, bail, Result};
    use block2::RcBlock;
    use objc2::msg_send;
    use objc2::rc::autoreleasepool;
    use objc2::runtime::{AnyClass, AnyObject, Bool};

    #[link(name = "LocalAuthentication", kind = "framework")]
    extern "C" {}

    /// `LAPolicyDeviceOwnerAuthentication`: Touch ID / Apple Watch with login-password fallback.
    const LA_POLICY_DEVICE_OWNER_AUTHENTICATION: isize = 2;
    const NS_UTF8_STRING_ENCODING: usize = 4;
    const AUTH_TIMEOUT: Duration = Duration::from_secs(60);

    pub(super) fn authenticate_device_owner(reason: &str) -> Result<()> {
        let reason_owned = reason.to_string();
        autoreleasepool(|_| {
            let la_cls = AnyClass::get("LAContext")
                .ok_or_else(|| anyhow!("LocalAuthentication LAContext is unavailable"))?;
            let ns_string_cls = AnyClass::get("NSString")
                .ok_or_else(|| anyhow!("NSString class is unavailable"))?;

            // SAFETY: allocates and initializes an autoreleased LAContext + NSString reason.
            unsafe {
                let ctx_alloc: *mut AnyObject = msg_send![la_cls, alloc];
                let ctx_init: *mut AnyObject = msg_send![ctx_alloc, init];
                if ctx_init.is_null() {
                    bail!("Failed to initialize LAContext");
                }
                let ctx: *mut AnyObject = msg_send![ctx_init, autorelease];

                let mut error_ptr: *mut AnyObject = std::ptr::null_mut();
                let can_eval: Bool = msg_send![
                    ctx,
                    canEvaluatePolicy: LA_POLICY_DEVICE_OWNER_AUTHENTICATION,
                    error: &mut error_ptr
                ];
                if !can_eval.as_bool() {
                    bail!("vault_auth_unavailable");
                }

                let bytes = reason_owned.as_bytes();
                let str_alloc: *mut AnyObject = msg_send![ns_string_cls, alloc];
                let str_init: *mut AnyObject = msg_send![
                    str_alloc,
                    initWithBytes: bytes.as_ptr().cast::<c_void>(),
                    length: bytes.len(),
                    encoding: NS_UTF8_STRING_ENCODING
                ];
                if str_init.is_null() {
                    bail!("Failed to create NSString reason");
                }
                let ns_reason: *mut AnyObject = msg_send![str_init, autorelease];

                let (tx, rx) = mpsc::channel::<bool>();
                let reply = RcBlock::new(move |success: Bool, _err: *mut AnyObject| {
                    let _ = tx.send(success.as_bool());
                });

                let _: () = msg_send![
                    ctx,
                    evaluatePolicy: LA_POLICY_DEVICE_OWNER_AUTHENTICATION,
                    localizedReason: ns_reason,
                    reply: &*reply
                ];

                match rx.recv_timeout(AUTH_TIMEOUT) {
                    Ok(true) => Ok(()),
                    Ok(false) => bail!("vault_auth_cancelled"),
                    Err(_) => bail!("vault_auth_timeout"),
                }
            }
        })
    }
}

#[cfg(not(target_os = "macos"))]
mod platform {
    use anyhow::Result;

    pub(super) fn authenticate_device_owner(_reason: &str) -> Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::bail;
    use std::cell::Cell;

    #[test]
    fn policy_ids_round_trip() {
        assert_eq!(
            VaultPasswordAuthPolicy::from_id("none"),
            Some(VaultPasswordAuthPolicy::None)
        );
        assert_eq!(
            VaultPasswordAuthPolicy::from_id("session_5m"),
            Some(VaultPasswordAuthPolicy::Session5m)
        );
        assert_eq!(
            VaultPasswordAuthPolicy::from_id("always"),
            Some(VaultPasswordAuthPolicy::Always)
        );
        assert_eq!(VaultPasswordAuthPolicy::from_id("unknown"), None);
    }

    #[test]
    fn auth_gate_honors_none_session_and_always() {
        let gate = AuthGate::new();
        let prompts = Cell::new(0usize);
        let now = Instant::now();

        gate.verify_with(VaultPasswordAuthPolicy::None, now, || {
            prompts.set(prompts.get() + 1);
            Ok(())
        })
        .unwrap();
        assert_eq!(prompts.get(), 0);

        gate.verify_with(VaultPasswordAuthPolicy::Session5m, now, || {
            prompts.set(prompts.get() + 1);
            Ok(())
        })
        .unwrap();
        assert_eq!(prompts.get(), 1);

        // Within 5m session: cached without re-prompting.
        gate.verify_with(
            VaultPasswordAuthPolicy::Session5m,
            now + Duration::from_secs(60),
            || {
                prompts.set(prompts.get() + 1);
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(prompts.get(), 1);

        // Always prompts regardless of session cache.
        gate.verify_with(
            VaultPasswordAuthPolicy::Always,
            now + Duration::from_secs(65),
            || {
                prompts.set(prompts.get() + 1);
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(prompts.get(), 2);

        // After 5m expiry: prompts again.
        gate.verify_with(
            VaultPasswordAuthPolicy::Session5m,
            now + SESSION_UNLOCK_TTL + Duration::from_secs(1),
            || {
                prompts.set(prompts.get() + 1);
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(prompts.get(), 3);

        // Failed prompt returns error.
        let err = gate.verify_with(VaultPasswordAuthPolicy::Always, now, || {
            bail!("vault_auth_cancelled")
        });
        assert!(err.is_err());
    }
}
