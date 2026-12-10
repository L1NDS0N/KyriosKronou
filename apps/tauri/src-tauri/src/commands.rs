//! Comandos chamados pelo frontend (`src/api/client.ts`). Cada um é uma linha
//! de tradução para o núcleo; erros saem como `{ code, message }`.

use chrono::{Local, Utc};
use kyrios_core::cron::{CronDescription, CronSchedule};
use kyrios_core::lease::{Lease, Owner, Role};
use kyrios_core::model::{DashboardStats, HistoryEntry, Task, TaskInput};
use kyrios_core::repo::{self, HistoryRepo, TaskRepo};
use kyrios_core::{scheduler, Result};
use serde::Serialize;
use tauri::{AppHandle, State};

use crate::events::{self, WindowHooks};
use crate::AppState;

#[tauri::command]
pub async fn list_tasks(state: State<'_, AppState>) -> Result<Vec<Task>> {
    TaskRepo(state.db.conn()).list().await
}

#[tauri::command]
pub async fn create_task(state: State<'_, AppState>, input: TaskInput) -> Result<Task> {
    TaskRepo(state.db.conn()).create(input).await
}

#[tauri::command]
pub async fn update_task(state: State<'_, AppState>, id: String, input: TaskInput) -> Result<Task> {
    TaskRepo(state.db.conn()).update(&id, input).await
}

#[tauri::command]
pub async fn delete_task(state: State<'_, AppState>, id: String) -> Result<()> {
    TaskRepo(state.db.conn()).delete(&id).await
}

#[tauri::command]
pub async fn set_task_enabled(state: State<'_, AppState>, id: String, enabled: bool) -> Result<Task> {
    TaskRepo(state.db.conn()).set_enabled(&id, enabled).await
}

#[tauri::command]
pub async fn run_task_now(app: AppHandle, state: State<'_, AppState>, id: String) -> Result<HistoryEntry> {
    let conn = state.db.conn();
    let task = TaskRepo(conn).get(&id).await?;
    let entry = scheduler::run_and_record(conn, &task, &WindowHooks(app.clone())).await?;
    events::emit_finished(&app, &entry);
    Ok(entry)
}

#[tauri::command]
pub async fn list_history(state: State<'_, AppState>, limit: Option<u32>, task_id: Option<String>) -> Result<Vec<HistoryEntry>> {
    HistoryRepo(state.db.conn()).recent(limit.unwrap_or(200).min(5000), task_id.as_deref()).await
}

#[tauri::command]
pub async fn dashboard_stats(state: State<'_, AppState>) -> Result<DashboardStats> {
    let midnight = Local::now().date_naive().and_hms_opt(0, 0, 0).expect("meia-noite").and_local_timezone(Local).earliest();
    let since = midnight.map(|t| t.with_timezone(&Utc)).unwrap_or_else(Utc::now);
    repo::dashboard_stats(state.db.conn(), since).await
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CronPreview {
    description: CronDescription,
    next_runs: Vec<chrono::DateTime<Local>>,
}

/// Validação + descrição + próximas execuções numa chamada só, para o editor
/// de cron reagir enquanto o usuário digita.
#[tauri::command]
pub fn cron_preview(expression: String, count: Option<usize>) -> Result<CronPreview> {
    let cron = CronSchedule::parse(&expression)?;
    Ok(CronPreview { description: cron.describe(), next_runs: cron.next_n(Local::now(), count.unwrap_or(5).min(20)) })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SchedulerStatus {
    /// Esta janela é quem executa as tarefas agora?
    this_window_owns: bool,
    owner: Option<Owner>,
}

#[tauri::command]
pub async fn scheduler_status(state: State<'_, AppState>) -> Result<SchedulerStatus> {
    let lease = Lease::new(state.db.conn(), Role::Gui);
    let owner = lease.owner().await?;
    Ok(SchedulerStatus { this_window_owns: owner.as_ref().is_some_and(|o| o.pid == lease.pid), owner })
}

/// O que veio do Electron e o que ainda não roda nesta versão.
#[tauri::command]
pub async fn legacy_report(state: State<'_, AppState>) -> Result<Option<kyrios_core::legacy::ImportReport>> {
    kyrios_core::legacy::report(state.db.conn()).await
}
