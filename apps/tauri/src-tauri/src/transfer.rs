//! Exportar/importar por arquivo. O caminho vem SEMPRE do diálogo nativo,
//! aberto aqui no Rust: a janela nunca manda um caminho para gravar ou ler,
//! então nenhum comando vira "escreva/leia qualquer arquivo".

use std::path::PathBuf;

use kyrios_core::transfer::{self, BackupImport, HistoryFormat, TaskImport, MAX_IMPORT_BYTES};
use kyrios_core::{Error, Result};
use serde::Serialize;
use tauri::{AppHandle, State};
use tauri_plugin_dialog::DialogExt;

use crate::AppState;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportDone {
    path: String,
    count: usize,
}

fn io(e: impl std::fmt::Display) -> Error {
    Error::Io(std::io::Error::other(e.to_string()))
}

/// `None` = cancelado.
async fn pick_save(app: &AppHandle, default_name: String, filter: (&'static str, &'static str)) -> Result<Option<PathBuf>> {
    let app = app.clone();
    let picked = tauri::async_runtime::spawn_blocking(move || app.dialog().file().set_file_name(default_name).add_filter(filter.0, &[filter.1]).blocking_save_file())
        .await
        .map_err(io)?;
    picked.map(|p| p.into_path().map_err(io)).transpose()
}

async fn pick_open(app: &AppHandle) -> Result<Option<PathBuf>> {
    let app = app.clone();
    let picked = tauri::async_runtime::spawn_blocking(move || app.dialog().file().add_filter("JSON", &["json"]).blocking_pick_file())
        .await
        .map_err(io)?;
    picked.map(|p| p.into_path().map_err(io)).transpose()
}

fn read_import(path: &PathBuf) -> Result<String> {
    if std::fs::metadata(path)?.len() > MAX_IMPORT_BYTES {
        return Err(Error::Validation("importTooLarge".into()));
    }
    // Arquivo que não é UTF-8 não é exportação nossa nem do Electron.
    String::from_utf8(std::fs::read(path)?).map_err(|_| Error::Validation("importFile".into()))
}

/// Nome de arquivo sugerido a partir do nome do perfil, sem nada que o
/// Windows recuse.
fn file_safe(name: &str) -> String {
    let s: String = name.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '-' }).collect();
    let s = s.trim_matches('-');
    if s.is_empty() { "perfil".into() } else { s.chars().take(60).collect() }
}

fn stamp() -> String {
    chrono::Local::now().format("%Y%m%d-%H%M").to_string()
}

#[tauri::command]
pub async fn export_tasks(app: AppHandle, state: State<'_, AppState>, ids: Option<Vec<String>>) -> Result<Option<ExportDone>> {
    let (json, count) = transfer::export_tasks(state.db.conn(), ids.as_deref()).await?;
    let Some(path) = pick_save(&app, format!("kyrios-tarefas-{}.json", stamp()), ("JSON", "json")).await? else { return Ok(None) };
    std::fs::write(&path, json)?;
    tracing::info!(target: "audit", count, path = %path.display(), "tarefas exportadas");
    Ok(Some(ExportDone { path: path.display().to_string(), count }))
}

#[tauri::command]
pub async fn import_tasks(app: AppHandle, state: State<'_, AppState>) -> Result<Option<TaskImport>> {
    let Some(path) = pick_open(&app).await? else { return Ok(None) };
    let report = transfer::import_tasks(state.db.conn(), &read_import(&path)?).await?;
    tracing::info!(target: "audit", imported = report.imported.len(), rejected = report.errors.len(), path = %path.display(), "importação de tarefas");
    Ok(Some(report))
}

#[tauri::command]
pub async fn export_backup_profile(app: AppHandle, state: State<'_, AppState>, id: String) -> Result<Option<ExportDone>> {
    let (json, name) = transfer::export_backup_profile(state.db.conn(), &id).await?;
    let Some(path) = pick_save(&app, format!("kyrios-backup-{}.json", file_safe(&name)), ("JSON", "json")).await? else { return Ok(None) };
    std::fs::write(&path, json)?;
    tracing::info!(target: "audit", profile = %name, path = %path.display(), "perfil de backup exportado (sem senhas)");
    Ok(Some(ExportDone { path: path.display().to_string(), count: 1 }))
}

#[tauri::command]
pub async fn import_backup_profile(app: AppHandle, state: State<'_, AppState>) -> Result<Option<BackupImport>> {
    let Some(path) = pick_open(&app).await? else { return Ok(None) };
    let report = transfer::import_backup_profile(state.db.conn(), &read_import(&path)?).await?;
    tracing::info!(target: "audit", profile = %report.name, path = %path.display(), "perfil de backup importado");
    Ok(Some(report))
}

#[tauri::command]
pub async fn export_history(app: AppHandle, state: State<'_, AppState>, format: HistoryFormat) -> Result<Option<ExportDone>> {
    let (text, count) = transfer::export_history(state.db.conn(), format).await?;
    let ext = format.extension();
    let filter = match format { HistoryFormat::Csv => ("CSV", "csv"), HistoryFormat::Json => ("JSON", "json") };
    let Some(path) = pick_save(&app, format!("kyrios-historico-{}.{ext}", stamp()), filter).await? else { return Ok(None) };
    std::fs::write(&path, text)?;
    tracing::info!(target: "audit", count, path = %path.display(), "histórico exportado");
    Ok(Some(ExportDone { path: path.display().to_string(), count }))
}

#[cfg(test)]
mod tests {
    use super::file_safe;

    #[test]
    fn nome_de_arquivo_seguro() {
        assert_eq!(file_safe("ERP: produção/..\\x"), "ERP--produção----x");
        assert_eq!(file_safe("///"), "perfil");
    }
}
