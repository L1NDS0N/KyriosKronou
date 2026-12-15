//! Tela "Acesso web" (Configurações). Grava a configuração no banco; quem
//! hospeda o painel (o serviço ou esta janela, conforme o lease) relê em
//! poucos segundos — por isso não há "iniciar/parar servidor" aqui, só ligar
//! e desligar na configuração.

use kyrios_core::Result;
use kyrios_web::access::{self, WebAccess};
use kyrios_web::host::{self, HostStatus};
use kyrios_web::perms;
use serde::Serialize;
use tauri::State;

use crate::AppState;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WebAccessView {
    access: WebAccess,
    /// Estado de quem hospeda; `None` se ninguém publicou há pouco.
    status: Option<HostStatus>,
    screens: &'static [&'static str],
    actions: &'static [&'static str],
}

async fn view(state: &AppState) -> Result<WebAccessView> {
    let conn = state.db.conn();
    let now = chrono::Utc::now().timestamp_millis();
    Ok(WebAccessView {
        access: access::load(conn).await?,
        status: host::read_status(conn).await?.filter(|s| s.is_fresh(now)),
        screens: perms::SCREENS,
        actions: perms::ACTIONS,
    })
}

/// Lê, aplica e grava numa transação (`access::update`: o login pelo painel
/// grava na mesma chave); a mudança vai para a auditoria (quem mexe na janela
/// é o usuário do Windows logado).
async fn change(state: &AppState, what: &str, detail: String, f: impl FnOnce(&mut WebAccess) -> Result<()>) -> Result<WebAccessView> {
    let conn = state.db.conn();
    access::update(conn, f).await?;
    let who = std::env::var("USERNAME").or_else(|_| std::env::var("USER")).unwrap_or_default();
    tracing::info!(target: "audit", action = what, actor = %who, via = "gui", detail = %detail, "acesso web alterado");
    view(state).await
}

#[tauri::command]
pub async fn web_access_get(state: State<'_, AppState>) -> Result<WebAccessView> {
    view(&state).await
}

#[tauri::command]
pub async fn web_access_set_server(state: State<'_, AppState>, enabled: bool, port: u16, bind_all: bool) -> Result<WebAccessView> {
    change(&state, "web.server", format!("enabled={enabled} port={port} bindAll={bind_all}"), |a| a.set_server(enabled, port, bind_all)).await
}

#[tauri::command]
pub async fn web_user_add(state: State<'_, AppState>, login: String) -> Result<WebAccessView> {
    change(&state, "web.user.add", login.clone(), |a| a.add_user(&login)).await
}

#[tauri::command]
pub async fn web_user_remove(state: State<'_, AppState>, login: String) -> Result<WebAccessView> {
    change(&state, "web.user.remove", login.clone(), |a| a.remove_user(&login)).await
}

#[tauri::command]
pub async fn web_user_set_scopes(state: State<'_, AppState>, login: String, scopes: Vec<String>) -> Result<WebAccessView> {
    change(&state, "web.user.scopes", format!("{login}: {}", scopes.join(",")), |a| a.set_scopes(&login, &scopes)).await
}
