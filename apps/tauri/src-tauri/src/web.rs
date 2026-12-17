//! Allowlist do painel web, editada no app. O serviço é quem serve o painel.

use kyrios_core::Result;
use kyrios_web::access::{self, WebAccess};
use tauri::State;

use crate::AppState;

#[tauri::command]
pub async fn web_access_get(state: State<'_, AppState>) -> Result<WebAccess> {
    access::load(state.db.conn()).await
}

#[tauri::command]
pub async fn web_access_save(state: State<'_, AppState>, access: WebAccess) -> Result<WebAccess> {
    let conn = state.db.conn();
    let prev = access::load(conn).await?;
    let next = access::normalize(&prev, access)?;
    access::save(conn, &next).await?;
    // Quem pode entrar é decisão de segurança: fica na auditoria (sem os escopos de cada um).
    let logins: Vec<&str> = next.users.iter().map(|u| u.login.as_str()).collect();
    tracing::info!(target: "audit", enabled = next.enabled, bind_all = next.bind_all, port = next.port, users = ?logins, user = %std::env::var("USERNAME").unwrap_or_default(), via = "gui", "allowlist do painel web alterada");
    Ok(next)
}
