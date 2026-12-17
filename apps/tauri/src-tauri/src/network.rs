//! Comandos da tela Rede. A identidade GitHub fica AQUI, no backend: a tela
//! recebe só o resultado do Device Flow e nunca informa quem ela é.

use kyrios_core::syncthing::auth::{Actor, DeviceAuth};
use kyrios_core::syncthing::daemon::DaemonStatus;
use kyrios_core::syncthing::github::{self, DeviceFlow, Poll};
use kyrios_core::syncthing::model::Overview;
use kyrios_core::syncthing::{DeviceView, FolderView};
use kyrios_core::{Error, Result};
use serde_json::Value;
use tauri::State;

use crate::AppState;

fn actor(state: &AppState) -> Option<Actor> {
    state.actor.lock().ok().and_then(|a| a.clone())
}

#[tauri::command]
pub async fn network_status(state: State<'_, AppState>) -> Result<DaemonStatus> {
    Ok(state.network.status().await)
}

#[tauri::command]
pub async fn network_start(state: State<'_, AppState>) -> Result<bool> {
    state.network.start().await
}

#[tauri::command]
pub async fn network_stop(state: State<'_, AppState>) -> Result<bool> {
    state.network.stop().await
}

#[tauri::command]
pub async fn network_overview(state: State<'_, AppState>) -> Result<Overview> {
    state.network.overview().await
}

#[tauri::command]
pub async fn network_folders(state: State<'_, AppState>) -> Result<Vec<FolderView>> {
    state.network.folders().await
}

#[tauri::command]
pub async fn network_save_folder(state: State<'_, AppState>, folder: Value) -> Result<Value> {
    let saved = state.network.save_folder(&folder).await?;
    let who = actor(&state).map(|a| a.label()).unwrap_or_else(|| "local".into());
    tracing::info!(target: "audit", folder = %saved["id"], actor = %who, "pasta da rede gravada");
    Ok(saved)
}

#[tauri::command]
pub async fn network_delete_folder(state: State<'_, AppState>, id: String) -> Result<()> {
    state.network.delete_folder(&id).await?;
    let who = actor(&state).map(|a| a.label()).unwrap_or_else(|| "local".into());
    tracing::info!(target: "audit", folder = %id, actor = %who, "pasta da rede removida");
    Ok(())
}

#[tauri::command]
pub async fn network_rescan(state: State<'_, AppState>, id: String) -> Result<()> {
    state.network.rescan(&id).await
}

#[tauri::command]
pub async fn network_ignores(state: State<'_, AppState>, id: String) -> Result<Vec<String>> {
    state.network.ignores(&id).await
}

#[tauri::command]
pub async fn network_save_ignores(state: State<'_, AppState>, id: String, lines: Vec<String>) -> Result<()> {
    state.network.save_ignores(&id, &lines).await
}

#[tauri::command]
pub async fn network_devices(state: State<'_, AppState>) -> Result<Vec<DeviceView>> {
    state.network.devices().await
}

#[tauri::command]
pub async fn network_identity(state: State<'_, AppState>) -> Result<Option<Actor>> {
    Ok(actor(&state))
}

#[tauri::command]
pub async fn network_login_start() -> Result<DeviceFlow> {
    github::start().await
}

#[tauri::command]
pub async fn network_login_poll(state: State<'_, AppState>, device_code: String) -> Result<Poll> {
    let p = github::poll(&device_code).await?;
    if let Poll::Done { actor } = &p {
        tracing::info!(target: "audit", actor = %actor.label(), "login GitHub da rede");
        if let Ok(mut a) = state.actor.lock() {
            *a = Some(actor.clone());
        }
    }
    Ok(p)
}

#[tauri::command]
pub async fn network_logout(state: State<'_, AppState>) -> Result<()> {
    if let Ok(mut a) = state.actor.lock() {
        if let Some(old) = a.take() {
            tracing::info!(target: "audit", actor = %old.label(), "logout GitHub da rede");
        }
    }
    Ok(())
}

/// Sem `githubId` no payload: a conta vinculada é a da sessão.
#[tauri::command]
pub async fn network_authorize(state: State<'_, AppState>, device_id: String, name: String) -> Result<DeviceAuth> {
    let a = actor(&state).ok_or_else(|| Error::Network("network.loginRequired".into()))?;
    state.network.authorize(&device_id, &name, &a).await
}

#[tauri::command]
pub async fn network_revoke(state: State<'_, AppState>, device_id: String) -> Result<()> {
    state.network.revoke(&device_id, actor(&state).as_ref()).await
}

use kyrios_core::syncthing::hooks::{FolderHooks, HooksRepo};

#[tauri::command]
pub async fn network_folder_hooks(state: State<'_, AppState>, id: String) -> Result<FolderHooks> {
    HooksRepo(state.db.conn()).get(&id).await
}

#[tauri::command]
pub async fn network_save_folder_hooks(state: State<'_, AppState>, hooks: FolderHooks) -> Result<FolderHooks> {
    let saved = state.network.save_folder_hooks(&hooks).await?;
    let who = actor(&state).map(|a| a.label()).unwrap_or_else(|| "local".into());
    tracing::info!(target: "audit", folder = %saved.folder_id, pre = ?saved.pre_task_id, post = ?saved.post_task_id, blocks = saved.pre_blocks, compression = ?saved.compression.mode, actor = %who, "gatilhos da pasta da rede gravados");
    Ok(saved)
}

/// Instala pelo Chocolatey via binário do serviço elevado (UAC).
#[tauri::command]
pub async fn network_install(state: State<'_, AppState>) -> std::result::Result<DaemonStatus, crate::service::ServiceError> {
    crate::service::elevate("syncthing-install").await?;
    Ok(state.network.status().await)
}

#[tauri::command]
pub async fn network_compress_now(state: State<'_, AppState>, id: String) -> Result<kyrios_core::syncthing::compress::Outcome> {
    state.network.compress_now(&id).await
}

#[tauri::command]
pub async fn network_restore_archive(state: State<'_, AppState>, id: String) -> Result<u32> {
    state.network.restore_archive(&id).await
}
