//! Limpeza de RAM: a janela só configura e pede. Quem limpa é o serviço
//! (ver `kyrios_core::memory`).

use kyrios_core::memory::{self, MemoryConfig, MemoryRun, MemoryStatus, RunRequest};
use kyrios_core::Result;
use tauri::State;

use crate::AppState;

#[tauri::command]
pub async fn memory_config(state: State<'_, AppState>) -> Result<MemoryConfig> {
    memory::load(state.db.conn()).await
}

#[tauri::command]
pub async fn save_memory_config(state: State<'_, AppState>, config: MemoryConfig) -> Result<MemoryConfig> {
    let saved = memory::save(state.db.conn(), config).await?;
    tracing::info!(target: "audit", actor = "window", enabled = saved.enabled, "configuração da limpeza de RAM salva");
    Ok(saved)
}

#[tauri::command]
pub async fn memory_status(state: State<'_, AppState>) -> Result<MemoryStatus> {
    memory::status(state.db.conn()).await
}

#[tauri::command]
pub async fn memory_history(state: State<'_, AppState>, limit: Option<u32>) -> Result<Vec<MemoryRun>> {
    memory::history(state.db.conn(), limit.unwrap_or(100)).await
}

#[tauri::command]
pub async fn request_memory_cleanup(state: State<'_, AppState>) -> Result<RunRequest> {
    memory::request_run(state.db.conn(), "window").await
}
