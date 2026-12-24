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

// ─── Fase 2: instâncias, pré/pós, compactação, instalação ───

use kyrios_core::syncthing::compress::Outcome;
use kyrios_core::syncthing::hooks::FolderHooks;
use kyrios_core::syncthing::InstanceView;

fn who(state: &AppState) -> String {
    actor(state).map(|a| a.label()).unwrap_or_else(|| "local".into())
}

#[tauri::command]
pub async fn network_instances(state: State<'_, AppState>) -> Result<Vec<InstanceView>> {
    state.network.instances().await
}

#[tauri::command]
pub async fn network_create_instance(state: State<'_, AppState>, name: String) -> Result<InstanceView> {
    state.network.create_instance(&name).await
}

#[tauri::command]
pub async fn network_remove_instance(state: State<'_, AppState>, id: String) -> Result<()> {
    state.network.remove_instance(&id).await
}

#[tauri::command]
pub async fn network_start_instance(state: State<'_, AppState>, id: String) -> Result<bool> {
    state.network.start_instance(&id).await
}

#[tauri::command]
pub async fn network_stop_instance(state: State<'_, AppState>, id: String) -> Result<bool> {
    state.network.stop_instance(&id).await
}

#[tauri::command]
pub async fn network_folder_hooks(state: State<'_, AppState>) -> Result<std::collections::BTreeMap<String, FolderHooks>> {
    state.network.folder_hooks().await
}

#[tauri::command]
pub async fn network_save_folder_hooks(state: State<'_, AppState>, id: String, hooks: FolderHooks) -> Result<FolderHooks> {
    let saved = state.network.save_folder_hooks(&id, &hooks).await?;
    tracing::info!(target: "audit", folder = %id, actor = %who(&state), pre = %saved.pre_task_id, post = %saved.post_task_id, compression = ?saved.compression.mode, "tarefas/compactação da pasta da rede gravadas");
    Ok(saved)
}

/// Apaga os originais depois do container conferido: fica na auditoria
/// (o núcleo registra o resultado).
#[tauri::command]
pub async fn network_compress_folder(state: State<'_, AppState>, id: String) -> Result<Outcome> {
    tracing::info!(target: "audit", folder = %id, actor = %who(&state), "compactação manual da pasta da rede");
    state.network.compress_folder(&id).await
}

#[tauri::command]
pub async fn network_restore_folder(state: State<'_, AppState>, id: String) -> Result<Outcome> {
    tracing::info!(target: "audit", folder = %id, actor = %who(&state), "restauração da pasta da rede pedida");
    state.network.restore_folder(&id).await
}

#[tauri::command]
pub async fn network_resume_folder(state: State<'_, AppState>, id: String) -> Result<()> {
    state.network.resume_folder(&id).await?;
    tracing::info!(target: "audit", folder = %id, actor = %who(&state), "pasta da rede retomada");
    Ok(())
}

/// Instala o Syncthing pelo Chocolatey no processo elevado (UAC). Nada da
/// tela vai para o script: o argumento é uma palavra fixa.
#[tauri::command]
pub async fn network_install(app: tauri::AppHandle) -> crate::backend::AppResult<Value> {
    use crate::backend::{of, request, AppError, Backend};
    use kyrios_core::syncthing::installer;
    // O processo elevado deixa o motivo de uma falha na pasta de dados; no
    // modo serviço quem lê (e apaga) é o serviço.
    let backend = of(&app);
    let take = || async {
        match &backend {
            Backend::Direct(_) => installer::take_result().and_then(|r| r.err()),
            Backend::Service(c) => request(c, "POST", "/local/network/install-result", None).await.ok().and_then(|v| v["error"].as_str().map(String::from)),
        }
    };
    let _ = take().await; // resultado velho não se passa por este
    let elevated = crate::service::elevate("syncthing-install").await;
    if let Some(code) = take().await {
        return Err(Error::Network(code).into());
    }
    elevated.map_err(|e| AppError { code: e.code.into(), message: e.message })?;
    match &backend {
        Backend::Service(c) => request(c, "GET", "/api/network/status", None).await,
        Backend::Direct(_) => {
            let state = tauri::Manager::state::<AppState>(&app);
            state.network.daemon.forget_detection().await;
            Ok(serde_json::to_value(state.network.status().await).map_err(Error::from)?)
        }
    }
}
