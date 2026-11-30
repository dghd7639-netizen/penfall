use std::collections::HashMap;
use std::time::{Duration, Instant};

use super::{LlmConfig, PolishRequest, PolishResponse};
use crate::credentials::{resolve_config_secret, CredentialSecretReader};
use crate::error::AppError;
use crate::storage::AppConfig;

const PRIMARY_QUOTA_COOLDOWN: Duration = Duration::from_secs(15 * 60);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PolishFailureKind {
    Quota,
    Timeout,
    Server,
    Connection,
    NoAnswer,
    Other,
}

pub(crate) fn polish_failure_kind(error: &AppError) -> PolishFailureKind {
    use PolishFailureKind::*;

    let message = match error {
        AppError::LlmQuota(_) | AppError::Quota(_) | AppError::Api { status: 429, .. } => {
            return Quota;
        }
        AppError::Timeout(_) | AppError::Api { status: 408, .. } => return Timeout,
        AppError::Api { body, .. } => body,
        AppError::Config(message) | AppError::Network(message) => message,
        _ => return Other,
    }
    .to_ascii_lowercase();

    if ["quota reached", "quota exceeded", "insufficient_quota"]
        .iter()
        .any(|phrase| message.contains(phrase))
        || (message.contains("quota") && message.contains("resets in"))
    {
        return Quota;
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
        match resolve_config_secret("", "llm-fallback", provider, vault) {
            Ok(secret) => secret,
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

pub(crate) fn require_polished_text(response: PolishResponse) -> Result<PolishResponse, AppError> {
    if response.polished_text.trim().is_empty() {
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
        return polish_with_backup(backup, req, client, Some(error)).await;
    }
    primary_result
}

pub(crate) async fn polish_with_backup(
    backup: &LlmConfig,
    req: &PolishRequest,
    client: &reqwest::Client,
    primary_failure: Option<&AppError>,
) -> Result<PolishResponse, AppError> {
    if let Some(error) = primary_failure {
        let kind = polish_failure_kind(error);
        tracing::info!("Polish fallback: primary failed ({kind:?}): {error}, using backup model");
    } else {
        tracing::info!("Polish fallback: primary cooling down after quota, using backup model");
    }
    let provider = super::create_provider(
        &backup.provider,
        Some(super::client_for(&backup.base_url, client)),
    );
    let result = provider
        .polish(backup, req, None)
        .await
        .and_then(require_polished_text);
    if let Err(error) = &result {
        let kind = polish_failure_kind(error);
        tracing::warn!("Polish fallback: backup failed ({kind:?}): {error}");
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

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
                Quota,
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
        let error = require_polished_text(PolishResponse {
            polished_text: " \n".into(),
        })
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
