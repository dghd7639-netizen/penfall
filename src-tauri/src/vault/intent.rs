//! Short-utterance voice trigger matcher for the accounts & passwords vault.
//!
//! Designed to avoid false positives in everyday dictation:
//! 1. Exact short command phrases (built-in defaults + user-configured triggers)
//!    always open the vault picker.
//! 2. Targeted service phrases like "我的 GitHub 账号" or "填阿里云密码" ONLY trigger
//!    when the extracted service name matches at least one stored vault entry.

use serde::{Deserialize, Serialize};

use super::store::VaultEntrySummary;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VaultFieldKind {
    Username,
    Password,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VaultTriggerMatch {
    pub kind: VaultFieldKind,
    /// Optional service filter spoken by the user (e.g., "GitHub" in "我的 GitHub 账号").
    pub query: Option<String>,
}

pub const DEFAULT_ACCOUNT_TRIGGERS: &[&str] = &[
    "我的账号",
    "我的帐号",
    "填账号",
    "填帐号",
    "填入账号",
    "输入账号",
    "选择账号",
    "选账号",
    "my account",
    "fill account",
    "my username",
];

pub const DEFAULT_PASSWORD_TRIGGERS: &[&str] = &[
    "我的密码",
    "填密码",
    "填入密码",
    "输入密码",
    "选择密码",
    "选密码",
    "my password",
    "fill password",
];

const TARGET_PREFIXES: &[&str] = &["我的", "填入", "输入", "选择", "填", "选"];
const ACCOUNT_SUFFIXES: &[&str] = &["的账号", "的帐号", "账号", "帐号", "用户名"];
const PASSWORD_SUFFIXES: &[&str] = &["的密码", "密码"];

/// Normalizes a short transcript for trigger comparison: trims whitespace, strips
/// surrounding punctuation, collapses inner spaces, and lowercases ASCII.
pub fn normalize_trigger_phrase(input: &str) -> String {
    let trimmed = input.trim().trim_matches(|c: char| {
        c.is_whitespace()
            || matches!(
                c,
                '。' | '，'
                    | '！'
                    | '？'
                    | '、'
                    | '；'
                    | '：'
                    | '“'
                    | '”'
                    | '‘'
                    | '’'
                    | '.'
                    | ','
                    | '!'
                    | '?'
                    | ';'
                    | ':'
                    | '"'
                    | '\''
            )
    });
    let mut collapsed = String::with_capacity(trimmed.len());
    let mut prev_space = false;
    for ch in trimmed.chars() {
        if ch.is_whitespace() {
            if !prev_space {
                collapsed.push(' ');
                prev_space = true;
            }
        } else {
            for lower in ch.to_lowercase() {
                collapsed.push(lower);
            }
            prev_space = false;
        }
    }
    collapsed
}

/// Checks whether `entry` matches a spoken service query against its label,
/// comma-separated aliases, domain, or username.
pub fn entry_matches_query(entry: &VaultEntrySummary, normalized_query: &str) -> bool {
    if normalized_query.is_empty() {
        return false;
    }
    let compact_query = normalized_query.replace(' ', "");
    if compact_query.is_empty() {
        return false;
    }

    let candidate_matches = |candidate: &str| {
        let norm = normalize_trigger_phrase(candidate);
        if norm.is_empty() {
            return false;
        }
        let compact = norm.replace(' ', "");
        norm.contains(normalized_query)
            || compact.contains(&compact_query)
            || (compact.chars().count() >= 2 && compact_query.contains(&compact))
    };

    if candidate_matches(&entry.label) || candidate_matches(&entry.domain) {
        return true;
    }
    for alias in entry.aliases.split([',', '，', '、', ';', '；', '\n']) {
        if candidate_matches(alias) {
            return true;
        }
    }
    false
}

/// Attempts to match a finalized STT transcript as a vault account/password trigger.
pub fn match_vault_trigger(
    raw_text: &str,
    entries: &[VaultEntrySummary],
    custom_account_triggers: &[String],
    custom_password_triggers: &[String],
) -> Option<VaultTriggerMatch> {
    let normalized = normalize_trigger_phrase(raw_text);
    if normalized.is_empty() || normalized.chars().count() > 28 {
        return None;
    }

    let compact = normalized.replace(' ', "");

    // 1. Exact built-in or user-defined trigger phrases.
    for phrase in DEFAULT_ACCOUNT_TRIGGERS
        .iter()
        .copied()
        .chain(custom_account_triggers.iter().map(String::as_str))
    {
        let p = normalize_trigger_phrase(phrase);
        if !p.is_empty() && (normalized == p || compact == p.replace(' ', "")) {
            return Some(VaultTriggerMatch {
                kind: VaultFieldKind::Username,
                query: None,
            });
        }
    }

    for phrase in DEFAULT_PASSWORD_TRIGGERS
        .iter()
        .copied()
        .chain(custom_password_triggers.iter().map(String::as_str))
    {
        let p = normalize_trigger_phrase(phrase);
        if !p.is_empty() && (normalized == p || compact == p.replace(' ', "")) {
            return Some(VaultTriggerMatch {
                kind: VaultFieldKind::Password,
                query: None,
            });
        }
    }

    // 2. Targeted service phrases like "我的 GitHub 账号" or "填阿里云密码".
    // Only triggers when the extracted service name matches at least one stored entry,
    // preventing false triggers on normal sentences containing "账号" or "密码".
    if let Some((kind, query)) = extract_targeted_query(&normalized) {
        if entries
            .iter()
            .any(|entry| entry_matches_query(entry, &query))
        {
            return Some(VaultTriggerMatch {
                kind,
                query: Some(query),
            });
        }
    }

    None
}

fn extract_targeted_query(normalized: &str) -> Option<(VaultFieldKind, String)> {
    let (kind, rest) = strip_suffix_kind(normalized)?;
    let mut query = rest.trim();
    for prefix in TARGET_PREFIXES {
        if let Some(stripped) = query.strip_prefix(prefix) {
            query = stripped.trim();
            break;
        }
    }
    let query = query.trim_end_matches('的').trim();
    let char_count = query.chars().count();
    if char_count == 0 || char_count > 16 {
        return None;
    }
    Some((kind, query.to_string()))
}

fn strip_suffix_kind(normalized: &str) -> Option<(VaultFieldKind, &str)> {
    for suffix in ACCOUNT_SUFFIXES {
        if let Some(rest) = normalized.strip_suffix(suffix) {
            return Some((VaultFieldKind::Username, rest));
        }
    }
    for suffix in PASSWORD_SUFFIXES {
        if let Some(rest) = normalized.strip_suffix(suffix) {
            return Some((VaultFieldKind::Password, rest));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_entries() -> Vec<VaultEntrySummary> {
        vec![
            VaultEntrySummary {
                id: 1,
                label: "GitHub 个人".to_string(),
                username: "hanbala@example.com".to_string(),
                has_password: true,
                domain: "github.com".to_string(),
                aliases: "盖特, git".to_string(),
                pinned: false,
                last_used_at: None,
                updated_at: "2026-12-14 00:00:00".to_string(),
            },
            VaultEntrySummary {
                id: 2,
                label: "阿里云主账号".to_string(),
                username: "admin@aliyun.example".to_string(),
                has_password: true,
                domain: "aliyun.com".to_string(),
                aliases: "阿里云, dashscope".to_string(),
                pinned: true,
                last_used_at: None,
                updated_at: "2026-12-14 00:00:00".to_string(),
            },
        ]
    }

    #[test]
    fn exact_default_triggers_match_with_punctuation() {
        let entries = sample_entries();
        assert_eq!(
            match_vault_trigger("我的账号。", &entries, &[], &[]),
            Some(VaultTriggerMatch {
                kind: VaultFieldKind::Username,
                query: None,
            })
        );
        assert_eq!(
            match_vault_trigger("填密码！", &entries, &[], &[]),
            Some(VaultTriggerMatch {
                kind: VaultFieldKind::Password,
                query: None,
            })
        );
    }

    #[test]
    fn custom_triggers_work_for_both_account_and_password() {
        let entries = sample_entries();
        let custom_acc = vec!["来个邮箱".to_string()];
        let custom_pw = vec!["芝麻开门".to_string()];
        assert_eq!(
            match_vault_trigger("来个邮箱。", &entries, &custom_acc, &custom_pw),
            Some(VaultTriggerMatch {
                kind: VaultFieldKind::Username,
                query: None,
            })
        );
        assert_eq!(
            match_vault_trigger("芝麻开门！", &entries, &custom_acc, &custom_pw),
            Some(VaultTriggerMatch {
                kind: VaultFieldKind::Password,
                query: None,
            })
        );
    }

    #[test]
    fn targeted_service_phrases_match_only_known_entries() {
        let entries = sample_entries();
        assert_eq!(
            match_vault_trigger("我的 GitHub 账号。", &entries, &[], &[]),
            Some(VaultTriggerMatch {
                kind: VaultFieldKind::Username,
                query: Some("github".to_string()),
            })
        );
        assert_eq!(
            match_vault_trigger("填阿里云密码", &entries, &[], &[]),
            Some(VaultTriggerMatch {
                kind: VaultFieldKind::Password,
                query: Some("阿里云".to_string()),
            })
        );
        assert_eq!(
            match_vault_trigger("盖特密码", &entries, &[], &[]),
            Some(VaultTriggerMatch {
                kind: VaultFieldKind::Password,
                query: Some("盖特".to_string()),
            })
        );
    }

    #[test]
    fn everyday_sentences_mentioning_account_or_password_do_not_false_trigger() {
        let entries = sample_entries();
        for text in [
            "你把测试账号发我一下",
            "我忘记密码了",
            "帮我改一下这个密码",
            "账号",
            "密码",
            "这个测试账号",
            "别人家的密码",
            "请问你的微信账号是多少",
        ] {
            assert_eq!(
                match_vault_trigger(text, &entries, &[], &[]),
                None,
                "should not trigger on: {text}"
            );
        }
    }
}
