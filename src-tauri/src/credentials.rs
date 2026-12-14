use anyhow::{anyhow, Context, Result};
use chrono::SecondsFormat;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use crate::storage::AppConfig;

#[cfg(target_os = "macos")]
mod macos;

static SYSTEM_SECRET_CACHE: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();

fn secret_cache() -> &'static Mutex<HashMap<String, String>> {
    SYSTEM_SECRET_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn cached_system_secret(account: &str) -> Option<String> {
    secret_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(account)
        .cloned()
}

fn cache_system_secret(account: &str, secret: &str) {
    secret_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(account.to_string(), secret.to_string());
}

fn evict_system_secret(account: &str) {
    secret_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(account);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WarmSecretResult {
    Warmed,
    Missing,
    DeferredAuthorization,
}

fn is_non_interactive_keychain_error(error: &anyhow::Error) -> bool {
    let message = error.to_string().to_ascii_lowercase();
    message.contains("user interaction is not allowed")
        || message.contains("user name or passphrase you entered is not correct")
        || message.contains("interaction not allowed")
}

// Keychain service name. It predates the rename to Penfall and must not change: the saved API
// keys live under it, so a new value would make them unreadable and force re-entering every key.
const SERVICE_NAME: &str = "Voice Input MVP";
const API_KEY_ACCOUNT_SUFFIX: &str = "api_key";
const STORED_CREDENTIAL_VERSION: u8 = 1;
const CLOUD_SESSION_NAMESPACE: &str = "session";
const CLOUD_SESSION_PROVIDER: &str = "cloud";

pub(crate) fn http_origin(base_url: &str) -> Option<String> {
    let parsed = url::Url::parse(base_url.trim()).ok()?;
    matches!(parsed.scheme(), "http" | "https").then(|| parsed.origin().ascii_serialization())
}

pub trait CredentialVault {
    fn set_secret(&self, namespace: &str, provider: &str, secret: &str) -> Result<()>;
}

pub trait CredentialSecretReader {
    fn get_secret(&self, namespace: &str, provider: &str) -> Result<Option<String>>;

    fn get_stored_credential(
        &self,
        namespace: &str,
        provider: &str,
    ) -> Result<Option<StoredCredential>> {
        Ok(self
            .get_secret(namespace, provider)?
            .map(|value| StoredCredential {
                value,
                origin: None,
                updated_at: None,
            }))
    }

    fn get_secret_updated_at(&self, _namespace: &str, _provider: &str) -> Result<Option<String>> {
        Ok(None)
    }
}

pub trait CredentialSecretRemover {
    fn remove_secret(&self, namespace: &str, provider: &str) -> Result<()>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CredentialRef {
    pub namespace: String,
    pub provider: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CredentialMigrationReport {
    pub migrated: Vec<CredentialRef>,
}

#[derive(Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredCredential {
    pub value: String,
    pub origin: Option<String>,
    pub updated_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredCredentialPayload {
    version: u8,
    secret_kind: String,
    value: String,
    updated_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    origin: Option<String>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct SystemCredentialVault;

impl SystemCredentialVault {
    fn account(namespace: &str, provider: &str) -> String {
        // One DashScope credential is shared by ASR and Qwen polish.
        let (namespace, provider) = if (namespace.trim() == "llm" && provider.trim() == "qwen")
            || (namespace.trim() == "stt" && provider.trim() == "aliyun-qwen-audio")
        {
            ("stt", "aliyun-qwen3-asr")
        } else {
            (namespace, provider)
        };
        format!(
            "{}.{}.{}",
            namespace.trim(),
            provider.trim(),
            API_KEY_ACCOUNT_SUFFIX
        )
    }

    pub fn has_secret(&self, namespace: &str, provider: &str) -> Result<bool> {
        Ok(self.get_secret(namespace, provider)?.is_some())
    }

    pub(crate) fn warm_secret(&self, namespace: &str, provider: &str) -> Result<WarmSecretResult> {
        let account = Self::account(namespace, provider);
        if cached_system_secret(&account).is_some() {
            return Ok(WarmSecretResult::Warmed);
        }
        #[cfg(target_os = "macos")]
        let read = macos::read_without_prompt(|| read_system_secret_inner(&account));
        #[cfg(not(target_os = "macos"))]
        let read = read_system_secret(&account);

        match read {
            Ok(Some(secret)) => {
                cache_system_secret(&account, &secret);
                Ok(WarmSecretResult::Warmed)
            }
            Ok(None) => Ok(WarmSecretResult::Missing),
            Err(error) if is_non_interactive_keychain_error(&error) => {
                Ok(WarmSecretResult::DeferredAuthorization)
            }
            Err(error) => Err(error),
        }
    }

    pub fn remove_secret(&self, namespace: &str, provider: &str) -> Result<()> {
        delete_system_secret(&Self::account(namespace, provider))
    }

    pub fn set_secret_with_origin(
        &self,
        namespace: &str,
        provider: &str,
        secret: &str,
        origin: Option<String>,
    ) -> Result<()> {
        let stored = encode_stored_credential(secret, &current_credential_timestamp(), origin)
            .map_err(|e| anyhow!("encode credential payload for {namespace}.{provider}: {e}"))?;
        write_system_secret(&Self::account(namespace, provider), &stored)
    }
}

impl CredentialVault for SystemCredentialVault {
    fn set_secret(&self, namespace: &str, provider: &str, secret: &str) -> Result<()> {
        self.set_secret_with_origin(namespace, provider, secret, None)
    }
}

impl CredentialSecretReader for SystemCredentialVault {
    fn get_secret(&self, namespace: &str, provider: &str) -> Result<Option<String>> {
        Ok(self
            .get_stored_credential(namespace, provider)?
            .map(|credential| credential.value))
    }

    fn get_stored_credential(
        &self,
        namespace: &str,
        provider: &str,
    ) -> Result<Option<StoredCredential>> {
        read_system_secret(&Self::account(namespace, provider))?
            .map(|stored| decode_stored_credential(&stored))
            .transpose()
    }

    fn get_secret_updated_at(&self, namespace: &str, provider: &str) -> Result<Option<String>> {
        Ok(self
            .get_stored_credential(namespace, provider)?
            .and_then(|credential| credential.updated_at))
    }
}

impl CredentialSecretRemover for SystemCredentialVault {
    fn remove_secret(&self, namespace: &str, provider: &str) -> Result<()> {
        Self::remove_secret(self, namespace, provider)
    }
}

pub fn load_cloud_session_token<V: CredentialSecretReader>(vault: &V) -> Result<Option<String>> {
    Ok(vault
        .get_secret(CLOUD_SESSION_NAMESPACE, CLOUD_SESSION_PROVIDER)?
        .filter(|token| !token.trim().is_empty()))
}

pub fn store_cloud_session_token<V: CredentialVault + CredentialSecretReader>(
    vault: &V,
    token: &str,
) -> Result<()> {
    if token.trim().is_empty() {
        return Err(anyhow!("cloud session token is empty"));
    }
    vault.set_secret(CLOUD_SESSION_NAMESPACE, CLOUD_SESSION_PROVIDER, token)?;
    if load_cloud_session_token(vault)?.as_deref() != Some(token) {
        return Err(anyhow!("cloud session vault verification failed"));
    }
    Ok(())
}

pub fn remove_cloud_session_token<V: CredentialSecretRemover>(vault: &V) -> Result<()> {
    vault.remove_secret(CLOUD_SESSION_NAMESPACE, CLOUD_SESSION_PROVIDER)
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
fn system_entry(account: &str) -> Result<keyring::Entry> {
    keyring::Entry::new(SERVICE_NAME, account).context("open system credential vault")
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
fn write_system_secret(account: &str, secret: &str) -> Result<()> {
    #[cfg(target_os = "macos")]
    let _access = macos::regular_access();
    system_entry(account)?
        .set_password(secret)
        .with_context(|| format!("write system credential vault {account}"))?;
    cache_system_secret(account, secret);
    Ok(())
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
fn write_system_secret(_account: &str, _secret: &str) -> Result<()> {
    Err(anyhow!(
        "system credential vault is not supported on this platform"
    ))
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
fn read_system_secret(account: &str) -> Result<Option<String>> {
    if let Some(cached) = cached_system_secret(account) {
        return Ok(Some(cached));
    }
    #[cfg(target_os = "macos")]
    let _access = macos::regular_access();
    let secret = read_system_secret_inner(account)?;
    if let Some(value) = &secret {
        cache_system_secret(account, value);
    }
    Ok(secret)
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
fn read_system_secret_inner(account: &str) -> Result<Option<String>> {
    match system_entry(account)?.get_password() {
        Ok(secret) => Ok(Some(secret)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(error) => Err(anyhow!("read system credential vault {account}: {error}")),
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
fn read_system_secret(_account: &str) -> Result<Option<String>> {
    Err(anyhow!(
        "system credential vault is not supported on this platform"
    ))
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
fn delete_system_secret(account: &str) -> Result<()> {
    #[cfg(target_os = "macos")]
    let _access = macos::regular_access();
    match system_entry(account)?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => {
            evict_system_secret(account);
            Ok(())
        }
        Err(error) => Err(anyhow!("delete system credential vault {account}: {error}")),
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
fn delete_system_secret(_account: &str) -> Result<()> {
    Err(anyhow!(
        "system credential vault is not supported on this platform"
    ))
}

fn current_credential_timestamp() -> String {
    chrono::Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true)
}

fn encode_stored_credential(
    secret: &str,
    updated_at: &str,
    origin: Option<String>,
) -> Result<String> {
    serde_json::to_string(&StoredCredentialPayload {
        version: STORED_CREDENTIAL_VERSION,
        secret_kind: "apiKey".to_string(),
        value: secret.to_string(),
        updated_at: updated_at.to_string(),
        origin,
    })
    .context("serialize credential payload")
}

fn decode_stored_credential(stored: &str) -> Result<StoredCredential> {
    match serde_json::from_str::<StoredCredentialPayload>(stored) {
        Ok(payload) if payload.version == STORED_CREDENTIAL_VERSION => Ok(StoredCredential {
            value: payload.value,
            origin: payload.origin,
            updated_at: Some(payload.updated_at),
        }),
        _ => Ok(StoredCredential {
            value: stored.to_string(),
            origin: None,
            updated_at: None,
        }),
    }
}

pub fn migrate_legacy_config_secrets<V: CredentialVault + CredentialSecretReader>(
    config: &mut AppConfig,
    vault: &V,
) -> Result<CredentialMigrationReport> {
    let mut pending = Vec::new();

    if !config.stt_api_key.trim().is_empty() {
        pending.push((
            "stt".to_string(),
            config.stt_provider.clone(),
            config.stt_api_key.clone(),
        ));
    }
    if !config.stt_custom_api_key.trim().is_empty() {
        pending.push((
            "stt".to_string(),
            "custom-whisper".to_string(),
            config.stt_custom_api_key.clone(),
        ));
    }
    if !config.llm_api_key.trim().is_empty() {
        pending.push((
            "llm".to_string(),
            config.llm_provider.clone(),
            config.llm_api_key.clone(),
        ));
    }

    for (namespace, provider, secret) in &pending {
        vault.set_secret(namespace, provider, secret)?;
        let verified = vault.get_secret(namespace, provider)?;
        if verified.as_deref() != Some(secret.as_str()) {
            return Err(anyhow!(
                "credential vault verification failed for {namespace}.{provider}"
            ));
        }
    }

    if pending
        .iter()
        .any(|(namespace, provider, _)| namespace == "stt" && provider != "custom-whisper")
    {
        config.stt_api_key.clear();
    }
    if pending
        .iter()
        .any(|(namespace, provider, _)| namespace == "stt" && provider == "custom-whisper")
    {
        config.stt_custom_api_key.clear();
    }
    if pending.iter().any(|(namespace, _, _)| namespace == "llm") {
        config.llm_api_key.clear();
    }

    Ok(CredentialMigrationReport {
        migrated: pending
            .into_iter()
            .map(|(namespace, provider, _)| CredentialRef {
                namespace,
                provider,
            })
            .collect(),
    })
}

pub fn resolve_config_secret<V: CredentialSecretReader>(
    legacy_secret: &str,
    namespace: &str,
    provider: &str,
    vault: &V,
) -> Result<String> {
    if !legacy_secret.trim().is_empty() {
        return Ok(legacy_secret.to_string());
    }
    Ok(vault.get_secret(namespace, provider)?.unwrap_or_default())
}

pub fn stt_credential_provider(config: &AppConfig) -> &str {
    if config.stt_provider == crate::stt::config::CUSTOM_WHISPER_PROVIDER {
        crate::stt::config::CUSTOM_WHISPER_PROVIDER
    } else {
        &config.stt_provider
    }
}

pub fn resolve_stt_config_secret<V: CredentialSecretReader>(
    config: &AppConfig,
    vault: &V,
) -> Result<String> {
    // Local recognition has no key, so there is nothing to look up in the system vault.
    if config.stt_provider == crate::stt::config::LOCAL_SENSEVOICE_PROVIDER {
        return Ok(String::new());
    }
    let provider = stt_credential_provider(config);
    let legacy_secret = if provider == crate::stt::config::CUSTOM_WHISPER_PROVIDER {
        &config.stt_custom_api_key
    } else {
        &config.stt_api_key
    };

    resolve_config_secret(legacy_secret, "stt", provider, vault)
}

pub fn resolve_llm_config_secret<V: CredentialSecretReader>(
    config: &AppConfig,
    vault: &V,
) -> Result<String> {
    resolve_config_secret(&config.llm_api_key, "llm", &config.llm_provider, vault)
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::anyhow;
    use std::sync::Mutex;

    #[test]
    fn local_recognition_never_reads_the_vault() {
        struct UnreadableVault;
        impl CredentialSecretReader for UnreadableVault {
            fn get_secret(&self, _: &str, _: &str) -> Result<Option<String>> {
                Err(anyhow!("the vault must not be read"))
            }
        }
        let vault = UnreadableVault;
        let config = AppConfig {
            stt_provider: "local-sensevoice".into(),
            ..Default::default()
        };
        assert_eq!(resolve_stt_config_secret(&config, &vault).unwrap(), "");
    }

    #[test]
    fn dashscope_uses_one_vault_entry_for_transcription_and_polish() {
        assert_eq!(
            SystemCredentialVault::account("stt", "aliyun-qwen3-asr"),
            SystemCredentialVault::account("llm", "qwen")
        );
        assert_eq!(
            SystemCredentialVault::account("stt", "aliyun-qwen-audio"),
            SystemCredentialVault::account("stt", "aliyun-qwen3-asr")
        );
        assert_ne!(
            SystemCredentialVault::account("llm", "openai"),
            SystemCredentialVault::account("llm", "qwen")
        );
        assert_ne!(SERVICE_NAME, "OpenTypeless");
    }

    #[derive(Default)]
    struct MemoryVault {
        records: Mutex<Vec<(String, String, String)>>,
        fail_provider: Option<String>,
    }

    impl MemoryVault {
        fn with_failure(provider: &str) -> Self {
            Self {
                records: Mutex::new(Vec::new()),
                fail_provider: Some(provider.to_string()),
            }
        }

        fn records(&self) -> Vec<(String, String, String)> {
            self.records.lock().unwrap().clone()
        }
    }

    impl CredentialVault for MemoryVault {
        fn set_secret(&self, namespace: &str, provider: &str, secret: &str) -> Result<()> {
            if self.fail_provider.as_deref() == Some(provider) {
                return Err(anyhow!("vault write failed"));
            }
            self.records.lock().unwrap().push((
                namespace.to_string(),
                provider.to_string(),
                secret.to_string(),
            ));
            Ok(())
        }
    }

    impl CredentialSecretReader for MemoryVault {
        fn get_secret(&self, namespace: &str, provider: &str) -> Result<Option<String>> {
            Ok(self
                .records
                .lock()
                .unwrap()
                .iter()
                .rev()
                .find(|(record_namespace, record_provider, _)| {
                    record_namespace == namespace && record_provider == provider
                })
                .map(|(_, _, secret)| secret.clone()))
        }
    }

    #[test]
    fn migrates_plaintext_api_keys_and_clears_config_after_success() {
        let mut config = AppConfig {
            stt_provider: "deepgram".to_string(),
            stt_api_key: "stt-secret".to_string(),
            stt_custom_api_key: "custom-stt-secret".to_string(),
            llm_provider: "openai".to_string(),
            llm_api_key: "llm-secret".to_string(),
            ..AppConfig::default()
        };
        let vault = MemoryVault::default();

        let report = migrate_legacy_config_secrets(&mut config, &vault).unwrap();

        assert_eq!(
            vault.records(),
            vec![
                (
                    "stt".to_string(),
                    "deepgram".to_string(),
                    "stt-secret".to_string()
                ),
                (
                    "stt".to_string(),
                    "custom-whisper".to_string(),
                    "custom-stt-secret".to_string()
                ),
                (
                    "llm".to_string(),
                    "openai".to_string(),
                    "llm-secret".to_string()
                ),
            ]
        );
        assert_eq!(
            report.migrated,
            vec![
                CredentialRef {
                    namespace: "stt".to_string(),
                    provider: "deepgram".to_string(),
                },
                CredentialRef {
                    namespace: "stt".to_string(),
                    provider: "custom-whisper".to_string(),
                },
                CredentialRef {
                    namespace: "llm".to_string(),
                    provider: "openai".to_string(),
                },
            ]
        );
        assert!(config.stt_api_key.is_empty());
        assert!(config.stt_custom_api_key.is_empty());
        assert!(config.llm_api_key.is_empty());
    }

    #[test]
    fn keeps_plaintext_api_keys_when_any_vault_write_fails() {
        let mut config = AppConfig {
            stt_provider: "deepgram".to_string(),
            stt_api_key: "stt-secret".to_string(),
            stt_custom_api_key: "custom-stt-secret".to_string(),
            llm_provider: "openai".to_string(),
            llm_api_key: "llm-secret".to_string(),
            ..AppConfig::default()
        };
        let vault = MemoryVault::with_failure("openai");

        let result = migrate_legacy_config_secrets(&mut config, &vault);

        assert!(result.is_err());
        assert_eq!(config.stt_api_key, "stt-secret");
        assert_eq!(config.stt_custom_api_key, "custom-stt-secret");
        assert_eq!(config.llm_api_key, "llm-secret");
    }

    #[test]
    fn keeps_plaintext_api_keys_when_vault_verification_fails() {
        struct MismatchedReadVault;

        impl CredentialVault for MismatchedReadVault {
            fn set_secret(&self, _namespace: &str, _provider: &str, _secret: &str) -> Result<()> {
                Ok(())
            }
        }

        impl CredentialSecretReader for MismatchedReadVault {
            fn get_secret(&self, _namespace: &str, _provider: &str) -> Result<Option<String>> {
                Ok(Some("wrong-secret".to_string()))
            }
        }

        let mut config = AppConfig {
            stt_provider: "deepgram".to_string(),
            stt_api_key: "stt-secret".to_string(),
            ..AppConfig::default()
        };

        let result = migrate_legacy_config_secrets(&mut config, &MismatchedReadVault);

        assert!(result.is_err());
        assert_eq!(config.stt_api_key, "stt-secret");
    }

    #[test]
    fn resolves_missing_config_secret_from_vault() {
        struct ReadVault;

        impl CredentialSecretReader for ReadVault {
            fn get_secret(&self, namespace: &str, provider: &str) -> Result<Option<String>> {
                assert_eq!(namespace, "llm");
                assert_eq!(provider, "openai");
                Ok(Some("vault-secret".to_string()))
            }
        }

        let secret = resolve_config_secret("", "llm", "openai", &ReadVault).unwrap();

        assert_eq!(secret, "vault-secret");
    }

    #[test]
    fn resolves_in_memory_secret_before_vault() {
        struct PanicVault;

        impl CredentialSecretReader for PanicVault {
            fn get_secret(&self, _namespace: &str, _provider: &str) -> Result<Option<String>> {
                panic!("vault should not be read when legacy secret is present");
            }
        }

        let secret = resolve_config_secret("typed-secret", "llm", "openai", &PanicVault).unwrap();

        assert_eq!(secret, "typed-secret");
    }

    #[test]
    fn stored_credential_payload_round_trips_secret_and_metadata() {
        let origin = "https://example.test".to_string();
        let stored =
            encode_stored_credential("vault-secret", "2026-07-06T00:00:00Z", Some(origin.clone()))
                .unwrap();

        assert_ne!(stored, "vault-secret");

        let decoded = decode_stored_credential(&stored).unwrap();
        assert_eq!(decoded.origin, Some(origin));

        assert_eq!(decoded.value, "vault-secret");
        assert_eq!(decoded.updated_at.as_deref(), Some("2026-07-06T00:00:00Z"));
    }

    #[test]
    fn stored_credential_decoder_preserves_legacy_plaintext_secret() {
        let decoded = decode_stored_credential("legacy-secret").unwrap();

        assert_eq!(decoded.value, "legacy-secret");
        assert_eq!(decoded.updated_at, None);
    }

    #[test]
    fn resolves_regular_stt_secret_from_active_provider() {
        let config = AppConfig {
            stt_provider: "deepgram".to_string(),
            ..AppConfig::default()
        };
        let vault = MemoryVault::default();
        vault
            .set_secret("stt", "deepgram", "deepgram-secret")
            .unwrap();

        let secret = resolve_stt_config_secret(&config, &vault).unwrap();

        assert_eq!(secret, "deepgram-secret");
    }

    #[test]
    fn resolves_custom_stt_secret_from_custom_whisper_provider() {
        let config = AppConfig {
            stt_provider: crate::stt::config::CUSTOM_WHISPER_PROVIDER.to_string(),
            ..AppConfig::default()
        };
        let vault = MemoryVault::default();
        vault
            .set_secret(
                "stt",
                crate::stt::config::CUSTOM_WHISPER_PROVIDER,
                "custom-secret",
            )
            .unwrap();

        let secret = resolve_stt_config_secret(&config, &vault).unwrap();

        assert_eq!(secret, "custom-secret");
    }

    #[test]
    fn resolves_llm_secret_from_active_provider() {
        let config = AppConfig {
            llm_provider: "openai".to_string(),
            ..AppConfig::default()
        };
        let vault = MemoryVault::default();
        vault.set_secret("llm", "openai", "llm-secret").unwrap();

        let secret = resolve_llm_config_secret(&config, &vault).unwrap();

        assert_eq!(secret, "llm-secret");
    }

    #[test]
    fn secret_cache_stores_and_evicts_by_account() {
        let account = "test.secret_cache_stores_and_evicts.api_key";
        evict_system_secret(account);
        assert_eq!(cached_system_secret(account), None);

        cache_system_secret(account, "cached-payload");
        assert_eq!(
            cached_system_secret(account).as_deref(),
            Some("cached-payload")
        );

        evict_system_secret(account);
        assert_eq!(cached_system_secret(account), None);
    }

    #[test]
    fn detects_non_interactive_keychain_errors() {
        assert!(is_non_interactive_keychain_error(&anyhow!(
            "read system credential vault llm.openai.api_key: Platform secure storage failure: The user name or passphrase you entered is not correct."
        )));
        assert!(is_non_interactive_keychain_error(&anyhow!(
            "User interaction is not allowed."
        )));
        assert!(!is_non_interactive_keychain_error(&anyhow!(
            "unexpected I/O error"
        )));
    }
}
