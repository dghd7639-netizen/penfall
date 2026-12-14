use tauri::{AppHandle, State};

use crate::app_detector::ContextDetectorHandle;
use crate::storage::ConfigManager;
use crate::vault::auth::VaultPasswordAuthPolicy;
use crate::vault::intent::VaultFieldKind;
use crate::vault::store::{
    CreateVaultEntryInput, UpdateVaultEntryInput, VaultEntrySummary, VaultStore,
};
use crate::vault::{FillVaultEntryInput, VaultPickerState};

#[tauri::command]
pub async fn list_vault_entries(
    store: State<'_, VaultStore>,
) -> Result<Vec<VaultEntrySummary>, String> {
    store.list_summaries().map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn create_vault_entry(
    input: CreateVaultEntryInput,
    store: State<'_, VaultStore>,
) -> Result<VaultEntrySummary, String> {
    store.create_entry(input).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn update_vault_entry(
    input: UpdateVaultEntryInput,
    store: State<'_, VaultStore>,
) -> Result<VaultEntrySummary, String> {
    store.update_entry(input).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn delete_vault_entry(id: i64, store: State<'_, VaultStore>) -> Result<(), String> {
    store.delete_entry(id).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn reveal_vault_password(
    id: i64,
    store: State<'_, VaultStore>,
    config_manager: State<'_, ConfigManager>,
    picker_state: State<'_, VaultPickerState>,
) -> Result<Option<String>, String> {
    let config = config_manager.load().await.unwrap_or_default();
    let policy = VaultPasswordAuthPolicy::from_id(&config.vault_password_auth)
        .unwrap_or(VaultPasswordAuthPolicy::None);
    let gate = picker_state.auth_gate();
    tokio::task::spawn_blocking(move || gate.verify(policy, "验证身份以查看 Penfall 中保存的密码"))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())?;

    store
        .read_field_value(id, VaultFieldKind::Password)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn fill_vault_entry(
    input: FillVaultEntryInput,
    app: AppHandle,
    store: State<'_, VaultStore>,
    config_manager: State<'_, ConfigManager>,
    context_detector: State<'_, ContextDetectorHandle>,
    picker_state: State<'_, VaultPickerState>,
) -> Result<(), String> {
    let config = config_manager.load().await.unwrap_or_default();
    picker_state
        .fill_entry(&app, &store, &context_detector, &config, input)
        .await
}

#[tauri::command]
pub async fn vault_type_raw_text(
    session_id: u64,
    app: AppHandle,
    context_detector: State<'_, ContextDetectorHandle>,
    picker_state: State<'_, VaultPickerState>,
) -> Result<(), String> {
    picker_state
        .type_raw_text(&app, &context_detector, session_id)
        .await
}

#[tauri::command]
pub async fn dismiss_vault_picker(
    session_id: Option<u64>,
    app: AppHandle,
    picker_state: State<'_, VaultPickerState>,
) -> Result<(), String> {
    picker_state.dismiss(&app, session_id);
    Ok(())
}
