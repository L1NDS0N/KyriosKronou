//! Rotas de dados do painel, com paridade com `apiServer.js`.
//!
//! Cada rota chama o `kyrios-core` (o mesmo código da janela e do agendador)
//! e confere o escopo no servidor antes de tudo — esconder o botão no
//! navegador não é controle de acesso. Toda escrita passa por `User`, que já
//! exigiu mesma origem e token CSRF, e termina em `audited`: autor, IP e
//! resultado na auditoria, nunca o corpo (que pode levar senha).

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use chrono::{Local, Utc};
use kyrios_core::backup::repo::BackupRepo;
use kyrios_core::backup::{self, BackupProfileInput, BackupProfileView, Engine, TargetInput};
use kyrios_core::cron::CronSchedule;
use kyrios_core::lease::{Lease, Role};
use kyrios_core::logs::{self, LogKind};
use kyrios_core::model::TaskInput;
use kyrios_core::repo::{self, HistoryRepo, TaskRepo};
use kyrios_core::retention::policy::Policy;
use kyrios_core::retention::repo::{self as rrepo, RetentionInput, RetentionRepo};
use kyrios_core::scheduler::{self, SchedulerHooks};
use kyrios_core::sync::dest::Destination;
use kyrios_core::sync::{self as ksync, SyncInput, SyncRepo};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::error::{ApiError, ApiResult};
use crate::live;
use kyrios_core::retarget;
use crate::server::{User, WebState};

/// Quem executa pelo painel não tem janela para avisar: o resultado vai para
/// o histórico e para o log, como no serviço.
pub struct WebHooks;
impl kyrios_core::executor::RunObserver for WebHooks {}
impl kyrios_core::backup::BackupObserver for WebHooks {}
impl kyrios_core::sync::run::SyncObserver for WebHooks {}
impl SchedulerHooks for WebHooks {}

/// Audita e converte. O detalhe é só identificação (id, nome), nunca o corpo.
pub(crate) fn audited<T: serde::Serialize>(user: &User, action: &str, detail: Value, r: kyrios_core::Result<T>) -> ApiResult<Json<Value>> {
    match r {
        Ok(v) => {
            user.audit(action, detail, "success");
            Ok(Json(serde_json::to_value(v).map_err(crate::error::internal)?))
        }
        Err(e) => {
            user.audit(action, json!({ "target": detail, "error": e.code() }), "failure");
            Err(e.into())
        }
    }
}

pub(crate) fn ok<T: serde::Serialize>(r: kyrios_core::Result<T>) -> ApiResult<Json<Value>> {
    Ok(Json(serde_json::to_value(r?).map_err(crate::error::internal)?))
}

/// Execução longa (backup de horas) roda numa tarefa própria: se o navegador
/// fechar, o axum solta o futuro da requisição, e sem isto o backup morreria
/// no meio.
async fn detached<T: Send + 'static>(f: impl std::future::Future<Output = kyrios_core::Result<T>> + Send + 'static) -> kyrios_core::Result<T> {
    tokio::spawn(f).await.map_err(|e| kyrios_core::Error::Io(std::io::Error::other(e)))?
}

#[derive(Deserialize)]
struct Enabled {
    enabled: bool,
}

#[derive(Deserialize)]
struct Limit {
    limit: Option<u32>,
}

pub fn routes() -> Router<WebState> {
    Router::new()
        .route("/api/scheduler", get(scheduler_status))
        .route("/api/dashboard", get(dashboard))
        .route("/api/legacy", get(legacy))
        .route("/api/cron/preview", get(cron_preview))
        .route("/api/metrics", get(metrics))
        .route("/api/metrics/history", get(metrics_history))
        // Limpeza de RAM: a web configura e pede; quem limpa é o serviço.
        .route("/api/memory/config", get(memory_config).put(memory_save))
        .route("/api/memory/status", get(memory_status))
        .route("/api/memory/history", get(memory_history))
        .route("/api/memory/run", post(memory_run))
        // Tarefas
        .route("/api/tasks", get(tasks).post(task_create))
        .route("/api/tasks/{id}", get(task_get).put(task_update).delete(task_delete))
        .route("/api/tasks/{id}/enabled", post(task_enabled))
        .route("/api/tasks/{id}/run", post(task_run))
        .route("/api/history", get(history))
        // Backups
        .route("/api/backups", get(backups).post(backup_create))
        .route("/api/backups/history", get(backup_history))
        .route("/api/backups/tools", get(backup_tools))
        .route("/api/backups/stats", get(backup_stats))
        // Caminho do mysqldump/SqlPackage/7-Zip: o serviço executa o que estiver
        // ali como LocalSystem. Pela web seria `backups:write` virando execução
        // de qualquer programa; fica na janela (ver README).
        .route("/api/backups/tool-config", post(desktop_only))
        .route("/api/backups/test-connection", post(backup_test_connection))
        .route("/api/backups/databases", post(backup_databases))
        .route("/api/backups/test-target", post(backup_test_target))
        .route("/api/backups/{id}", put(backup_update).delete(backup_delete))
        .route("/api/backups/{id}/enabled", post(backup_enabled))
        .route("/api/backups/{id}/run", post(backup_run))
        // Retenção
        .route("/api/retention", get(retention).post(retention_create))
        .route("/api/retention/history", get(retention_history))
        .route("/api/retention/preview", post(retention_preview))
        .route("/api/retention/analyze", post(retention_analyze))
        .route("/api/retention/{id}", put(retention_update).delete(retention_delete))
        .route("/api/retention/{id}/enabled", post(retention_enabled))
        .route("/api/retention/{id}/run", post(retention_run))
        // Sincronismo
        .route("/api/sync", get(syncs).post(sync_create))
        .route("/api/sync/history", get(sync_history))
        .route("/api/sync/test-destination", post(sync_test_destination))
        .route("/api/sync/{id}", put(sync_update).delete(sync_delete))
        .route("/api/sync/{id}/enabled", post(sync_enabled))
        .route("/api/sync/{id}/run", post(sync_run))
        .route("/api/sync/{id}/preview", get(sync_preview))
        // Logs
        .route("/api/logs", get(logs_read))
        .route("/api/logs/export", post(desktop_only))
        // Rede
        .route("/api/network/status", get(net_status))
        .route("/api/network/daemon/{action}", post(net_daemon))
        .route("/api/network/overview", get(net_overview))
        .route("/api/network/identity", get(net_identity))
        .route("/api/network/folders", get(net_folders).post(net_save_folder))
        .route("/api/network/folders/{id}", axum::routing::delete(net_delete_folder))
        .route("/api/network/folders/{id}/rescan", post(net_rescan))
        .route("/api/network/folders/{id}/ignores", get(net_ignores).put(net_save_ignores))
        .route("/api/network/devices", get(net_devices))
        .route("/api/network/devices/{id}/authorize", post(net_authorize).delete(net_revoke))
        .route("/api/network/folders/{id}/resume", post(net_resume))
        .route("/api/network/folders/{id}/compress", post(net_compress))
        .route("/api/network/folders/{id}/restore", post(net_restore))
        .route("/api/network/hooks", get(net_hooks))
        .route("/api/network/hooks/{id}", put(net_save_hooks))
        .route("/api/network/instances", get(net_instances).post(net_create_instance))
        .route("/api/network/instances/{id}", axum::routing::delete(net_remove_instance))
        .route("/api/network/instances/{id}/{action}", post(net_instance_daemon))
        // Instalar o Syncthing pede UAC na máquina.
        .route("/api/network/install", post(desktop_only))
        // Execuções ao vivo e agenda (leitura filtrada por tipo, ver live.rs)
        .route("/api/runs/active", get(live::runs_active))
        .route("/api/runs/recent", get(live::runs_recent))
        .route("/api/runs/target/{id}", get(live::run_for_target))
        .route("/api/runs/{id}", get(live::run_detail))
        .route("/api/calendar", get(live::calendar_get))
        .route("/api/schedule/conflicts", post(live::schedule_conflicts))
        .route("/api/renderer-error", post(live::renderer_error))
        // Exportar/importar escolhe arquivo num diálogo nativo da máquina.
        .route("/api/transfer/{op}", post(desktop_only))
        // Serviços: leitura sim; alteração pede UAC na máquina (ver README).
        .route("/api/services", get(services_list))
        .route("/api/services/status", get(services_status))
        .route("/api/services/apply", post(desktop_only))
}

/// O que exige estar na máquina: elevar por UAC (serviços NSSM, o serviço do
/// próprio Kyrios), gravar arquivo no disco do servidor (exportar log),
/// instalar atualização. Recusado com código próprio, depois de autenticar —
/// quem não tem sessão continua recebendo 401.
async fn desktop_only(user: User) -> ApiError {
    user.audit("web.desktopOnly", Value::Null, "denied");
    ApiError::desktop_only()
}

// ─── Geral ───

async fn scheduler_status(State(st): State<WebState>, _user: User) -> ApiResult<Json<Value>> {
    let owner = Lease::new(st.conn(), Role::Gui).owner().await?;
    Ok(Json(json!({ "thisWindowOwns": false, "owner": owner })))
}

async fn dashboard(State(st): State<WebState>, user: User) -> ApiResult<Json<Value>> {
    user.need("history:view")?;
    let midnight = Local::now().date_naive().and_hms_opt(0, 0, 0).expect("meia-noite").and_local_timezone(Local).earliest();
    let since = midnight.map(|t| t.with_timezone(&Utc)).unwrap_or_else(Utc::now);
    ok(repo::dashboard_stats(st.conn(), since).await)
}

async fn legacy(State(st): State<WebState>, user: User) -> ApiResult<Json<Value>> {
    user.need("tasks:view")?;
    ok(kyrios_core::legacy::report(st.conn()).await)
}

#[derive(Deserialize)]
struct CronQ {
    expression: String,
    count: Option<usize>,
}

async fn cron_preview(_user: User, Query(q): Query<CronQ>) -> ApiResult<Json<Value>> {
    let cron = CronSchedule::parse(&q.expression)?;
    Ok(Json(json!({ "description": cron.describe(), "nextRuns": cron.next_n(Local::now(), q.count.unwrap_or(5).min(20)) })))
}

async fn metrics(State(st): State<WebState>, user: User) -> ApiResult<Json<Value>> {
    user.need("monitor:view")?;
    Ok(Json(serde_json::to_value(st.metrics().current()).map_err(crate::error::internal)?))
}

async fn metrics_history(State(st): State<WebState>, user: User, Query(q): Query<Limit>) -> ApiResult<Json<Value>> {
    user.need("monitor:view")?;
    Ok(Json(serde_json::to_value(st.metrics().history(q.limit.unwrap_or(900) as usize)).map_err(crate::error::internal)?))
}

// ─── Tarefas ───

async fn tasks(State(st): State<WebState>, user: User) -> ApiResult<Json<Value>> {
    user.need("tasks:view")?;
    ok(TaskRepo(st.conn()).list().await)
}

async fn task_get(State(st): State<WebState>, user: User, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    user.need("tasks:view")?;
    ok(TaskRepo(st.conn()).get(&id).await)
}

async fn task_create(State(st): State<WebState>, user: User, Json(input): Json<TaskInput>) -> ApiResult<Json<Value>> {
    user.need("tasks:write")?;
    let name = input.name.clone();
    audited(&user, "web.task.create", json!({ "name": name }), TaskRepo(st.conn()).create(input).await)
}

async fn task_update(State(st): State<WebState>, user: User, Path(id): Path<String>, Json(input): Json<TaskInput>) -> ApiResult<Json<Value>> {
    user.need("tasks:write")?;
    audited(&user, "web.task.update", json!({ "id": id, "name": input.name.clone() }), TaskRepo(st.conn()).update(&id, input).await)
}

async fn task_delete(State(st): State<WebState>, user: User, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    user.need("tasks:delete")?;
    audited(&user, "web.task.delete", json!({ "id": id }), TaskRepo(st.conn()).delete(&id).await)
}

async fn task_enabled(State(st): State<WebState>, user: User, Path(id): Path<String>, Json(b): Json<Enabled>) -> ApiResult<Json<Value>> {
    user.need("tasks:write")?;
    audited(&user, "web.task.enabled", json!({ "id": id, "enabled": b.enabled }), TaskRepo(st.conn()).set_enabled(&id, b.enabled).await)
}

async fn task_run(State(st): State<WebState>, user: User, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    user.need("tasks:run")?;
    let conn = st.conn().clone();
    let r = detached(async move {
        let task = TaskRepo(&conn).get(&id).await?;
        let entry = scheduler::run_and_record(&conn, &task, &WebHooks).await?;
        let (c2, e2) = (conn.clone(), entry.clone());
        tokio::spawn(async move { scheduler::run_task_syncs(&c2, &e2, &WebHooks).await });
        Ok(entry)
    })
    .await;
    let target = r.as_ref().map(|e| json!({ "id": e.task_id, "name": e.task_name, "status": e.status.as_str() })).unwrap_or(Value::Null);
    audited(&user, "web.task.run", target, r)
}

#[derive(Deserialize)]
struct HistoryQ {
    limit: Option<u32>,
    task: Option<String>,
}

async fn history(State(st): State<WebState>, user: User, Query(q): Query<HistoryQ>) -> ApiResult<Json<Value>> {
    user.need("history:view")?;
    ok(HistoryRepo(st.conn()).recent(q.limit.unwrap_or(200).min(5000), q.task.as_deref()).await)
}

// ─── Backups ───

async fn backups(State(st): State<WebState>, user: User) -> ApiResult<Json<Value>> {
    user.need("backups:view")?;
    ok(BackupRepo(st.conn()).list().await.map(|l| l.into_iter().map(BackupProfileView::from).collect::<Vec<_>>()))
}

async fn backup_history(State(st): State<WebState>, user: User, Query(q): Query<Limit>) -> ApiResult<Json<Value>> {
    user.need("backups:view")?;
    ok(BackupRepo(st.conn()).history(q.limit.unwrap_or(200).min(2000)).await)
}

/// Com os caminhos configurados na janela, como o comando `backup_tools`
/// (antes procurava só nos lugares padrão e dizia "ausente" para quem
/// configurou o caminho à mão).
async fn backup_tools(State(st): State<WebState>, user: User) -> ApiResult<Json<Value>> {
    user.need("backups:view")?;
    tools_view(&st).await
}

/// O que o serviço acha com a configuração atual.
pub(crate) async fn tools_view(st: &WebState) -> ApiResult<Json<Value>> {
    let c = backup::tools::load(st.conn()).await?.paths();
    let s = |p: Option<std::path::PathBuf>| p.map(|p| p.display().to_string());
    Ok(Json(json!({
        "mysqldump": s(backup::mysql::find_mysqldump(c.mysqldump.as_deref())),
        "sqlpackage": s(backup::sqlserver::find_sqlpackage(c.sqlpackage.as_deref())),
        "sevenZip": s(backup::compress::find_7z(c.seven_zip.as_deref())),
    })))
}

#[derive(Deserialize)]
struct StatsQ {
    profile: Option<String>,
}

async fn backup_stats(State(st): State<WebState>, user: User, Query(q): Query<StatsQ>) -> ApiResult<Json<Value>> {
    user.need("backups:view")?;
    ok(BackupRepo(st.conn()).stats(q.profile.as_deref()).await)
}

async fn backup_create(State(st): State<WebState>, user: User, Json(input): Json<BackupProfileInput>) -> ApiResult<Json<Value>> {
    user.need("backups:write")?;
    let name = input.name.clone();
    audited(&user, "web.backup.create", json!({ "name": name }), BackupRepo(st.conn()).create(input).await.map(BackupProfileView::from))
}

async fn backup_update(State(st): State<WebState>, user: User, Path(id): Path<String>, Json(input): Json<BackupProfileInput>) -> ApiResult<Json<Value>> {
    user.need("backups:write")?;
    let repo = BackupRepo(st.conn());
    let stored = repo.get(&id).await?;
    if !user.full && retarget::backup_needs_password(&stored, &input) {
        user.audit("web.backup.update", json!({ "id": id, "error": "web.passwordRequired" }), "denied");
        return Err(ApiError::password_required());
    }
    audited(&user, "web.backup.update", json!({ "id": id, "name": input.name.clone() }), repo.update(&id, input).await.map(BackupProfileView::from))
}

async fn backup_delete(State(st): State<WebState>, user: User, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    user.need("backups:delete")?;
    audited(&user, "web.backup.delete", json!({ "id": id }), BackupRepo(st.conn()).delete(&id).await)
}

async fn backup_enabled(State(st): State<WebState>, user: User, Path(id): Path<String>, Json(b): Json<Enabled>) -> ApiResult<Json<Value>> {
    user.need("backups:write")?;
    audited(&user, "web.backup.enabled", json!({ "id": id, "enabled": b.enabled }), BackupRepo(st.conn()).set_enabled(&id, b.enabled).await.map(BackupProfileView::from))
}

async fn backup_run(State(st): State<WebState>, user: User, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    user.need("backups:run")?;
    let conn = st.conn().clone();
    let id2 = id.clone();
    let r = detached(async move {
        let profile = BackupRepo(&conn).get(&id2).await?;
        // Os mesmos caminhos do agendador: "executar agora" pela web não pode
        // usar outro mysqldump que o backup agendado.
        let tools = backup::tools::load(&conn).await.unwrap_or_default().paths();
        scheduler::run_backup_and_record(&conn, &profile, &tools, &WebHooks).await
    })
    .await;
    audited(&user, "web.backup.run", json!({ "id": id }), r)
}

/// Mesmo formato do formulário da janela.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConnBody {
    conn: ConnectionInput,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConnectionInput {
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

/// Senha do formulário, ou a guardada — esta só para o MESMO servidor do
/// perfil (senão "testar conexão" entregaria a senha a um host qualquer).
async fn connection(st: &WebState, user: &User, c: ConnectionInput) -> ApiResult<backup::Connection> {
    let password = match (c.password, c.profile_id) {
        (Some(p), _) => p,
        (None, Some(id)) => {
            let stored = BackupRepo(st.conn()).get(&id).await?;
            if !user.full && !stored.password.is_empty() && !retarget::same_db_server(&stored, c.engine, &c.host, c.port, &c.user) {
                return Err(ApiError::password_required());
            }
            kyrios_core::secrets::unprotect(&stored.password)?
        }
        (None, None) => String::new(),
    };
    Ok(backup::Connection { engine: c.engine, host: c.host.trim().into(), port: c.port.unwrap_or(c.engine.default_port()), user: c.user.trim().into(), password, encrypt: c.encrypt })
}

fn conn_err(msg: String) -> kyrios_core::Error {
    kyrios_core::Error::BackupConnection(msg)
}

/// Testar e listar abrem conexão a partir do servidor: pedem `write`, não só
/// `view` (no Electron bastava ver), porque servem de sonda para a rede interna.
async fn backup_test_connection(State(st): State<WebState>, user: User, Json(b): Json<ConnBody>) -> ApiResult<Json<Value>> {
    user.need("backups:write")?;
    let host = b.conn.host.clone();
    let c = connection(&st, &user, b.conn).await?;
    let r = match c.engine {
        Engine::Mysql => match backup::mysql::find_mysql_client(None) {
            Some(client) => backup::mysql::test_connection(&client, &c).await.map_err(conn_err),
            None => Err(conn_err("tool.mysqlMissing".into())),
        },
        Engine::Sqlserver => backup::sqlserver::test_connection(&c).await.map_err(conn_err),
    };
    audited(&user, "web.backup.testConnection", json!({ "host": host }), r)
}

async fn backup_databases(State(st): State<WebState>, user: User, Json(b): Json<ConnBody>) -> ApiResult<Json<Value>> {
    user.need("backups:write")?;
    let c = connection(&st, &user, b.conn).await?;
    ok(match c.engine {
        Engine::Mysql => match backup::mysql::find_mysql_client(None) {
            Some(client) => backup::mysql::list_databases(&client, &c).await.map_err(conn_err),
            None => Err(conn_err("tool.mysqlMissing".into())),
        },
        Engine::Sqlserver => backup::sqlserver::list_databases(&c).await.map_err(conn_err),
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TargetBody {
    target: TargetInput,
    profile_id: Option<String>,
}

async fn backup_test_target(State(st): State<WebState>, user: User, Json(b): Json<TargetBody>) -> ApiResult<Json<Value>> {
    user.need("backups:write")?;
    let target = b.target;
    let stored = match b.profile_id {
        Some(id) => BackupRepo(st.conn()).get(&id).await?.targets.into_iter().find(|t| Some(&t.id) == target.id.as_ref()),
        None => None,
    };
    let password = match (&target.password, &stored) {
        (Some(p), _) => p.clone(),
        (None, Some(t)) => {
            if !user.full && !t.password.is_empty() && !retarget::same_target(t, &target) {
                return Err(ApiError::password_required());
            }
            kyrios_core::secrets::unprotect(&t.password)?
        }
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
    let host = t.host.clone();
    let r = backup::upload::test(&t, &password).await.map_err(conn_err).map(|(detail, learned)| json!({ "detail": detail, "hostKey": learned.host_key.or(t.host_key.clone()) }));
    audited(&user, "web.backup.testTarget", json!({ "host": host }), r)
}

// ─── Retenção ───

async fn memory_config(State(st): State<WebState>, user: User) -> ApiResult<Json<Value>> {
    user.need("memory:view")?;
    ok(kyrios_core::memory::load(st.conn()).await)
}

async fn memory_save(State(st): State<WebState>, user: User, Json(cfg): Json<kyrios_core::memory::MemoryConfig>) -> ApiResult<Json<Value>> {
    user.need("memory:write")?;
    let detail = json!({ "enabled": cfg.enabled, "trigger": cfg.trigger });
    audited(&user, "web.memory.config", detail, kyrios_core::memory::save(st.conn(), cfg).await)
}

async fn memory_status(State(st): State<WebState>, user: User) -> ApiResult<Json<Value>> {
    user.need("memory:view")?;
    ok(kyrios_core::memory::status(st.conn()).await)
}

async fn memory_history(State(st): State<WebState>, user: User, Query(q): Query<Limit>) -> ApiResult<Json<Value>> {
    user.need("memory:view")?;
    ok(kyrios_core::memory::history(st.conn(), q.limit.unwrap_or(100)).await)
}

/// Só enfileira: o serviço executa no próximo tique (o painel roda no
/// serviço, mas a limpeza segue o mesmo caminho da janela).
async fn memory_run(State(st): State<WebState>, user: User) -> ApiResult<Json<Value>> {
    user.need("memory:run")?;
    let by = user.origin();
    audited(&user, "web.memory.run", json!({}), kyrios_core::memory::request_run(st.conn(), &by).await)
}

async fn retention(State(st): State<WebState>, user: User) -> ApiResult<Json<Value>> {
    user.need("retention:view")?;
    ok(RetentionRepo(st.conn()).list().await)
}

async fn retention_history(State(st): State<WebState>, user: User, Query(q): Query<Limit>) -> ApiResult<Json<Value>> {
    user.need("retention:view")?;
    ok(RetentionRepo(st.conn()).history(q.limit.unwrap_or(200).min(1000)).await)
}

async fn retention_create(State(st): State<WebState>, user: User, Json(input): Json<RetentionInput>) -> ApiResult<Json<Value>> {
    user.need("retention:write")?;
    audited(&user, "web.retention.create", json!({ "name": input.name.clone() }), RetentionRepo(st.conn()).create(input).await)
}

async fn retention_update(State(st): State<WebState>, user: User, Path(id): Path<String>, Json(input): Json<RetentionInput>) -> ApiResult<Json<Value>> {
    user.need("retention:write")?;
    audited(&user, "web.retention.update", json!({ "id": id, "name": input.name.clone() }), RetentionRepo(st.conn()).update(&id, input).await)
}

async fn retention_delete(State(st): State<WebState>, user: User, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    user.need("retention:delete")?;
    audited(&user, "web.retention.delete", json!({ "id": id }), RetentionRepo(st.conn()).delete(&id).await)
}

async fn retention_enabled(State(st): State<WebState>, user: User, Path(id): Path<String>, Json(b): Json<Enabled>) -> ApiResult<Json<Value>> {
    user.need("retention:write")?;
    audited(&user, "web.retention.enabled", json!({ "id": id, "enabled": b.enabled }), RetentionRepo(st.conn()).set_enabled(&id, b.enabled).await)
}

async fn retention_run(State(st): State<WebState>, user: User, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    user.need("retention:run")?;
    let conn = st.conn().clone();
    let id2 = id.clone();
    let r = detached(async move {
        let p = RetentionRepo(&conn).get(&id2).await?;
        rrepo::run_and_record(&conn, &p).await
    })
    .await;
    audited(&user, "web.retention.run", json!({ "id": id }), r)
}

#[derive(Deserialize)]
struct FolderPolicy {
    folder: String,
    policy: Policy,
}

/// Prévia e análise listam qualquer pasta do servidor: são ajuda do
/// formulário de quem pode gravar, não leitura livre do disco.
async fn retention_preview(user: User, Json(b): Json<FolderPolicy>) -> ApiResult<Json<Value>> {
    user.need("retention:write")?;
    ok(rrepo::preview(&b.folder, &b.policy).await)
}

async fn retention_analyze(user: User, Json(b): Json<FolderPolicy>) -> ApiResult<Json<Value>> {
    user.need("retention:write")?;
    ok(rrepo::analyze_folder(&b.folder, &b.policy).await)
}

// ─── Sincronismo ───

async fn syncs(State(st): State<WebState>, user: User) -> ApiResult<Json<Value>> {
    user.need("sync:view")?;
    ok(SyncRepo(st.conn()).list().await)
}

async fn sync_history(State(st): State<WebState>, user: User, Query(q): Query<Limit>) -> ApiResult<Json<Value>> {
    user.need("sync:view")?;
    ok(SyncRepo(st.conn()).history(q.limit.unwrap_or(200).min(1000)).await)
}

async fn sync_create(State(st): State<WebState>, user: User, Json(input): Json<SyncInput>) -> ApiResult<Json<Value>> {
    user.need("sync:write")?;
    audited(&user, "web.sync.create", json!({ "name": input.name.clone() }), SyncRepo(st.conn()).create(input).await)
}

async fn sync_update(State(st): State<WebState>, user: User, Path(id): Path<String>, Json(input): Json<SyncInput>) -> ApiResult<Json<Value>> {
    user.need("sync:write")?;
    let repo = SyncRepo(st.conn());
    let stored = repo.get(&id).await?;
    if !user.full && retarget::sync_needs_password(&stored, &input) {
        user.audit("web.sync.update", json!({ "id": id, "error": "web.passwordRequired" }), "denied");
        return Err(ApiError::password_required());
    }
    audited(&user, "web.sync.update", json!({ "id": id, "name": input.name.clone() }), repo.update(&id, input).await)
}

async fn sync_delete(State(st): State<WebState>, user: User, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    user.need("sync:delete")?;
    audited(&user, "web.sync.delete", json!({ "id": id }), SyncRepo(st.conn()).delete(&id).await)
}

async fn sync_enabled(State(st): State<WebState>, user: User, Path(id): Path<String>, Json(b): Json<Enabled>) -> ApiResult<Json<Value>> {
    user.need("sync:write")?;
    audited(&user, "web.sync.enabled", json!({ "id": id, "enabled": b.enabled }), SyncRepo(st.conn()).set_enabled(&id, b.enabled).await)
}

async fn sync_run(State(st): State<WebState>, user: User, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    user.need("sync:run")?;
    let conn = st.conn().clone();
    let id2 = id.clone();
    let r = detached(async move {
        let p = SyncRepo(&conn).get(&id2).await?;
        ksync::run::run_and_record(&conn, &p, "manual", &WebHooks).await
    })
    .await;
    audited(&user, "web.sync.run", json!({ "id": id }), r)
}

async fn sync_preview(State(st): State<WebState>, user: User, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    user.need("sync:view")?;
    ok(ksync::run::preview(&SyncRepo(st.conn()).get(&id).await?).await)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DestBody {
    dest: Destination,
    password: Option<String>,
    profile_id: Option<String>,
}

async fn sync_test_destination(State(st): State<WebState>, user: User, Json(b): Json<DestBody>) -> ApiResult<Json<Value>> {
    user.need("sync:write")?;
    let pw = match (b.password, b.profile_id) {
        (Some(p), _) => p,
        (None, Some(id)) => {
            let stored = SyncRepo(st.conn()).get(&id).await?;
            if !user.full && !stored.password.is_empty() && !retarget::same_dest(&stored.dest, &b.dest) {
                return Err(ApiError::password_required());
            }
            kyrios_core::secrets::unprotect(&stored.password)?
        }
        (None, None) => String::new(),
    };
    let label = b.dest.label();
    let r = ksync::dest::test(&b.dest, &pw).await.map_err(kyrios_core::Error::Sync).map(|(detail, learned)| json!({ "detail": detail, "hostKey": learned.host_key.or(b.dest.host_key.clone()) }));
    audited(&user, "web.sync.testDestination", json!({ "dest": label }), r)
}

// ─── Logs ───

#[derive(Deserialize)]
struct LogsQ {
    kind: LogKind,
    days: Option<u32>,
    limit: Option<usize>,
}

async fn logs_read(user: User, Query(q): Query<LogsQ>) -> ApiResult<Json<Value>> {
    user.need("logs:view")?;
    let (days, limit) = (q.days.unwrap_or(7).min(logs::KEEP_DAYS as u32), q.limit.unwrap_or(2000).min(20_000));
    let entries = tokio::task::spawn_blocking(move || logs::read(&logs::log_dir(), q.kind, days, limit, Local::now().date_naive())).await.map_err(crate::error::internal)?;
    ok(Ok(entries))
}

// ─── Rede (Syncthing) ───

async fn net_status(State(st): State<WebState>, user: User) -> ApiResult<Json<Value>> {
    user.need("network:view")?;
    ok(Ok(st.network().status().await))
}

async fn net_daemon(State(st): State<WebState>, user: User, Path(action): Path<String>) -> ApiResult<Json<Value>> {
    user.need("network:run")?;
    let r = match action.as_str() {
        "start" => st.network().start().await,
        "stop" => st.network().stop().await,
        _ => return Err(ApiError::web(StatusCode::NOT_FOUND, "notFound")),
    };
    audited(&user, "web.network.daemon", json!({ "action": action }), r)
}

async fn net_overview(State(st): State<WebState>, user: User) -> ApiResult<Json<Value>> {
    user.need("network:view")?;
    ok(st.network().overview().await)
}

/// Na web a identidade é a da sessão: quem autoriza dispositivo é quem entrou.
async fn net_identity(user: User) -> ApiResult<Json<Value>> {
    user.need("network:view")?;
    Ok(Json(serde_json::to_value(&user.actor).map_err(crate::error::internal)?))
}

async fn net_folders(State(st): State<WebState>, user: User) -> ApiResult<Json<Value>> {
    user.need("network:view")?;
    ok(st.network().folders().await)
}

#[derive(Deserialize)]
struct FolderBody {
    folder: Value,
}

async fn net_save_folder(State(st): State<WebState>, user: User, Json(b): Json<FolderBody>) -> ApiResult<Json<Value>> {
    user.need("network:write")?;
    let id = b.folder.get("id").cloned().unwrap_or(Value::Null);
    audited(&user, "web.network.saveFolder", json!({ "id": id }), st.network().save_folder(&b.folder).await)
}

async fn net_delete_folder(State(st): State<WebState>, user: User, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    user.need("network:write")?;
    audited(&user, "web.network.deleteFolder", json!({ "id": id }), st.network().delete_folder(&id).await)
}

async fn net_rescan(State(st): State<WebState>, user: User, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    user.need("network:run")?;
    audited(&user, "web.network.rescan", json!({ "id": id }), st.network().rescan(&id).await)
}

async fn net_ignores(State(st): State<WebState>, user: User, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    user.need("network:view")?;
    ok(st.network().ignores(&id).await)
}

#[derive(Deserialize)]
struct Lines {
    lines: Vec<String>,
}

async fn net_save_ignores(State(st): State<WebState>, user: User, Path(id): Path<String>, Json(b): Json<Lines>) -> ApiResult<Json<Value>> {
    user.need("network:write")?;
    audited(&user, "web.network.saveIgnores", json!({ "id": id }), st.network().save_ignores(&id, &b.lines).await)
}

async fn net_devices(State(st): State<WebState>, user: User) -> ApiResult<Json<Value>> {
    user.need("network:view")?;
    ok(st.network().devices().await)
}

#[derive(Deserialize)]
struct NameBody {
    name: String,
}

async fn net_authorize(State(st): State<WebState>, user: User, Path(id): Path<String>, Json(b): Json<NameBody>) -> ApiResult<Json<Value>> {
    user.need("network:write")?;
    let actor = user.actor.as_ref().ok_or_else(|| kyrios_core::Error::Network("network.loginRequired".into()))?;
    let r = st.network().authorize(&id, &b.name, actor).await;
    audited(&user, "web.network.authorize", json!({ "deviceId": id }), r)
}

async fn net_revoke(State(st): State<WebState>, user: User, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    user.need("network:write")?;
    let r = st.network().revoke(&id, user.actor.as_ref()).await;
    audited(&user, "web.network.revoke", json!({ "deviceId": id }), r)
}

// ─── Rede, fase 2: instâncias, pré/pós, compactação ───

async fn net_resume(State(st): State<WebState>, user: User, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    user.need("network:run")?;
    audited(&user, "web.network.resume", json!({ "id": id }), st.network().resume_folder(&id).await)
}

/// Compactar apaga os originais depois do container conferido; restaurar
/// grava de volta na pasta. Os dois são execução, como o rescan.
async fn net_compress(State(st): State<WebState>, user: User, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    user.need("network:run")?;
    let (st2, id2) = (st.clone(), id.clone());
    let r = detached(async move { st2.network().compress_folder(&id2).await }).await;
    audited(&user, "web.network.compress", json!({ "id": id }), r)
}

async fn net_restore(State(st): State<WebState>, user: User, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    user.need("network:run")?;
    let (st2, id2) = (st.clone(), id.clone());
    let r = detached(async move { st2.network().restore_folder(&id2).await }).await;
    audited(&user, "web.network.restore", json!({ "id": id }), r)
}

async fn net_hooks(State(st): State<WebState>, user: User) -> ApiResult<Json<Value>> {
    user.need("network:view")?;
    ok(st.network().folder_hooks().await)
}

/// Pré/pós referenciam tarefas que o serviço executa a cada sincronismo.
/// Trocar qual tarefa roda é decidir execução: além de `network:write`, pede
/// `tasks:run` — mas só quando a tarefa muda, para quem cuida só da
/// compactação continuar podendo salvar.
async fn net_save_hooks(State(st): State<WebState>, user: User, Path(id): Path<String>, Json(b): Json<HooksBody>) -> ApiResult<Json<Value>> {
    user.need("network:write")?;
    let stored = st.network().folder_hooks().await?.remove(&id).unwrap_or_default();
    let changed = |new: &str, old: &str| !new.trim().is_empty() && new.trim() != old;
    if changed(&b.hooks.pre_task_id, &stored.pre_task_id) || changed(&b.hooks.post_task_id, &stored.post_task_id) {
        user.need("tasks:run")?;
    }
    let detail = json!({ "id": id, "pre": b.hooks.pre_task_id.trim(), "post": b.hooks.post_task_id.trim(), "compression": b.hooks.compression.mode });
    audited(&user, "web.network.saveHooks", detail, st.network().save_folder_hooks(&id, &b.hooks).await)
}

#[derive(Deserialize)]
struct HooksBody {
    hooks: kyrios_core::syncthing::hooks::FolderHooks,
}

async fn net_instances(State(st): State<WebState>, user: User) -> ApiResult<Json<Value>> {
    user.need("network:view")?;
    ok(st.network().instances().await)
}

async fn net_create_instance(State(st): State<WebState>, user: User, Json(b): Json<NameBody>) -> ApiResult<Json<Value>> {
    user.need("network:write")?;
    let name = b.name.clone();
    audited(&user, "web.network.createInstance", json!({ "name": name }), st.network().create_instance(&b.name).await)
}

/// Remover para o daemon e tira a instância da lista (o home fica no disco):
/// é exclusão, pede `network:delete` (no Electron bastava `write`).
async fn net_remove_instance(State(st): State<WebState>, user: User, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    user.need("network:delete")?;
    audited(&user, "web.network.removeInstance", json!({ "id": id }), st.network().remove_instance(&id).await)
}

async fn net_instance_daemon(State(st): State<WebState>, user: User, Path((id, action)): Path<(String, String)>) -> ApiResult<Json<Value>> {
    user.need("network:run")?;
    let r = match action.as_str() {
        "start" => st.network().start_instance(&id).await,
        "stop" => st.network().stop_instance(&id).await,
        _ => return Err(ApiError::web(StatusCode::NOT_FOUND, "notFound")),
    };
    audited(&user, "web.network.instanceDaemon", json!({ "id": id, "action": action }), r)
}

// ─── Serviços NSSM (só leitura) ───

async fn services_list(user: User) -> ApiResult<Json<Value>> {
    user.need("services:view")?;
    use kyrios_core::nssm::{self, Nssm};
    // Quem hospeda o painel costuma ser o serviço (LocalSystem): só o nssm
    // que nenhum usuário comum pode ter plantado.
    let path = nssm::find_trusted()?;
    ok(Nssm { path }.list().await)
}

async fn services_status(user: User) -> ApiResult<Response> {
    user.need("services:view")?;
    use kyrios_core::nssm::{self, Nssm, NssmStatus};
    let s = match nssm::find_trusted().ok() {
        Some(path) => {
            let version = Nssm { path: path.clone() }.version().await;
            NssmStatus { installed: true, path: Some(path), version }
        }
        None => NssmStatus { installed: false, path: None, version: String::new() },
    };
    Ok(Json(s).into_response())
}
