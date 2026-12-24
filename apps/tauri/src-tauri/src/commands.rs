//! Comandos chamados pelo frontend (`src/api/client.ts`). Cada um é uma linha
//! de tradução para o núcleo; erros saem como `{ code, message }`.

use chrono::{Local, Utc};
use kyrios_core::cron::{CronDescription, CronSchedule};
use kyrios_core::lease::{Lease, Owner, Role};
use kyrios_core::model::{DashboardStats, HistoryEntry, Task, TaskInput};
use kyrios_core::repo::{self, HistoryRepo, TaskRepo};
use kyrios_core::{scheduler, Result};
use serde::Serialize;
use tauri::{AppHandle, Manager, State};

use crate::backend::{self, AppResult, Backend};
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
    // Sincronismos presos à tarefa rodam em segundo plano: a resposta do
    // "executar agora" não espera a cópia.
    let (conn2, e2) = (conn.clone(), entry.clone());
    tauri::async_runtime::spawn(async move { scheduler::run_task_syncs(&conn2, &e2, &WindowHooks(app)).await });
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

// ---- Backups ----------------------------------------------------------------

use kyrios_core::backup::repo::BackupRepo;
use kyrios_core::backup::{self, BackupProfileInput, BackupProfileView, BackupRun, Engine};

#[tauri::command]
pub async fn list_backup_profiles(state: State<'_, AppState>) -> Result<Vec<BackupProfileView>> {
    Ok(BackupRepo(state.db.conn()).list().await?.into_iter().map(Into::into).collect())
}

#[tauri::command]
pub async fn create_backup_profile(state: State<'_, AppState>, input: BackupProfileInput) -> Result<BackupProfileView> {
    Ok(BackupRepo(state.db.conn()).create(input).await?.into())
}

#[tauri::command]
pub async fn update_backup_profile(state: State<'_, AppState>, id: String, input: BackupProfileInput) -> Result<BackupProfileView> {
    Ok(BackupRepo(state.db.conn()).update(&id, input).await?.into())
}

#[tauri::command]
pub async fn delete_backup_profile(state: State<'_, AppState>, id: String) -> Result<()> {
    BackupRepo(state.db.conn()).delete(&id).await
}

#[tauri::command]
pub async fn set_backup_enabled(state: State<'_, AppState>, id: String, enabled: bool) -> Result<BackupProfileView> {
    Ok(BackupRepo(state.db.conn()).set_enabled(&id, enabled).await?.into())
}

#[tauri::command]
pub async fn run_backup_now(app: AppHandle, state: State<'_, AppState>, id: String) -> Result<BackupRun> {
    let conn = state.db.conn();
    let profile = BackupRepo(conn).get(&id).await?;
    let hooks = WindowHooks(app.clone());
    let tools = backup::tools::load(conn).await?.paths();
    let run = scheduler::run_backup_and_record(conn, &profile, &tools, &hooks).await?;
    kyrios_core::scheduler::SchedulerHooks::on_backup_finished(&hooks, &run);
    Ok(run)
}

#[tauri::command]
pub async fn backup_history(state: State<'_, AppState>, limit: Option<u32>) -> Result<Vec<BackupRun>> {
    BackupRepo(state.db.conn()).history(limit.unwrap_or(200).min(2000)).await
}

/// Conexão do formulário. Sem senha digitada, usa a guardada do perfil
/// `profile_id` — a UI nunca recebe a senha para mandá-la de volta.
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionInput {
    profile_id: Option<String>,
    engine: Engine,
    host: String,
    port: Option<u16>,
    user: String,
    password: Option<String>,
    #[serde(default = "yes")]
    encrypt: bool,
}
fn yes() -> bool {
    true
}

async fn connection(state: &AppState, c: ConnectionInput) -> Result<backup::Connection> {
    let password = match (c.password, c.profile_id) {
        (Some(p), _) => p,
        (None, Some(id)) => kyrios_core::secrets::unprotect(&BackupRepo(state.db.conn()).get(&id).await?.password)?,
        (None, None) => String::new(),
    };
    Ok(backup::Connection { engine: c.engine, host: c.host.trim().into(), port: c.port.unwrap_or(c.engine.default_port()), user: c.user.trim().into(), password, encrypt: c.encrypt })
}

/// Ferramenta ausente sai como chave i18n (`tool.*`); recusa do servidor,
/// como a mensagem dele.
fn conn_err(msg: String) -> kyrios_core::Error {
    kyrios_core::Error::BackupConnection(msg)
}

#[tauri::command]
pub async fn test_backup_connection(state: State<'_, AppState>, conn: ConnectionInput) -> Result<String> {
    let c = connection(&state, conn).await?;
    match c.engine {
        Engine::Mysql => {
            let client = backup::mysql::find_mysql_client(None).ok_or_else(|| conn_err("tool.mysqlMissing".into()))?;
            backup::mysql::test_connection(&client, &c).await.map_err(|e| conn_err(e))
        }
        Engine::Sqlserver => backup::sqlserver::test_connection(&c).await.map_err(|e| conn_err(e)),
    }
}

#[tauri::command]
pub async fn list_backup_databases(state: State<'_, AppState>, conn: ConnectionInput) -> Result<Vec<String>> {
    let c = connection(&state, conn).await?;
    match c.engine {
        Engine::Mysql => {
            let client = backup::mysql::find_mysql_client(None).ok_or_else(|| conn_err("tool.mysqlMissing".into()))?;
            backup::mysql::list_databases(&client, &c).await.map_err(|e| conn_err(e))
        }
        Engine::Sqlserver => backup::sqlserver::list_databases(&c).await.map_err(|e| conn_err(e)),
    }
}

/// Quais ferramentas externas foram encontradas (a tela avisa antes de salvar).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupTools {
    mysqldump: Option<String>,
    sqlpackage: Option<String>,
    seven_zip: Option<String>,
}

/// O caminho escolhido em Configurações vale antes da busca automática.
#[tauri::command]
pub async fn backup_tools(state: State<'_, AppState>) -> Result<BackupTools> {
    let c = backup::tools::load(state.db.conn()).await?.paths();
    let s = |p: Option<std::path::PathBuf>| p.map(|p| p.display().to_string());
    Ok(BackupTools {
        mysqldump: s(backup::mysql::find_mysqldump(c.mysqldump.as_deref())),
        sqlpackage: s(backup::sqlserver::find_sqlpackage(c.sqlpackage.as_deref())),
        seven_zip: s(backup::compress::find_7z(c.seven_zip.as_deref())),
    })
}

#[tauri::command]
pub async fn backup_tool_config(state: State<'_, AppState>) -> Result<backup::tools::ToolConfig> {
    backup::tools::load(state.db.conn()).await
}

#[tauri::command]
pub async fn set_backup_tool_config(state: State<'_, AppState>, config: backup::tools::ToolConfig) -> Result<BackupTools> {
    let saved = backup::tools::save(state.db.conn(), &config).await?;
    tracing::info!(target: "audit", mysqldump = %saved.mysqldump, sqlpackage = %saved.sqlpackage, seven_zip = %saved.seven_zip, "caminhos das ferramentas de backup alterados");
    backup_tools(state).await
}

/// Erro não tratado na janela vai para o log (o Electron fazia o mesmo pelo
/// `renderer-error`): sem isso uma tela quebrada no cliente não deixa rastro.
/// Tamanho limitado: a janela não enche o disco de log.
#[tauri::command]
pub fn log_renderer_error(message: String, stack: Option<String>, source: Option<String>) {
    let cut = |s: &str, n: usize| s.chars().take(n).collect::<String>();
    tracing::error!(target: "renderer", source = %cut(source.as_deref().unwrap_or(""), 300), stack = %cut(stack.as_deref().unwrap_or(""), 4000), "erro na janela: {}", cut(&message, 1000));
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TargetTest {
    detail: String,
    /// SFTP: chave vista; a UI mostra para o operador conferir e fixar.
    host_key: Option<String>,
}

/// Testa um destino do formulário. Sem senha digitada usa a salva do
/// destino `target.id` do perfil `profile_id`. Conferir a chave SFTP contra
/// a fixada vale aqui também: o teste não ensina chave nova sozinho.
#[tauri::command]
pub async fn test_upload_target(state: State<'_, AppState>, profile_id: Option<String>, target: backup::TargetInput) -> Result<TargetTest> {
    let stored = match profile_id {
        Some(id) => BackupRepo(state.db.conn()).get(&id).await?.targets.into_iter().find(|t| Some(&t.id) == target.id.as_ref()),
        None => None,
    };
    let password = match (&target.password, &stored) {
        (Some(p), _) => p.clone(),
        (None, Some(t)) => kyrios_core::secrets::unprotect(&t.password)?,
        (None, None) => String::new(),
    };
    let same = stored.as_ref().is_some_and(|t| t.host == target.host.trim() && t.port == target.port);
    let t = backup::upload::UploadTarget {
        id: target.id.clone().unwrap_or_default(),
        kind: target.kind,
        host: target.host.trim().into(),
        port: target.port,
        user: target.user.trim().into(),
        password: String::new(),
        has_password: false,
        path: target.path.trim().into(),
        tls: target.tls,
        host_key: match target.host_key.as_deref() {
            Some("") => None,
            Some(k) => Some(k.to_string()),
            None if same => stored.and_then(|t| t.host_key),
            None => None,
        },
        enabled: true,
    };
    let (detail, learned) = backup::upload::test(&t, &password).await.map_err(conn_err)?;
    Ok(TargetTest { detail, host_key: learned.host_key.or(t.host_key) })
}

use kyrios_core::retention::{self, analyze::Analysis, plan::Plan, policy::Policy, repo::{RetentionInput, RetentionProfile, RetentionRepo, RetentionRun}};

#[tauri::command]
pub async fn list_retention_profiles(state: State<'_, AppState>) -> Result<Vec<RetentionProfile>> {
    RetentionRepo(state.db.conn()).list().await
}

#[tauri::command]
pub async fn create_retention_profile(state: State<'_, AppState>, input: RetentionInput) -> Result<RetentionProfile> {
    RetentionRepo(state.db.conn()).create(input).await
}

#[tauri::command]
pub async fn update_retention_profile(state: State<'_, AppState>, id: String, input: RetentionInput) -> Result<RetentionProfile> {
    RetentionRepo(state.db.conn()).update(&id, input).await
}

#[tauri::command]
pub async fn delete_retention_profile(state: State<'_, AppState>, id: String) -> Result<()> {
    RetentionRepo(state.db.conn()).delete(&id).await
}

#[tauri::command]
pub async fn set_retention_enabled(state: State<'_, AppState>, id: String, enabled: bool) -> Result<RetentionProfile> {
    RetentionRepo(state.db.conn()).set_enabled(&id, enabled).await
}

#[tauri::command]
pub async fn run_retention_now(app: AppHandle, state: State<'_, AppState>, id: String) -> Result<RetentionRun> {
    let conn = state.db.conn();
    let profile = RetentionRepo(conn).get(&id).await?;
    let run = retention::repo::run_and_record(conn, &profile).await?;
    kyrios_core::scheduler::SchedulerHooks::on_retention_finished(&WindowHooks(app), &run);
    Ok(run)
}

/// Prévia do que o formulário faria: nada é apagado.
#[tauri::command]
pub async fn preview_retention(folder: String, policy: Policy) -> Result<Plan> {
    retention::repo::preview(&folder, &policy).await
}

#[tauri::command]
pub async fn analyze_retention_folder(folder: String, policy: Policy) -> Result<Analysis> {
    retention::repo::analyze_folder(&folder, &policy).await
}

#[tauri::command]
pub async fn retention_history(state: State<'_, AppState>, limit: Option<u32>) -> Result<Vec<RetentionRun>> {
    RetentionRepo(state.db.conn()).history(limit.unwrap_or(200).min(1000)).await
}

use kyrios_core::sync::{self as ksync, dest::Destination, run::SyncPreview, SyncInput, SyncProfile, SyncRepo, SyncRun};

#[tauri::command]
pub async fn list_sync_profiles(state: State<'_, AppState>) -> Result<Vec<SyncProfile>> {
    SyncRepo(state.db.conn()).list().await
}

#[tauri::command]
pub async fn create_sync_profile(state: State<'_, AppState>, input: SyncInput) -> Result<SyncProfile> {
    SyncRepo(state.db.conn()).create(input).await
}

#[tauri::command]
pub async fn update_sync_profile(state: State<'_, AppState>, id: String, input: SyncInput) -> Result<SyncProfile> {
    SyncRepo(state.db.conn()).update(&id, input).await
}

#[tauri::command]
pub async fn delete_sync_profile(state: State<'_, AppState>, id: String) -> Result<()> {
    SyncRepo(state.db.conn()).delete(&id).await
}

#[tauri::command]
pub async fn set_sync_enabled(state: State<'_, AppState>, id: String, enabled: bool) -> Result<SyncProfile> {
    SyncRepo(state.db.conn()).set_enabled(&id, enabled).await
}

#[tauri::command]
pub async fn run_sync_now(app: AppHandle, state: State<'_, AppState>, id: String) -> Result<SyncRun> {
    let conn = state.db.conn();
    let profile = SyncRepo(conn).get(&id).await?;
    let hooks = WindowHooks(app);
    let run = ksync::run::run_and_record(conn, &profile, "manual", &hooks).await?;
    kyrios_core::scheduler::SchedulerHooks::on_sync_finished(&hooks, &run);
    Ok(run)
}

/// Simulação do perfil SALVO: a prévia descreve exatamente o que a próxima
/// execução faria (o formulário salva antes de simular).
#[tauri::command]
pub async fn preview_sync(state: State<'_, AppState>, id: String) -> Result<SyncPreview> {
    ksync::run::preview(&SyncRepo(state.db.conn()).get(&id).await?).await
}

#[tauri::command]
pub async fn sync_history(state: State<'_, AppState>, limit: Option<u32>) -> Result<Vec<SyncRun>> {
    SyncRepo(state.db.conn()).history(limit.unwrap_or(200).min(1000)).await
}

/// Testa o destino do formulário. Sem senha digitada usa a do perfil
/// `profile_id` (a UI nunca recebe a senha salva).
#[tauri::command]
pub async fn test_sync_destination(state: State<'_, AppState>, dest: Destination, password: Option<String>, profile_id: Option<String>) -> Result<TargetTest> {
    let pw = match (password, profile_id) {
        (Some(p), _) => p,
        (None, Some(id)) => kyrios_core::secrets::unprotect(&SyncRepo(state.db.conn()).get(&id).await?.password)?,
        (None, None) => String::new(),
    };
    let (detail, learned) = ksync::dest::test(&dest, &pw).await.map_err(kyrios_core::Error::Sync)?;
    Ok(TargetTest { detail, host_key: learned.host_key.or(dest.host_key) })
}

// ─── Logs ───
use kyrios_core::logs::{self, ExportFormat, LogEntry, LogKind};

#[tauri::command]
pub async fn read_logs(kind: LogKind, days: Option<u32>, limit: Option<usize>) -> Result<Vec<LogEntry>> {
    let (days, limit) = (days.unwrap_or(7).min(logs::KEEP_DAYS as u32), limit.unwrap_or(2000).min(20_000));
    tokio::task::spawn_blocking(move || logs::read(&logs::log_dir(), kind, days, limit, Local::now().date_naive()))
        .await
        .map_err(|e| kyrios_core::Error::Io(std::io::Error::other(e)))
}

/// Exporta o que está no disco (não o que a tela filtrou) e devolve o caminho.
/// No modo serviço o arquivo vai para Downloads: a pasta de dados não é desta
/// conta.
#[tauri::command]
pub async fn export_logs(app: AppHandle, kind: LogKind, format: ExportFormat, days: Option<u32>) -> AppResult<String> {
    if let Backend::Service(c) = backend::of(&app) {
        let body = serde_json::json!({ "kind": kind, "format": format, "days": days });
        let v = backend::request(&c, "POST", "/local/logs/export", Some(&body)).await?;
        let dir = app.path().download_dir().map_err(std::io::Error::other)?;
        let path = logs::write_export(&dir, kind, format, v["text"].as_str().unwrap_or_default())?;
        return Ok(path.display().to_string());
    }
    let days = days.unwrap_or(7).min(logs::KEEP_DAYS as u32);
    let dir = logs::log_dir();
    let entries = logs::read(&dir, kind, days, usize::MAX, Local::now().date_naive());
    let path = logs::export(&dir, kind, format, &entries)?;
    tracing::info!(target: "audit", kind = ?kind, format = ?format, count = entries.len(), path = %path.display(), "logs exportados");
    Ok(path.display().to_string())
}
