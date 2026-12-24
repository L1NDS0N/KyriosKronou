//! Exportar/importar por arquivo. O caminho vem SEMPRE do diálogo nativo,
//! aberto aqui no Rust: a janela nunca manda um caminho para gravar ou ler,
//! então nenhum comando vira "escreva/leia qualquer arquivo". No modo serviço
//! vale o mesmo: o arquivo é da conta desta janela e só o conteúdo vai e vem.

use std::path::PathBuf;

use kyrios_core::transfer::{self, HistoryFormat, MAX_IMPORT_BYTES};
use kyrios_core::{Error, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tauri::AppHandle;
use tauri_plugin_dialog::DialogExt;

use crate::backend::{fetch, of, request, segment, AppResult, Backend};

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

/// Conteúdo pronto para salvar, montado aqui ou pelo serviço.
#[derive(Deserialize)]
struct Content {
    text: String,
    #[serde(default)]
    count: usize,
    #[serde(default)]
    name: String,
}

fn to_value(v: impl Serialize) -> AppResult<Value> {
    Ok(serde_json::to_value(v).map_err(Error::from)?)
}

#[tauri::command]
pub async fn export_tasks(app: AppHandle, ids: Option<Vec<String>>) -> AppResult<Option<ExportDone>> {
    let c = match of(&app) {
        Backend::Direct(conn) => {
            let (text, count) = transfer::export_tasks(&conn, ids.as_deref()).await?;
            Content { text, count, name: String::new() }
        }
        Backend::Service(c) => fetch(&c, "POST", "/local/transfer/tasks/export", Some(&json!({ "ids": ids }))).await?,
    };
    let Some(path) = pick_save(&app, format!("kyrios-tarefas-{}.json", stamp()), ("JSON", "json")).await? else { return Ok(None) };
    std::fs::write(&path, c.text)?;
    tracing::info!(target: "audit", count = c.count, path = %path.display(), "tarefas exportadas");
    Ok(Some(ExportDone { path: path.display().to_string(), count: c.count }))
}

#[tauri::command]
pub async fn import_tasks(app: AppHandle) -> AppResult<Option<Value>> {
    let Some(path) = pick_open(&app).await? else { return Ok(None) };
    let text = read_import(&path)?;
    Ok(Some(match of(&app) {
        Backend::Direct(conn) => {
            let report = transfer::import_tasks(&conn, &text).await?;
            tracing::info!(target: "audit", imported = report.imported.len(), rejected = report.errors.len(), path = %path.display(), "importação de tarefas");
            to_value(report)?
        }
        Backend::Service(c) => request(&c, "POST", "/local/transfer/tasks/import", Some(&json!({ "text": text }))).await?,
    }))
}

#[tauri::command]
pub async fn export_backup_profile(app: AppHandle, id: String) -> AppResult<Option<ExportDone>> {
    let c = match of(&app) {
        Backend::Direct(conn) => {
            let (text, name) = transfer::export_backup_profile(&conn, &id).await?;
            Content { text, name, count: 1 }
        }
        Backend::Service(c) => fetch(&c, "POST", &format!("/local/transfer/backups/{}/export", segment(&id)), None).await?,
    };
    let Some(path) = pick_save(&app, format!("kyrios-backup-{}.json", file_safe(&c.name)), ("JSON", "json")).await? else { return Ok(None) };
    std::fs::write(&path, c.text)?;
    tracing::info!(target: "audit", profile = %c.name, path = %path.display(), "perfil de backup exportado (sem senhas)");
    Ok(Some(ExportDone { path: path.display().to_string(), count: 1 }))
}

#[tauri::command]
pub async fn import_backup_profile(app: AppHandle) -> AppResult<Option<Value>> {
    let Some(path) = pick_open(&app).await? else { return Ok(None) };
    let text = read_import(&path)?;
    Ok(Some(match of(&app) {
        Backend::Direct(conn) => {
            let report = transfer::import_backup_profile(&conn, &text).await?;
            tracing::info!(target: "audit", profile = %report.name, path = %path.display(), "perfil de backup importado");
            to_value(report)?
        }
        Backend::Service(c) => request(&c, "POST", "/local/transfer/backups/import", Some(&json!({ "text": text }))).await?,
    }))
}

#[tauri::command]
pub async fn export_history(app: AppHandle, format: HistoryFormat) -> AppResult<Option<ExportDone>> {
    let c = match of(&app) {
        Backend::Direct(conn) => {
            let (text, count) = transfer::export_history(&conn, format).await?;
            Content { text, count, name: String::new() }
        }
        Backend::Service(c) => fetch(&c, "POST", "/local/transfer/history", Some(&json!({ "format": format }))).await?,
    };
    let ext = format.extension();
    let filter = match format { HistoryFormat::Csv => ("CSV", "csv"), HistoryFormat::Json => ("JSON", "json") };
    let Some(path) = pick_save(&app, format!("kyrios-historico-{}.{ext}", stamp()), filter).await? else { return Ok(None) };
    std::fs::write(&path, c.text)?;
    tracing::info!(target: "audit", count = c.count, path = %path.display(), "histórico exportado");
    Ok(Some(ExportDone { path: path.display().to_string(), count: c.count }))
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
