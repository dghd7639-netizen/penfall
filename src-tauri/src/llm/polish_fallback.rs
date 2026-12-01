use std::collections::HashMap;
use std::time::{Duration, Instant};

use super::{LlmConfig, PolishRequest, PolishResponse};
use crate::credentials::{http_origin, CredentialSecretReader};
use crate::error::AppError;
use crate::storage::AppConfig;

const PRIMARY_QUOTA_COOLDOWN: Duration = Duration::from_secs(15 * 60);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PolishFailureKind {
    Quota,
    RateLimited,
    Timeout,
    Server,
    Connection,
    NoAnswer,
    Other,
}

pub(crate) fn polish_failure_kind(error: &AppError) -> PolishFailureKind {
    use PolishFailureKind::*;

    let message = match error {
        AppError::LlmQuota(_) | AppError::Quota(_) => return Quota,
        AppError::Timeout(_) | AppError::Api { status: 408, .. } => return Timeout,
        AppError::Api { body, .. } => body,
        AppError::Config(message) | AppError::Network(message) => message,
        _ => return Other,
    }
    .to_ascii_lowercase();

    if QUOTA_PHRASES.iter().any(|phrase| message.contains(phrase))
        || (message.contains("quota") && quota_reset_time(&message).is_some())
    {
        return Quota;
    }
    if matches!(error, AppError::Api { status: 429, .. }) {
        return if message.contains("quota") || quota_reset_time(&message).is_some() {
            Quota
        } else {
            RateLimited
        };
    }
    if matches!(
        error,
        AppError::Api {
            status: 500..=599,
            ..
        }
    ) {
        return Server;
    }
    if message.contains("timed out") || message.contains("timeout") {
        return Timeout;
    }
    if ["no polished text", "empty answer", "empty response"]
        .iter()
        .any(|phrase| message.contains(phrase))
    {
        return NoAnswer;
    }
    if matches!(error, AppError::Network(_)) {
        return Connection;
    }
    Other
}

const QUOTA_PHRASES: [&str; 3] = ["quota reached", "quota exceeded", "insufficient_quota"];

/// The quota wording and reset time found in part of an error body, so a body that is cut
/// short can keep them: e.g. `insufficient_quota, resets in 2h5m`. Nothing else is copied.
pub(crate) fn quota_markers(body: &str) -> Option<String> {
    let lower = body.to_ascii_lowercase();
    let phrase = QUOTA_PHRASES
        .iter()
        .copied()
        .find(|phrase| lower.contains(phrase))
        .or_else(|| lower.contains("quota").then_some("quota"));
    match (phrase, quota_reset_time(&lower)) {
        (Some(phrase), Some(reset)) => Some(format!("{phrase}, resets in {reset}")),
        (Some(phrase), None) => Some(phrase.to_string()),
        (None, Some(reset)) => Some(format!("resets in {reset}")),
        (None, None) => None,
    }
}

/// Extracts only a compact duration such as 3h47m35s from a gateway message.
fn quota_reset_time(message: &str) -> Option<&str> {
    for (index, phrase) in message.match_indices("resets in ") {
        let mut rest = message[index + phrase.len()..].trim_start();
        let start = rest;
        let mut remaining_units = "dhms";
        while !remaining_units.is_empty() {
            let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
            if !(1..=9).contains(&digits) {
                break;
            }
            let Some(unit) = rest.as_bytes().get(digits) else {
                break;
            };
            let Some((_, after)) = remaining_units.split_once(char::from(*unit)) else {
                break;
            };
            remaining_units = after;
            rest = &rest[digits + 1..];
            if rest.is_empty() || rest.starts_with([' ', '\t', '\n', '.', ',', '"', '\'', ')', '}'])
            {
                return Some(&start[..start.len() - rest.len()]);
            }
        }
    }
    None
}

/// Server bodies can echo private text. Only include the kind, status and validated reset time.
pub(crate) fn polish_error_summary(error: &AppError) -> String {
    let kind = polish_failure_kind(error);
    let (status, message) = match error {
        AppError::Api { status, body } => (Some(*status), body.as_str()),
        AppError::Quota(message)
        | AppError::LlmQuota(message)
        | AppError::Config(message)
        | AppError::Network(message) => (None, message.as_str()),
        _ => (None, ""),
    };
    let lower = message.to_ascii_lowercase();
    let reset = (kind == PolishFailureKind::Quota)
        .then(|| quota_reset_time(&lower))
        .flatten();
    match (status, reset) {
        (Some(status), Some(reset)) => format!("{kind:?} (HTTP {status}, resets in {reset})"),
        (Some(status), None) => format!("{kind:?} (HTTP {status})"),
        (None, Some(reset)) => format!("{kind:?} (resets in {reset})"),
        (None, None) => format!("{kind:?}"),
    }
}

pub(crate) fn resolve_backup_config(
    config: &AppConfig,
    vault: &impl CredentialSecretReader,
) -> Option<LlmConfig> {
    let provider = config.llm_fallback_provider.trim();
    let base_url = config.llm_fallback_base_url.trim();
    let model = config.llm_fallback_model.trim();
    if !config.llm_fallback_enabled
        || provider.is_empty()
        || provider.eq_ignore_ascii_case("cloud")
        || base_url.is_empty()
        || model.is_empty()
    {
        return None;
    }
    let api_key = if super::provider_requires_api_key(provider) {
        match vault.get_stored_credential("llm-fallback", provider) {
            Ok(Some(credential)) => {
                if let Some(origin) = credential.origin.as_deref() {
                    if http_origin(base_url).as_deref() != Some(origin) {
                        return None;
                    }
                }
                credential.value
            }
            Ok(None) => String::new(),
            Err(_) => {
                tracing::warn!("Failed to read backup LLM credential");
                return None;
            }
        }
    } else {
        String::new()
    };
    Some(LlmConfig {
        provider: provider.to_string(),
        base_url: base_url.to_string(),
        model: model.to_string(),
        api_key,
        ..LlmConfig::default()
    })
}

/// Once streaming has typed anything, replaying the request could type it twice.
pub(crate) fn usable_backup(
    backup: Option<&LlmConfig>,
    aborted: bool,
    typed_while_streaming: bool,
) -> Option<&LlmConfig> {
    if aborted || typed_while_streaming {
        return None;
    }
    backup
        .filter(|config| super::has_usable_provider_credentials(&config.provider, &config.api_key))
}

#[derive(Default)]
pub(crate) struct QuotaCooldowns {
    deadlines: HashMap<(String, String, String), Instant>,
}

impl QuotaCooldowns {
    fn key(config: &LlmConfig) -> (String, String, String) {
        (
            config.provider.clone(),
            config.base_url.clone(),
            config.model.clone(),
        )
    }

    pub(crate) fn contains(&mut self, config: &LlmConfig, now: Instant) -> bool {
        self.deadlines.retain(|_, deadline| *deadline > now);
        self.deadlines.contains_key(&Self::key(config))
    }

    pub(crate) fn record_quota(&mut self, config: &LlmConfig, now: Instant) {
        self.deadlines.retain(|_, deadline| *deadline > now);
        self.deadlines
            .insert(Self::key(config), now + PRIMARY_QUOTA_COOLDOWN);
    }
}

pub(crate) fn require_polished_text(
    response: PolishResponse,
    transcript: &str,
) -> Result<PolishResponse, AppError> {
    if super::cleanup::clean_polished_text(&response.polished_text, transcript).is_empty() {
        return Err(AppError::Config(
            "the model returned no polished text".to_string(),
        ));
    }
    Ok(response)
}

pub(crate) async fn finish_primary_attempt(
    primary_result: Result<PolishResponse, AppError>,
    backup: Option<&LlmConfig>,
    req: &PolishRequest,
    client: &reqwest::Client,
) -> Result<PolishResponse, AppError> {
    if let (Err(error), Some(backup)) = (&primary_result, backup) {
        return polish_with_backup(backup, req, client, BackupReason::PrimaryFailure(error)).await;
    }
    primary_result
}

pub(crate) enum BackupReason<'a> {
    MissingPrimaryCredentials,
    QuotaCooldown,
    PrimaryFailure(&'a AppError),
}

pub(crate) async fn polish_with_backup(
    backup: &LlmConfig,
    req: &PolishRequest,
    client: &reqwest::Client,
    reason: BackupReason<'_>,
) -> Result<PolishResponse, AppError> {
    match reason {
        BackupReason::MissingPrimaryCredentials => {
            tracing::info!("Polish fallback: primary has no usable key, using backup model")
        }
        BackupReason::QuotaCooldown => {
            tracing::info!("Polish fallback: primary cooling down after quota, using backup model")
        }
        BackupReason::PrimaryFailure(error) => tracing::info!(
            "Polish fallback: primary failed {}, using backup model",
            polish_error_summary(error)
        ),
    }
    let provider = super::create_provider(
        &backup.provider,
        Some(super::client_for(&backup.base_url, client)),
    );
    let result = provider
        .polish(backup, req, None)
        .await
        .and_then(|response| require_polished_text(response, &req.raw_text));
    if let Err(error) = &result {
        tracing::warn!(
            "Polish fallback: backup failed {}",
            polish_error_summary(error)
        );
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copied_backup_key_is_only_usable_at_its_original_origin() {
        struct Vault(Option<&'static str>);
        const FAKE_BACKUP_TOKEN: &str = "fake-backup-token";
        impl CredentialSecretReader for Vault {
            fn get_secret(&self, _: &str, _: &str) -> anyhow::Result<Option<String>> {
                Ok(Some(FAKE_BACKUP_TOKEN.into()))
            }

            fn get_stored_credential(
                &self,
                _: &str,
                _: &str,
            ) -> anyhow::Result<Option<crate::credentials::StoredCredential>> {
                Ok(Some(crate::credentials::StoredCredential {
                    value: FAKE_BACKUP_TOKEN.into(),
                    origin: self.0.map(str::to_owned),
                    updated_at: None,
                }))
            }
        }

        let mut config = AppConfig {
            llm_fallback_enabled: true,
            llm_fallback_provider: "openai".into(),
            llm_fallback_base_url: "https://EXAMPLE.test:443/v2".into(),
            llm_fallback_model: "backup".into(),
            ..Default::default()
        };
        let copied = Vault(Some("https://example.test"));
        assert!(resolve_backup_config(&config, &copied).is_some());
        for other in [
            "https://other.test/v2",
            "https://example.test:8443",
            "http://example.test",
        ] {
            config.llm_fallback_base_url = other.into();
            assert!(resolve_backup_config(&config, &copied).is_none());
            assert!(resolve_backup_config(&config, &Vault(None)).is_some());
        }
    }

    #[test]
    fn polish_failure_log_summary_excludes_the_response_body() {
        let error = AppError::Api {
            status: 429,
            body: "Quota reached. Resets in 3h47m35s. Private transcript".into(),
        };
        assert_eq!(
            polish_error_summary(&error),
            "Quota (HTTP 429, resets in 3h47m35s)"
        );
        let error = AppError::Network("Private request URL".into());
        assert_eq!(polish_error_summary(&error), "Connection");
        let error = AppError::LlmQuota("Resets in private-text".into());
        assert_eq!(polish_error_summary(&error), "Quota");
        let error = AppError::Api {
            status: 500,
            body: "Private model output".into(),
        };
        assert_eq!(polish_error_summary(&error), "Server (HTTP 500)");
    }

    #[test]
    fn a_generic_429_does_not_count_as_quota() {
        let error = AppError::Api {
            status: 429,
            body: r#"{"error":{"type":"rate_limit_exceeded"}}"#.into(),
        };
        assert_eq!(polish_failure_kind(&error), PolishFailureKind::RateLimited);
        assert_eq!(
            polish_failure_kind(&AppError::Api {
                status: 429,
                body: "Resets in 1m25s".into(),
            }),
            PolishFailureKind::Quota
        );
    }

    #[test]
    fn rejects_a_response_that_cleans_up_to_empty_markup() {
        let error = require_polished_text(
            PolishResponse {
                polished_text: "【】".into(),
            },
            "普通听写",
        )
        .unwrap_err();
        assert_eq!(polish_failure_kind(&error), PolishFailureKind::NoAnswer);
    }

    #[test]
    fn classifies_polish_failures() {
        use PolishFailureKind::*;
        let quota_message = r#"{"error":{"code":null,"message":"agy bridge: Antigravity quota reached: Individual quota reached. ... Resets in 3h47m35s."}}"#;
        let cases = [
            (AppError::LlmQuota("limit".into()), Quota),
            (
                AppError::Api {
                    status: 429,
                    body: quota_message.into(),
                },
                Quota,
            ),
            (
                AppError::Api {
                    status: 429,
                    body: String::new(),
                },
                RateLimited,
            ),
            (
                AppError::Api {
                    status: 400,
                    body: quota_message.into(),
                },
                Quota,
            ),
            (AppError::Timeout(Duration::from_secs(30)), Timeout),
            (
                AppError::Api {
                    status: 503,
                    body: "Service unavailable".into(),
                },
                Server,
            ),
            (AppError::Network("connection refused".into()), Connection),
            (
                AppError::Config("the model returned no polished text".into()),
                NoAnswer,
            ),
            (
                AppError::Config("reasoning (42 chars) and no polished text".into()),
                NoAnswer,
            ),
            (AppError::Auth("invalid key".into()), Other),
        ];
        for (error, expected) in cases {
            assert_eq!(polish_failure_kind(&error), expected, "{error}");
        }
    }

    #[test]
    fn rejects_a_success_response_with_only_whitespace() {
        let error = require_polished_text(
            PolishResponse {
                polished_text: " \n".into(),
            },
            "",
        )
        .unwrap_err();
        assert_eq!(polish_failure_kind(&error), PolishFailureKind::NoAnswer);
    }

    #[test]
    fn backup_requires_configuration_credentials_and_an_uninterrupted_run() {
        struct Vault(Option<&'static str>);
        impl CredentialSecretReader for Vault {
            fn get_secret(
                &self,
                namespace: &str,
                provider: &str,
            ) -> anyhow::Result<Option<String>> {
                assert_eq!(namespace, "llm-fallback");
                assert_eq!(provider, "openai");
                Ok(self.0.map(str::to_string))
            }
        }

        let vault = Vault(Some("test-backup-key"));
        let mut config = AppConfig::default();
        assert!(resolve_backup_config(&config, &vault).is_none());
        config.llm_fallback_enabled = true;
        assert!(resolve_backup_config(&config, &vault).is_none());
        config.llm_fallback_provider = "openai".into();
        config.llm_fallback_base_url = "http://localhost:1234/v1".into();
        assert!(resolve_backup_config(&config, &vault).is_none());
        config.llm_fallback_model = "backup".into();

        let without_key = resolve_backup_config(&config, &Vault(None));
        assert!(usable_backup(without_key.as_ref(), false, false).is_none());
        let backup = resolve_backup_config(&config, &vault);
        assert!(usable_backup(backup.as_ref(), false, false).is_some());
        assert!(usable_backup(backup.as_ref(), true, false).is_none());
        assert!(usable_backup(backup.as_ref(), false, true).is_none());

        config.llm_fallback_provider = "ollama".into();
        let keyless = resolve_backup_config(&config, &Vault(None));
        assert!(usable_backup(keyless.as_ref(), false, false).is_some());
        config.llm_fallback_provider = "cloud".into();
        assert!(resolve_backup_config(&config, &vault).is_none());
    }

    #[test]
    fn primary_quota_cooldown_lasts_fifteen_minutes_and_is_keyed_by_service_and_model() {
        let primary = LlmConfig::default();
        let mut cooldowns = QuotaCooldowns::default();
        let now = Instant::now();
        assert!(!cooldowns.contains(&primary, now));
        cooldowns.record_quota(&primary, now);
        assert!(cooldowns.contains(&primary, now + Duration::from_secs(899)));
        for other in [
            LlmConfig {
                provider: "another-provider".into(),
                ..primary.clone()
            },
            LlmConfig {
                base_url: "https://other.example".into(),
                ..primary.clone()
            },
            LlmConfig {
                model: "another-model".into(),
                ..primary.clone()
            },
        ] {
            assert!(!cooldowns.contains(&other, now + Duration::from_secs(899)));
        }
        assert!(!cooldowns.contains(&primary, now + Duration::from_secs(900)));
    }
}
