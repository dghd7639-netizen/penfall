use crate::local_models::LocalModelState;

#[cfg(target_os = "macos")]
use crate::{local_models::LocalModels, storage::ConfigManager};

#[cfg(target_os = "macos")]
#[tauri::command]
pub async fn get_local_model_status(
    models: tauri::State<'_, LocalModels>,
    model: Option<String>,
) -> Result<LocalModelState, String> {
    Ok(models.get(model.as_deref())?.status())
}

#[cfg(target_os = "macos")]
#[tauri::command]
pub async fn start_local_model_download(
    models: tauri::State<'_, LocalModels>,
    client: tauri::State<'_, reqwest::Client>,
    config: tauri::State<'_, ConfigManager>,
    model: Option<String>,
) -> Result<LocalModelState, String> {
    let mirror = config
        .load()
        .await
        .map_err(|_| "Could not load local model configuration")?
        .stt_local_model_mirror;
    models
        .start(model.as_deref(), client.inner().clone(), mirror)
        .await
}

#[cfg(target_os = "macos")]
#[tauri::command]
pub async fn cancel_local_model_download(
    models: tauri::State<'_, LocalModels>,
    model: Option<String>,
) -> Result<LocalModelState, String> {
    Ok(models.get(model.as_deref())?.cancel())
}

#[cfg(target_os = "macos")]
#[tauri::command]
pub async fn delete_local_model(
    models: tauri::State<'_, LocalModels>,
    model: Option<String>,
) -> Result<LocalModelState, String> {
    models.get(model.as_deref())?.delete().await
}

#[cfg(not(target_os = "macos"))]
#[tauri::command]
pub async fn get_local_model_status(_model: Option<String>) -> Result<LocalModelState, String> {
    Err("Local recognition is macOS-only".into())
}

#[cfg(not(target_os = "macos"))]
#[tauri::command]
pub async fn start_local_model_download(_model: Option<String>) -> Result<LocalModelState, String> {
    Err("Local recognition is macOS-only".into())
}

#[cfg(not(target_os = "macos"))]
#[tauri::command]
pub async fn cancel_local_model_download(
    _model: Option<String>,
) -> Result<LocalModelState, String> {
    Err("Local recognition is macOS-only".into())
}

#[cfg(not(target_os = "macos"))]
#[tauri::command]
pub async fn delete_local_model(_model: Option<String>) -> Result<LocalModelState, String> {
    Err("Local recognition is macOS-only".into())
}
