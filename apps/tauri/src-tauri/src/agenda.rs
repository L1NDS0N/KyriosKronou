//! Comandos do calendário e do aviso de conflito de agenda. A conta toda é
//! do `kyrios_core::schedule`; aqui só se lê o banco e devolve.

use chrono::{DateTime, Local, Utc};
use kyrios_core::schedule::advisor::{self, Advice, Exclude, PendingSchedule};
use kyrios_core::schedule::calendar::{self, Calendar};
use kyrios_core::schedule::collect_sources;
use kyrios_core::Result;
use tauri::State;

use crate::AppState;

#[tauri::command]
pub async fn get_calendar(state: State<'_, AppState>, from: DateTime<Utc>, to: DateTime<Utc>, include_disabled: Option<bool>) -> Result<Calendar> {
    calendar::build(state.db.conn(), from, to, include_disabled.unwrap_or(false)).await
}

/// `exclude`: o item em edição. `pending`: itens ainda não salvos que também
/// contam (as linhas anteriores da criação em lote).
#[tauri::command]
pub async fn check_schedule_conflicts(state: State<'_, AppState>, expression: String, exclude: Option<Exclude>, pending: Option<Vec<PendingSchedule>>) -> Result<Advice> {
    let sources = collect_sources(state.db.conn()).await?;
    // Um lote colado enorme não pode travar o comando.
    let pending: Vec<_> = pending.unwrap_or_default().into_iter().take(200).collect();
    advisor::advise(&expression, &sources, &pending, exclude.as_ref(), Local::now())
}
