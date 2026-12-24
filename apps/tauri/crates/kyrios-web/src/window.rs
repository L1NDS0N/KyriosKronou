//! Rotas da janela que não existem no painel web: o que é da máquina ou muda
//! o que o serviço executa. Só o canal local as serve (`local.rs`).
//!
//! O que envolve arquivo de quem está na janela (diálogo, salvar, abrir no
//! Explorer) fica lá, com a conta dela: aqui só passa o conteúdo. O serviço é
//! SYSTEM e não abre caminho que a janela mandou.

use axum::extract::{Path, Query, State};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use chrono::{Local, Utc};
use kyrios_core::backup::{artifacts, repo::BackupRepo, tools};
use kyrios_core::logs::{self, ExportFormat, LogKind};
use kyrios_core::scripts::{self, ScriptType};
use kyrios_core::syncthing::{github::Poll, installer};
use kyrios_core::transfer::{self, HistoryFormat};
use kyrios_core::Error;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::access::{self, WebAccess};
use crate::api::{audited, ok, tools_view};
use crate::error::{internal, ApiResult};
use crate::host;
use crate::perms;
use crate::server::{User, WebState};

pub(crate) fn routes() -> Router<WebState> {
    Router::new()
        .route("/local/me", get(me))
        .route("/local/busy", get(busy))
        .route("/local/tool-config", get(tool_config).put(set_tool_config))
        .route("/local/web-access", get(web_access).put(web_server))
        .route("/local/web-access/users", post(web_user_add))
        .route("/local/web-access/users/{login}", delete(web_user_remove).put(web_user_scopes))
        .route("/local/scripts", get(scripts_dir).post(script_save))
        .route("/local/scripts/read", post(script_read))
        .route("/local/transfer/tasks/export", post(tasks_export))
        .route("/local/transfer/tasks/import", post(tasks_import))
        .route("/local/transfer/history", post(history_export))
        .route("/local/transfer/backups/import", post(backup_import))
        .route("/local/transfer/backups/{id}/export", post(backup_export))
        .route("/local/backups/{id}/folder", get(backup_folder))
        .route("/local/backups/{id}/artifact", get(backup_artifact))
        .route("/local/logs/export", post(logs_export))
        .route("/local/network/login/start", post(login_start))
        .route("/local/network/login/poll", post(login_poll))
        .route("/local/network/logout", post(logout))
        .route("/local/network/install-result", post(install_result))
}

async fn me(user: User) -> Json<Value> {
    Json(json!({ "name": user.name, "full": user.full, "scopes": user.scopes }))
}

/// Quantas execuções há agora, de qualquer tipo, sem dizer quais: o
/// atualizador para o serviço e não pode começar no meio de uma.
async fn busy(State(st): State<WebState>, _user: User) -> ApiResult<Json<Value>> {
    let live = kyrios_core::runs::active(st.conn()).await?.len();
    Ok(Json(json!(live.max(kyrios_core::scheduler::running_work()))))
}

// ─── Ferramentas de backup: o serviço executa o que estiver aqui ───

async fn tool_config(State(st): State<WebState>, user: User) -> ApiResult<Json<Value>> {
    user.need("backups:view")?;
    ok(tools::load(st.conn()).await)
}

async fn set_tool_config(State(st): State<WebState>, user: User, Json(c): Json<tools::ToolConfig>) -> ApiResult<Json<Value>> {
    user.need_full()?;
    let r = tools::save(st.conn(), &c).await;
    let _ = audited(&user, "web.backup.toolConfig", json!(c), r)?;
    tools_view(&st).await
}

// ─── Acesso web: quem entra no painel, e se ele abre para a rede ───

async fn access_view(st: &WebState) -> ApiResult<Json<Value>> {
    let now = Utc::now().timestamp_millis();
    Ok(Json(json!({
        "access": access::load(st.conn()).await?,
        "status": host::read_status(st.conn()).await?.filter(|s| s.is_fresh(now)),
        "screens": perms::SCREENS,
        "actions": perms::ACTIONS,
    })))
}

async fn change_access(st: &WebState, user: &User, action: &str, detail: Value, f: impl FnOnce(&mut WebAccess) -> kyrios_core::Result<()>) -> ApiResult<Json<Value>> {
    user.need_full()?;
    let _ = audited(user, action, detail, access::update(st.conn(), f).await)?;
    access_view(st).await
}

async fn web_access(State(st): State<WebState>, user: User) -> ApiResult<Json<Value>> {
    user.need_full()?;
    access_view(&st).await
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ServerBody {
    enabled: bool,
    port: u16,
    bind_all: bool,
}

async fn web_server(State(st): State<WebState>, user: User, Json(b): Json<ServerBody>) -> ApiResult<Json<Value>> {
    let detail = json!({ "enabled": b.enabled, "port": b.port, "bindAll": b.bind_all });
    change_access(&st, &user, "web.access.server", detail, |a| a.set_server(b.enabled, b.port, b.bind_all)).await
}

#[derive(Deserialize)]
struct LoginBody {
    login: String,
}

async fn web_user_add(State(st): State<WebState>, user: User, Json(b): Json<LoginBody>) -> ApiResult<Json<Value>> {
    change_access(&st, &user, "web.access.userAdd", json!({ "login": b.login }), |a| a.add_user(&b.login)).await
}

async fn web_user_remove(State(st): State<WebState>, user: User, Path(login): Path<String>) -> ApiResult<Json<Value>> {
    change_access(&st, &user, "web.access.userRemove", json!({ "login": login }), |a| a.remove_user(&login)).await
}

#[derive(Deserialize)]
struct ScopesBody {
    scopes: Vec<String>,
}

async fn web_user_scopes(State(st): State<WebState>, user: User, Path(login): Path<String>, Json(b): Json<ScopesBody>) -> ApiResult<Json<Value>> {
    change_access(&st, &user, "web.access.userScopes", json!({ "login": login, "scopes": b.scopes }), |a| a.set_scopes(&login, &b.scopes)).await
}

// ─── Scripts ───

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> ApiResult<T> {
    tokio::task::spawn_blocking(f).await.map_err(internal)
}

async fn scripts_dir(user: User) -> ApiResult<Json<Value>> {
    user.need("scripts:view")?;
    let dir = scripts::scripts_dir();
    std::fs::create_dir_all(&dir).map_err(Error::Io)?;
    Ok(Json(json!(dir.display().to_string())))
}

#[derive(Deserialize)]
struct PathBody {
    path: String,
}

/// Só a pasta de scripts. Um script de outro lugar a janela lê sozinha, com a
/// conta de quem está nela: daqui sairia o que só o SYSTEM pode ler.
async fn script_read(user: User, Json(b): Json<PathBody>) -> ApiResult<Json<Value>> {
    user.need("scripts:view")?;
    ok(blocking(move || if scripts::in_scripts_dir(&b.path) { scripts::read(&b.path) } else { Err(Error::Files("script.elsewhere".into())) }).await?)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ScriptBody {
    name: String,
    script_type: ScriptType,
    content: String,
}

async fn script_save(user: User, Json(b): Json<ScriptBody>) -> ApiResult<Json<Value>> {
    user.need("scripts:write")?;
    let name = b.name.clone();
    let r = blocking(move || scripts::save(&scripts::scripts_dir(), &b.name, b.script_type, &b.content)).await?;
    audited(&user, "web.script.save", json!({ "name": name }), r)
}

// ─── Exportar e importar: o arquivo é da janela ───

#[derive(Deserialize)]
struct IdsBody {
    ids: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct TextBody {
    text: String,
}

async fn tasks_export(State(st): State<WebState>, user: User, Json(b): Json<IdsBody>) -> ApiResult<Json<Value>> {
    user.need("tasks:view")?;
    let r = transfer::export_tasks(st.conn(), b.ids.as_deref()).await.map(|(text, count)| json!({ "text": text, "count": count }));
    audited(&user, "web.transfer.exportTasks", Value::Null, r)
}

async fn tasks_import(State(st): State<WebState>, user: User, Json(b): Json<TextBody>) -> ApiResult<Json<Value>> {
    user.need("tasks:write")?;
    audited(&user, "web.transfer.importTasks", Value::Null, transfer::import_tasks(st.conn(), &b.text).await)
}

async fn backup_export(State(st): State<WebState>, user: User, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    user.need("backups:view")?;
    let r = transfer::export_backup_profile(st.conn(), &id).await.map(|(text, name)| json!({ "text": text, "name": name }));
    audited(&user, "web.transfer.exportBackup", json!({ "id": id }), r)
}

async fn backup_import(State(st): State<WebState>, user: User, Json(b): Json<TextBody>) -> ApiResult<Json<Value>> {
    user.need("backups:write")?;
    audited(&user, "web.transfer.importBackup", Value::Null, transfer::import_backup_profile(st.conn(), &b.text).await)
}

#[derive(Deserialize)]
struct FormatBody {
    format: HistoryFormat,
}

async fn history_export(State(st): State<WebState>, user: User, Json(b): Json<FormatBody>) -> ApiResult<Json<Value>> {
    user.need("history:view")?;
    let r = transfer::export_history(st.conn(), b.format).await.map(|(text, count)| json!({ "text": text, "count": count }));
    audited(&user, "web.transfer.exportHistory", Value::Null, r)
}

#[derive(Deserialize)]
struct LogsBody {
    kind: LogKind,
    format: ExportFormat,
    days: Option<u32>,
}

async fn logs_export(user: User, Json(b): Json<LogsBody>) -> ApiResult<Json<Value>> {
    user.need("logs:view")?;
    let days = b.days.unwrap_or(7).min(logs::KEEP_DAYS as u32);
    let r = blocking(move || logs::render(&logs::read(&logs::log_dir(), b.kind, days, usize::MAX, Local::now().date_naive()), b.format)).await?;
    audited(&user, "web.logs.export", json!({ "kind": b.kind, "days": days }), r.map(|text| json!({ "text": text })))
}

// ─── Arquivos de backup: aqui só se acha; quem abre é a janela ───

async fn profile_of(st: &WebState, id: &str) -> ApiResult<kyrios_core::backup::BackupProfile> {
    Ok(BackupRepo(st.conn()).get(id.trim()).await.map_err(|_| Error::Files("artifact.profileMissing".into()))?)
}

async fn backup_folder(State(st): State<WebState>, user: User, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    user.need("backups:view")?;
    let p = profile_of(&st, &id).await?;
    let folder = blocking(move || artifacts::resolve_folder(&p)).await?.map_err(|c| Error::Files(c.into()))?;
    Ok(Json(json!({ "path": folder.display().to_string(), "folder": folder.display().to_string(), "fileName": null })))
}

#[derive(Deserialize)]
struct NameQ {
    name: String,
}

async fn backup_artifact(State(st): State<WebState>, user: User, Path(id): Path<String>, Query(q): Query<NameQ>) -> ApiResult<Json<Value>> {
    user.need("backups:view")?;
    let p = profile_of(&st, &id).await?;
    let a = blocking(move || artifacts::find_artifact(&p, &q.name)).await?.map_err(|c| Error::Files(c.into()))?;
    Ok(Json(json!({ "path": a.file_path.display().to_string(), "folder": a.folder.display().to_string(), "fileName": a.file_name })))
}

// ─── Conta GitHub da tela Rede, por conta do Windows ───

async fn login_start(State(st): State<WebState>, user: User) -> ApiResult<Json<Value>> {
    user.need("network:view")?;
    ok(st.identity().start().await)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PollBody {
    device_code: String,
}

async fn login_poll(State(st): State<WebState>, user: User, Json(b): Json<PollBody>) -> ApiResult<Json<Value>> {
    user.need("network:view")?;
    let p = st.identity().poll(&b.device_code).await?;
    if let Poll::Done { actor } = &p {
        st.accounts().insert(user.sid.clone(), actor.clone());
        user.audit("web.network.login", json!({ "github": actor.label() }), "success");
    }
    ok(Ok(p))
}

async fn logout(State(st): State<WebState>, user: User) -> Json<Value> {
    if let Some(old) = st.accounts().remove(&user.sid) {
        user.audit("web.network.logout", json!({ "github": old.label() }), "success");
    }
    Json(Value::Null)
}

/// O motivo que o instalador elevado deixou na pasta de dados, que a conta da
/// janela pode não ler. `null` = não deixou nada.
async fn install_result(State(st): State<WebState>, user: User) -> ApiResult<Json<Value>> {
    user.need("network:write")?;
    let r = installer::take_result();
    st.network().daemon.forget_detection().await;
    Ok(Json(match r {
        None => Value::Null,
        Some(Ok(version)) => json!({ "version": version }),
        Some(Err(code)) => json!({ "error": code }),
    }))
}

#[cfg(test)]
mod tests {
    /// As rotas daqui não podem repetir as do painel: o axum só acusa ao
    /// montar as duas juntas, no serviço.
    #[test]
    fn rotas_nao_colidem_com_as_do_painel() {
        let _ = crate::api::routes().merge(super::routes());
    }
}
