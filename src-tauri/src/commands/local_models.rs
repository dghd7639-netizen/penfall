use crate::local_models::LocalModelState;

#[cfg(target_os = "macos")]
use crate::{local_models::LocalModelManager, storage::ConfigManager};

#[cfg(target_os = "macos")]
#[tauri::command]
pub async fn get_local_model_status(
    manager: tauri::State<'_, LocalModelManager>,
) -> Result<LocalModelState, String> {
    Ok(manager.status())
}

#[cfg(target_os = "macos")]
#[tauri::command]
pub async fn start_local_model_download(
    manager: tauri::State<'_, LocalModelManager>,
    client: tauri::State<'_, reqwest::Client>,
    config: tauri::State<'_, ConfigManager>,
) -> Result<LocalModelState, String> {
    let mirror = config
        .load()
        .await
        .map_err(|_| "Could not load local model configuration")?
        .stt_local_model_mirror;
    manager.start(client.inner().clone(), mirror).await
}

#[cfg(target_os = "macos")]
#[tauri::command]
pub async fn cancel_local_model_download(
    manager: tauri::State<'_, LocalModelManager>,
) -> Result<LocalModelState, String> {
    Ok(manager.cancel())
}

#[cfg(target_os = "macos")]
#[tauri::command]
pub async fn delete_local_model(
    manager: tauri::State<'_, LocalModelManager>,
) -> Result<LocalModelState, String> {
    manager.delete().await
}

#[cfg(not(target_os = "macos"))]
#[tauri::command]
pub async fn get_local_model_status() -> Result<LocalModelState, String> {
    Err("Local recognition is macOS-only".into())
}

#[cfg(not(target_os = "macos"))]
#[tauri::command]
pub async fn start_local_model_download() -> Result<LocalModelState, String> {
    Err("Local recognition is macOS-only".into())
}

#[cfg(not(target_os = "macos"))]
#[tauri::command]
pub async fn cancel_local_model_download() -> Result<LocalModelState, String> {
    Err("Local recognition is macOS-only".into())
}

#[cfg(not(target_os = "macos"))]
#[tauri::command]
pub async fn delete_local_model() -> Result<LocalModelState, String> {
    Err("Local recognition is macOS-only".into())
}
