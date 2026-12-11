use std::sync::{RwLock, RwLockReadGuard, TryLockError};

use anyhow::{anyhow, Result};

// The legacy login keychain's interaction flag is process-wide. A background
// read may change it only while no regular vault operation is in progress.
static KEYCHAIN_ACCESS: RwLock<()> = RwLock::new(());

#[link(name = "Security", kind = "framework")]
extern "C" {
    fn SecKeychainGetUserInteractionAllowed(state: *mut u8) -> i32;
    fn SecKeychainSetUserInteractionAllowed(state: u8) -> i32;
}

pub(super) fn regular_access() -> RwLockReadGuard<'static, ()> {
    KEYCHAIN_ACCESS
        .read()
        .unwrap_or_else(|error| error.into_inner())
}

pub(super) fn read_without_prompt<T>(
    read: impl FnOnce() -> Result<Option<T>>,
) -> Result<Option<T>> {
    let _access = match KEYCHAIN_ACCESS.try_write() {
        Ok(guard) => guard,
        Err(TryLockError::WouldBlock) => return Ok(None),
        Err(TryLockError::Poisoned(error)) => error.into_inner(),
    };
    let mut previous = 0;
    // SAFETY: `previous` is a writable Security.framework Boolean output value.
    let status = unsafe { SecKeychainGetUserInteractionAllowed(&mut previous) };
    if status != 0 {
        return Err(anyhow!("get Keychain interaction state: OSStatus {status}"));
    }
    // SAFETY: 0 is a valid Security.framework Boolean. `_access` is held until
    // `_restore` restores the previous setting, including on early returns.
    let status = unsafe { SecKeychainSetUserInteractionAllowed(0) };
    if status != 0 {
        return Err(anyhow!("disable Keychain interaction: OSStatus {status}"));
    }
    let _restore = RestoreInteraction(previous);
    read()
}

struct RestoreInteraction(u8);

impl Drop for RestoreInteraction {
    fn drop(&mut self) {
        // SAFETY: The saved value was returned by Security.framework.
        let status = unsafe { SecKeychainSetUserInteractionAllowed(self.0) };
        if status != 0 {
            tracing::warn!("Failed to restore Keychain interaction: OSStatus {status}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn background_read_suppresses_interaction_and_restores_it_on_error() {
        fn interaction_state() -> u8 {
            let mut state = 0;
            // SAFETY: `state` is a writable Security.framework Boolean output value.
            assert_eq!(
                unsafe { SecKeychainGetUserInteractionAllowed(&mut state) },
                0
            );
            state
        }

        let previous = interaction_state();
        let result = read_without_prompt::<()>(|| {
            assert_eq!(interaction_state(), 0);
            Err(anyhow!("fixture read failed"))
        });
        assert_eq!(result.unwrap_err().to_string(), "fixture read failed");
        assert_eq!(interaction_state(), previous);

        let _access = regular_access();
        let skipped = read_without_prompt::<()>(|| panic!("regular vault operation in progress"));
        assert!(skipped.unwrap().is_none());
    }
}
