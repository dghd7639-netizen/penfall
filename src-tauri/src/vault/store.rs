//! Local SQLite persistence for vault account/password entries.
//!
//! Metadata (label, username, domain, aliases, pinned, timestamps) lives in SQLite,
//! while password values are encrypted at rest via AES-256-GCM using the Keychain
//! master key. `VaultEntrySummary` intentionally omits passwords so secrets never
//! leak into list payloads or the floating picker WebView.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use anyhow::{anyhow, bail, Result};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use super::crypto::{decrypt_secret, encrypt_secret, KeychainMasterKeyProvider, MasterKeyProvider};
use super::intent::{entry_matches_query, normalize_trigger_phrase, VaultFieldKind};

const MAX_LABEL_CHARS: usize = 80;
const MAX_USERNAME_CHARS: usize = 256;
const MAX_PASSWORD_CHARS: usize = 512;
const MAX_DOMAIN_CHARS: usize = 160;
const MAX_ALIASES_CHARS: usize = 200;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct VaultEntrySummary {
    pub id: i64,
    pub label: String,
    pub username: String,
    pub has_password: bool,
    pub domain: String,
    pub aliases: String,
    pub pinned: bool,
    pub last_used_at: Option<String>,
    pub updated_at: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct CreateVaultEntryInput {
    pub label: String,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub password: Option<String>,
    #[serde(default)]
    pub domain: String,
    #[serde(default)]
    pub aliases: String,
    #[serde(default)]
    pub pinned: bool,
}

#[derive(Clone, Debug, Deserialize)]
pub struct UpdateVaultEntryInput {
    pub id: i64,
    pub label: String,
    #[serde(default)]
    pub username: String,
    /// `None` keeps the existing encrypted password untouched;
    /// `Some("")` clears it; `Some(non_empty)` replaces it with a freshly encrypted value.
    #[serde(default)]
    pub password: Option<String>,
    #[serde(default)]
    pub domain: String,
    #[serde(default)]
    pub aliases: String,
    #[serde(default)]
    pub pinned: bool,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum VaultMatchReason {
    Query,
    RecentAccount,
    CurrentApp,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct VaultPickerItem {
    pub id: i64,
    pub label: String,
    pub username: String,
    pub has_password: bool,
    pub domain: String,
    pub pinned: bool,
    pub match_reason: Option<VaultMatchReason>,
}

/// Active app/site hints collected when dictation started, used to annotate matching
/// accounts/passwords with a badge in the floating picker without changing entry order.
#[derive(Clone, Debug, Default)]
pub struct ActiveContextHints {
    pub app_label: String,
    pub native_identity: String,
    pub candidate_value: String,
}

pub struct VaultStore {
    conn: Mutex<Connection>,
    key_provider: Arc<dyn MasterKeyProvider>,
}

impl VaultStore {
    pub fn new(db_path: PathBuf) -> Result<Self> {
        Self::with_key_provider(db_path, Arc::new(KeychainMasterKeyProvider))
    }

    pub fn with_key_provider(
        db_path: PathBuf,
        key_provider: Arc<dyn MasterKeyProvider>,
    ) -> Result<Self> {
        let conn = Connection::open(&db_path)?;
        conn.execute_batch("PRAGMA journal_mode=WAL;")?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS vault_entries (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                label TEXT NOT NULL,
                username TEXT NOT NULL DEFAULT '',
                password_enc TEXT,
                domain TEXT NOT NULL DEFAULT '',
                aliases TEXT NOT NULL DEFAULT '',
                pinned INTEGER NOT NULL DEFAULT 0,
                last_used_at TEXT,
                created_at TEXT NOT NULL DEFAULT (datetime('now')),
                updated_at TEXT NOT NULL DEFAULT (datetime('now'))
            );",
        )?;
        Ok(Self {
            conn: Mutex::new(conn),
            key_provider,
        })
    }

    pub fn list_summaries(&self) -> Result<Vec<VaultEntrySummary>> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let mut stmt = conn.prepare(
            "SELECT id, label, username, password_enc IS NOT NULL AND password_enc != '',
                    domain, aliases, pinned, last_used_at, updated_at
             FROM vault_entries
             ORDER BY pinned DESC, id ASC",
        )?;
        let rows = stmt.query_map([], map_summary_row)?;
        let mut items = Vec::new();
        for row in rows {
            items.push(row?);
        }
        Ok(items)
    }

    pub fn create_entry(&self, input: CreateVaultEntryInput) -> Result<VaultEntrySummary> {
        let label = sanitize_required(&input.label, MAX_LABEL_CHARS, "vault_label_required")?;
        let username = sanitize_optional(&input.username, MAX_USERNAME_CHARS, "vault_username")?;
        let domain = sanitize_domain(&input.domain)?;
        let aliases = sanitize_optional(&input.aliases, MAX_ALIASES_CHARS, "vault_aliases")?;
        let password_plain = sanitize_password(input.password)?;

        if username.is_empty() && password_plain.is_none() {
            bail!("vault_entry_empty");
        }

        // Fetch/create the Keychain master key before taking the SQLite lock if we need it.
        let master_key = match &password_plain {
            Some(_) => Some(self.key_provider.get_or_create_key()?),
            None => None,
        };

        let mut conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let tx = conn.transaction()?;
        tx.execute(
            "INSERT INTO vault_entries (label, username, password_enc, domain, aliases, pinned)
             VALUES (?1, ?2, NULL, ?3, ?4, ?5)",
            rusqlite::params![label, username, domain, aliases, i64::from(input.pinned)],
        )?;
        let id = tx.last_insert_rowid();

        if let (Some(plain), Some(key)) = (password_plain.as_deref(), master_key.as_ref()) {
            let encrypted = encrypt_secret(key, id, plain)?;
            tx.execute(
                "UPDATE vault_entries SET password_enc = ?2 WHERE id = ?1",
                rusqlite::params![id, encrypted],
            )?;
        }

        let summary = fetch_summary_tx(&tx, id)?;
        tx.commit()?;
        Ok(summary)
    }

    pub fn update_entry(&self, input: UpdateVaultEntryInput) -> Result<VaultEntrySummary> {
        let label = sanitize_required(&input.label, MAX_LABEL_CHARS, "vault_label_required")?;
        let username = sanitize_optional(&input.username, MAX_USERNAME_CHARS, "vault_username")?;
        let domain = sanitize_domain(&input.domain)?;
        let aliases = sanitize_optional(&input.aliases, MAX_ALIASES_CHARS, "vault_aliases")?;

        let password_update = match input.password {
            None => PasswordUpdate::Keep,
            Some(ref raw) if raw.is_empty() => PasswordUpdate::Clear,
            Some(raw) => {
                if raw.chars().count() > MAX_PASSWORD_CHARS {
                    bail!("vault_password_too_long");
                }
                let key = self.key_provider.get_or_create_key()?;
                let encrypted = encrypt_secret(&key, input.id, &raw)?;
                PasswordUpdate::Replace(encrypted)
            }
        };

        let mut conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let tx = conn.transaction()?;
        let existing_has_password: bool = tx
            .query_row(
                "SELECT password_enc IS NOT NULL AND password_enc != '' FROM vault_entries WHERE id = ?1",
                rusqlite::params![input.id],
                |row| row.get(0),
            )
            .map_err(|_| anyhow!("vault_entry_not_found"))?;

        let will_have_password = match &password_update {
            PasswordUpdate::Keep => existing_has_password,
            PasswordUpdate::Clear => false,
            PasswordUpdate::Replace(_) => true,
        };
        if username.is_empty() && !will_have_password {
            bail!("vault_entry_empty");
        }

        match password_update {
            PasswordUpdate::Keep => {
                tx.execute(
                    "UPDATE vault_entries
                     SET label = ?2, username = ?3, domain = ?4, aliases = ?5,
                         pinned = ?6, updated_at = datetime('now')
                     WHERE id = ?1",
                    rusqlite::params![
                        input.id,
                        label,
                        username,
                        domain,
                        aliases,
                        i64::from(input.pinned)
                    ],
                )?;
            }
            PasswordUpdate::Clear => {
                tx.execute(
                    "UPDATE vault_entries
                     SET label = ?2, username = ?3, password_enc = NULL, domain = ?4,
                         aliases = ?5, pinned = ?6, updated_at = datetime('now')
                     WHERE id = ?1",
                    rusqlite::params![
                        input.id,
                        label,
                        username,
                        domain,
                        aliases,
                        i64::from(input.pinned)
                    ],
                )?;
            }
            PasswordUpdate::Replace(encrypted) => {
                tx.execute(
                    "UPDATE vault_entries
                     SET label = ?2, username = ?3, password_enc = ?4, domain = ?5,
                         aliases = ?6, pinned = ?7, updated_at = datetime('now')
                     WHERE id = ?1",
                    rusqlite::params![
                        input.id,
                        label,
                        username,
                        encrypted,
                        domain,
                        aliases,
                        i64::from(input.pinned)
                    ],
                )?;
            }
        }

        let summary = fetch_summary_tx(&tx, input.id)?;
        tx.commit()?;
        Ok(summary)
    }

    pub fn delete_entry(&self, id: i64) -> Result<()> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        conn.execute(
            "DELETE FROM vault_entries WHERE id = ?1",
            rusqlite::params![id],
        )?;
        Ok(())
    }

    /// Reads the username or decrypts the password for `id` on demand.
    pub fn read_field_value(&self, id: i64, kind: VaultFieldKind) -> Result<Option<String>> {
        let (username, password_enc): (String, Option<String>) = {
            let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
            conn.query_row(
                "SELECT username, password_enc FROM vault_entries WHERE id = ?1",
                rusqlite::params![id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .map_err(|_| anyhow!("vault_entry_not_found"))?
        };

        match kind {
            VaultFieldKind::Username => Ok((!username.is_empty()).then_some(username)),
            VaultFieldKind::Password => {
                let Some(enc) = password_enc.filter(|s| !s.is_empty()) else {
                    return Ok(None);
                };
                let key = self.key_provider.get_or_create_key()?;
                let plain = decrypt_secret(&key, id, &enc)?;
                Ok(Some(plain))
            }
        }
    }

    pub fn touch_last_used(&self, id: i64) -> Result<()> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        conn.execute(
            "UPDATE vault_entries SET last_used_at = datetime('now') WHERE id = ?1",
            rusqlite::params![id],
        )?;
        Ok(())
    }
}

enum PasswordUpdate {
    Keep,
    Clear,
    Replace(String),
}

fn map_summary_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<VaultEntrySummary> {
    Ok(VaultEntrySummary {
        id: row.get(0)?,
        label: row.get(1)?,
        username: row.get(2)?,
        has_password: row.get(3)?,
        domain: row.get(4)?,
        aliases: row.get(5)?,
        pinned: row.get::<_, i64>(6)? != 0,
        last_used_at: row.get(7)?,
        updated_at: row.get(8)?,
    })
}

fn fetch_summary_tx(tx: &rusqlite::Transaction<'_>, id: i64) -> Result<VaultEntrySummary> {
    tx.query_row(
        "SELECT id, label, username, password_enc IS NOT NULL AND password_enc != '',
                domain, aliases, pinned, last_used_at, updated_at
         FROM vault_entries WHERE id = ?1",
        rusqlite::params![id],
        map_summary_row,
    )
    .map_err(|_| anyhow!("vault_entry_not_found"))
}

fn sanitize_required(raw: &str, max_chars: usize, err_code: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        bail!("{err_code}");
    }
    if trimmed.chars().count() > max_chars {
        bail!("{err_code}_too_long");
    }
    Ok(trimmed.to_string())
}

fn sanitize_optional(raw: &str, max_chars: usize, field: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.chars().count() > max_chars {
        bail!("{field}_too_long");
    }
    Ok(trimmed.to_string())
}

fn sanitize_domain(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    // Accept full URLs pasted by the user and normalize down to host when parseable.
    let normalized = if trimmed.contains("://") {
        url::Url::parse(trimmed)
            .ok()
            .and_then(|u| u.host_str().map(str::to_string))
            .unwrap_or_else(|| trimmed.to_string())
    } else {
        trimmed
            .trim_start_matches("www.")
            .trim_end_matches('/')
            .to_string()
    };
    if normalized.chars().count() > MAX_DOMAIN_CHARS {
        bail!("vault_domain_too_long");
    }
    Ok(normalized)
}

fn sanitize_password(password: Option<String>) -> Result<Option<String>> {
    match password {
        None => Ok(None),
        Some(raw) if raw.is_empty() => Ok(None),
        Some(raw) => {
            if raw.chars().count() > MAX_PASSWORD_CHARS {
                bail!("vault_password_too_long");
            }
            Ok(Some(raw))
        }
    }
}

fn entry_matches_context(entry: &VaultEntrySummary, ctx: &ActiveContextHints) -> bool {
    let domain = normalize_trigger_phrase(&entry.domain);
    if domain.is_empty() {
        return false;
    }
    let clean_domain = domain.trim_start_matches("www.");
    for signal in [&ctx.candidate_value, &ctx.native_identity, &ctx.app_label] {
        let norm = normalize_trigger_phrase(signal);
        if norm.is_empty() {
            continue;
        }
        let clean_sig = norm.trim_start_matches("www.");
        if clean_sig == clean_domain
            || clean_sig.ends_with(&format!(".{clean_domain}"))
            || clean_sig.contains(clean_domain)
            || (clean_sig.chars().count() >= 3 && clean_domain.contains(clean_sig))
        {
            return true;
        }
    }
    false
}

/// Filters vault entries for the floating picker while keeping a completely fixed order
/// (`pinned DESC, id ASC`). Context, spoken query, and recently filled account are still
/// attached as `match_reason` badges in place without reordering items.
pub fn rank_entries_for_picker(
    entries: &[VaultEntrySummary],
    kind: VaultFieldKind,
    query: Option<&str>,
    ctx: &ActiveContextHints,
    recent_account_entry_id: Option<i64>,
) -> Vec<VaultPickerItem> {
    let normalized_query = query
        .map(normalize_trigger_phrase)
        .filter(|q| !q.is_empty());

    let mut items: Vec<VaultPickerItem> = entries
        .iter()
        .filter(|entry| match kind {
            VaultFieldKind::Username => !entry.username.is_empty(),
            VaultFieldKind::Password => entry.has_password,
        })
        .map(|entry| {
            let query_hit = normalized_query
                .as_deref()
                .is_some_and(|q| entry_matches_query(entry, q));
            let recent_hit =
                kind == VaultFieldKind::Password && recent_account_entry_id == Some(entry.id);
            let ctx_hit = entry_matches_context(entry, ctx);

            let match_reason = if query_hit {
                Some(VaultMatchReason::Query)
            } else if recent_hit {
                Some(VaultMatchReason::RecentAccount)
            } else if ctx_hit {
                Some(VaultMatchReason::CurrentApp)
            } else {
                None
            };

            VaultPickerItem {
                id: entry.id,
                label: entry.label.clone(),
                username: entry.username.clone(),
                has_password: entry.has_password,
                domain: entry.domain.clone(),
                pinned: entry.pinned,
                match_reason,
            }
        })
        .collect();

    items.sort_by(|a, b| b.pinned.cmp(&a.pinned).then_with(|| a.id.cmp(&b.id)));
    items
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FixedKeyProvider([u8; 32]);
    impl MasterKeyProvider for FixedKeyProvider {
        fn get_or_create_key(&self) -> Result<[u8; 32]> {
            Ok(self.0)
        }
    }

    fn temp_store() -> (VaultStore, PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "penfall-vault-test-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("vault.db");
        let store =
            VaultStore::with_key_provider(db.clone(), Arc::new(FixedKeyProvider([0x7Au8; 32])))
                .unwrap();
        (store, dir)
    }

    #[test]
    fn crud_encrypts_password_preserves_on_none_and_never_exposes_plaintext_in_summary() {
        let (store, dir) = temp_store();
        let created = store
            .create_entry(CreateVaultEntryInput {
                label: "GitHub 个人".to_string(),
                username: "me@example.com".to_string(),
                password: Some("SuperSecret!123".to_string()),
                domain: "https://github.com/login".to_string(),
                aliases: "git, 盖特".to_string(),
                pinned: true,
            })
            .unwrap();

        assert_eq!(created.domain, "github.com");
        assert!(created.has_password);
        assert_eq!(
            store
                .read_field_value(created.id, VaultFieldKind::Password)
                .unwrap()
                .as_deref(),
            Some("SuperSecret!123")
        );

        // Raw DB column must NOT contain plaintext password.
        let raw_enc: String = store
            .conn
            .lock()
            .unwrap()
            .query_row(
                "SELECT password_enc FROM vault_entries WHERE id = ?1",
                rusqlite::params![created.id],
                |row| row.get(0),
            )
            .unwrap();
        assert!(raw_enc.starts_with("v1:"));
        assert!(!raw_enc.contains("SuperSecret"));

        // Editing metadata with password: None keeps the existing password intact.
        let updated = store
            .update_entry(UpdateVaultEntryInput {
                id: created.id,
                label: "GitHub 主号".to_string(),
                username: "me@example.com".to_string(),
                password: None,
                domain: "github.com".to_string(),
                aliases: "git".to_string(),
                pinned: false,
            })
            .unwrap();
        assert!(updated.has_password);
        assert_eq!(
            store
                .read_field_value(created.id, VaultFieldKind::Password)
                .unwrap()
                .as_deref(),
            Some("SuperSecret!123")
        );

        // Clearing password via Some("") removes it while keeping username.
        let cleared = store
            .update_entry(UpdateVaultEntryInput {
                id: created.id,
                label: "GitHub 主号".to_string(),
                username: "me@example.com".to_string(),
                password: Some(String::new()),
                domain: "github.com".to_string(),
                aliases: "git".to_string(),
                pinned: false,
            })
            .unwrap();
        assert!(!cleared.has_password);
        assert_eq!(
            store
                .read_field_value(created.id, VaultFieldKind::Password)
                .unwrap(),
            None
        );

        store.delete_entry(created.id).unwrap();
        assert!(store.list_summaries().unwrap().is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn list_summaries_keeps_fixed_order_after_use_and_edit() {
        let (store, dir) = temp_store();
        let primary = store
            .create_entry(CreateVaultEntryInput {
                label: "主账号".to_string(),
                username: "main@example.com".to_string(),
                password: Some("pw-main".to_string()),
                domain: String::new(),
                aliases: String::new(),
                pinned: false,
            })
            .unwrap();
        let secondary = store
            .create_entry(CreateVaultEntryInput {
                label: "副账号".to_string(),
                username: "alt@example.com".to_string(),
                password: Some("pw-alt".to_string()),
                domain: String::new(),
                aliases: String::new(),
                pinned: false,
            })
            .unwrap();
        let pinned = store
            .create_entry(CreateVaultEntryInput {
                label: "置顶账号".to_string(),
                username: "pin@example.com".to_string(),
                password: Some("pw-pin".to_string()),
                domain: String::new(),
                aliases: String::new(),
                pinned: true,
            })
            .unwrap();

        // Using or editing the second entry must NOT reorder the list.
        store.touch_last_used(secondary.id).unwrap();
        store
            .update_entry(UpdateVaultEntryInput {
                id: secondary.id,
                label: "副账号（已更新）".to_string(),
                username: "alt@example.com".to_string(),
                password: None,
                domain: String::new(),
                aliases: String::new(),
                pinned: false,
            })
            .unwrap();

        let ids: Vec<i64> = store
            .list_summaries()
            .unwrap()
            .into_iter()
            .map(|e| e.id)
            .collect();
        assert_eq!(ids, vec![pinned.id, primary.id, secondary.id]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn picker_keeps_fixed_order_while_attaching_match_badges() {
        let entries = vec![
            VaultEntrySummary {
                id: 1,
                label: "普通邮箱".to_string(),
                username: "a@a.com".to_string(),
                has_password: true,
                domain: "mail.example.com".to_string(),
                aliases: String::new(),
                pinned: true,
                last_used_at: None,
                updated_at: "2026-12-14 00:00:01".to_string(),
            },
            VaultEntrySummary {
                id: 2,
                label: "GitHub 个人".to_string(),
                username: "gh@example.com".to_string(),
                has_password: true,
                domain: "github.com".to_string(),
                aliases: String::new(),
                pinned: false,
                last_used_at: Some("2026-12-14 01:00:00".to_string()),
                updated_at: "2026-12-14 00:00:02".to_string(),
            },
            VaultEntrySummary {
                id: 3,
                label: "阿里云".to_string(),
                username: "ali@example.com".to_string(),
                has_password: true,
                domain: "aliyun.com".to_string(),
                aliases: String::new(),
                pinned: false,
                last_used_at: Some("2026-12-15 12:00:00".to_string()),
                updated_at: "2026-12-15 12:00:00".to_string(),
            },
            VaultEntrySummary {
                id: 4,
                label: "仅账号条目".to_string(),
                username: "only-user".to_string(),
                has_password: false,
                domain: String::new(),
                aliases: String::new(),
                pinned: false,
                last_used_at: None,
                updated_at: "2026-12-14 00:00:04".to_string(),
            },
        ];

        let ctx = ActiveContextHints {
            app_label: "Chrome".to_string(),
            native_identity: "com.google.Chrome".to_string(),
            candidate_value: "github.com".to_string(),
        };

        // Password mode omits entries without a password and keeps fixed order [1, 2, 3]
        // even when entry 3 was recently filled and entry 2 matches the current site.
        let ranked_pw =
            rank_entries_for_picker(&entries, VaultFieldKind::Password, None, &ctx, Some(3));
        assert_eq!(
            ranked_pw.iter().map(|i| i.id).collect::<Vec<_>>(),
            vec![1, 2, 3]
        );
        assert_eq!(ranked_pw[0].match_reason, None);
        assert_eq!(
            ranked_pw[1].match_reason,
            Some(VaultMatchReason::CurrentApp)
        );
        assert_eq!(
            ranked_pw[2].match_reason,
            Some(VaultMatchReason::RecentAccount)
        );

        // Spoken query marks the matching row without moving it out of its fixed position.
        let ranked_q = rank_entries_for_picker(
            &entries,
            VaultFieldKind::Username,
            Some("阿里云"),
            &ctx,
            None,
        );
        assert_eq!(
            ranked_q.iter().map(|i| i.id).collect::<Vec<_>>(),
            vec![1, 2, 3, 4]
        );
        assert_eq!(ranked_q[1].match_reason, Some(VaultMatchReason::CurrentApp));
        assert_eq!(ranked_q[2].match_reason, Some(VaultMatchReason::Query));
    }
}
