//! Comandos de execuções ao vivo e de arquivos: seletor de pasta/arquivo,
//! autocompletar caminho, abrir o arquivo de um backup e o editor de script.
//! A regra mora em `kyrios-core` (`runs`, `pathsuggest`, `backup::artifacts`,
//! `scripts`); aqui só a tradução para a janela e o que é do sistema
//! (diálogo nativo, Explorer).

use std::time::Duration;

use kyrios_core::backup::repo::{BackupRepo, HistoryStats};
use kyrios_core::pathsuggest::{self, PathOptions, SuggestResult, Validation};
use kyrios_core::runs::{self, RunDetail, RunSummary};
use kyrios_core::scripts::{self, ScriptFile, ScriptType};
use kyrios_core::{Error, Result};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, State};
use tauri_plugin_dialog::DialogExt;

use crate::backend::{find_backup, request, AppResult, Backend};
use crate::AppState;

fn files_err(code: &str) -> Error {
    Error::Files(code.into())
}

// ─── Execuções ao vivo ───

#[tauri::command]
pub async fn active_runs(state: State<'_, AppState>) -> Result<Vec<RunSummary>> {
    runs::active(state.db.conn()).await
}

#[tauri::command]
pub async fn recent_runs(state: State<'_, AppState>) -> Result<Vec<RunSummary>> {
    runs::recent(state.db.conn()).await
}

#[tauri::command]
pub async fn run_detail(state: State<'_, AppState>, run_id: String, since_seq: Option<i64>) -> Result<Option<RunDetail>> {
    runs::detail(state.db.conn(), &run_id, since_seq.unwrap_or(0)).await
}

#[tauri::command]
pub async fn run_for_target(state: State<'_, AppState>, target_id: String) -> Result<Option<RunSummary>> {
    runs::for_target(state.db.conn(), &target_id).await
}

// ─── Seletor nativo ───

/// Que tipo de arquivo o campo quer. Filtros fixos aqui, não vindos da UI.
#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "lowercase")]
pub enum FileFilter {
    /// Tarefa: script ou executável.
    Script,
    /// Serviço NSSM: executável.
    Exe,
    Any,
}

/// `None` = cancelado.
#[tauri::command]
pub async fn browse_folder(app: AppHandle, window: tauri::Window, title: Option<String>, start: Option<String>) -> Result<Option<String>> {
    let mut d = app.dialog().file().set_parent(&window);
    if let Some(t) = title.filter(|t| !t.trim().is_empty()) {
        d = d.set_title(t.chars().take(120).collect::<String>());
    }
    if let Some(dir) = start_dir(start) {
        d = d.set_directory(dir);
    }
    let (tx, rx) = tokio::sync::oneshot::channel();
    d.pick_folder(move |p| {
        let _ = tx.send(p);
    });
    Ok(rx.await.ok().flatten().and_then(|p| p.into_path().ok()).map(|p| p.display().to_string()))
}

#[tauri::command]
pub async fn browse_file(app: AppHandle, window: tauri::Window, filter: FileFilter, title: Option<String>, start: Option<String>) -> Result<Option<String>> {
    let mut d = app.dialog().file().set_parent(&window);
    if let Some(t) = title.filter(|t| !t.trim().is_empty()) {
        d = d.set_title(t.chars().take(120).collect::<String>());
    }
    if let Some(dir) = start_dir(start) {
        d = d.set_directory(dir);
    }
    d = match filter {
        FileFilter::Script => d.add_filter("Scripts", &["ps1", "bat", "cmd", "exe"]).add_filter("*", &["*"]),
        FileFilter::Exe => d.add_filter("Executáveis", &["exe"]).add_filter("*", &["*"]),
        FileFilter::Any => d,
    };
    let (tx, rx) = tokio::sync::oneshot::channel();
    d.pick_file(move |p| {
        let _ = tx.send(p);
    });
    Ok(rx.await.ok().flatten().and_then(|p| p.into_path().ok()).map(|p| p.display().to_string()))
}

/// O diálogo abre na pasta do campo, se ela existir (ou na pasta do arquivo).
fn start_dir(start: Option<String>) -> Option<std::path::PathBuf> {
    let p = std::path::PathBuf::from(pathsuggest::expand_env(start?.trim()));
    if p.is_dir() {
        Some(p)
    } else {
        p.parent().filter(|d| d.is_absolute() && d.is_dir()).map(Into::into)
    }
}

// ─── Autocompletar ───

/// Listagem fora do runtime e com prazo: um compartilhamento de rede caído
/// prende o `read_dir`, e a tela não pode esperar por ele. Passado o prazo a
/// resposta é "ilegível"; a thread presa termina sozinha quando o SO desistir.
async fn with_timeout<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static, fallback: T) -> T {
    let job = tokio::task::spawn_blocking(f);
    match tokio::time::timeout(Duration::from_millis(pathsuggest::LIST_TIMEOUT_MS), job).await {
        Ok(Ok(v)) => v,
        _ => fallback,
    }
}

#[tauri::command]
pub async fn suggest_path(input: String, options: Option<PathOptions>) -> SuggestResult {
    let opts = options.unwrap_or_default();
    with_timeout(move || pathsuggest::suggest(&input, &opts), SuggestResult { error: Some("path.timeout".into()), ..Default::default() }).await
}

#[tauri::command]
pub async fn validate_path(input: String, options: Option<PathOptions>) -> Validation {
    let opts = options.unwrap_or_default();
    with_timeout(move || pathsuggest::validate(&input, &opts), Validation { message_key: "path.timeout".into(), ..Default::default() }).await
}

// ─── Arquivos do backup ───

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Revealed {
    file_name: Option<String>,
    folder: String,
}

/// Recebe o perfil e o NOME do arquivo, nunca um caminho: o caminho é
/// refeito da pasta do perfil (`backup::artifacts`).
#[tauri::command]
pub async fn reveal_backup_artifact(app: AppHandle, profile_id: String, name: String) -> AppResult<Revealed> {
    let f = find_backup(&app, &profile_id, Some(&name)).await?;
    tauri_plugin_opener::reveal_item_in_dir(&f.path).map_err(|_| files_err("artifact.openFailed"))?;
    tracing::info!(target: "audit", profile = %profile_id, file = %name, "arquivo de backup mostrado no Explorer");
    Ok(Revealed { file_name: f.file_name, folder: f.folder })
}

#[tauri::command]
pub async fn open_backup_folder(app: AppHandle, profile_id: String) -> AppResult<Revealed> {
    let f = find_backup(&app, &profile_id, None).await?;
    // A pasta é aberta como pasta: `open_path` numa pasta chama o Explorer,
    // nunca executa nada (é diretório, conferido por quem a achou).
    tauri_plugin_opener::open_path(&f.path, None::<&str>).map_err(|_| files_err("artifact.openFailed"))?;
    tracing::info!(target: "audit", profile = %profile_id, "pasta de backup aberta");
    Ok(Revealed { file_name: None, folder: f.folder })
}

#[tauri::command]
pub async fn backup_history_stats(state: State<'_, AppState>, profile_id: Option<String>) -> Result<HistoryStats> {
    BackupRepo(state.db.conn()).stats(profile_id.as_deref()).await
}

// ─── Editor de script ───

#[tauri::command]
pub fn get_scripts_dir() -> Result<String> {
    let dir = scripts::scripts_dir();
    std::fs::create_dir_all(&dir)?;
    Ok(dir.display().to_string())
}

/// No modo serviço, a pasta de scripts é dele; script de outro lugar é lido
/// aqui, com a conta de quem está na janela.
#[tauri::command]
pub async fn read_script_file(app: AppHandle, path: String) -> AppResult<serde_json::Value> {
    if let Backend::Service(c) = crate::backend::of(&app) {
        match request(&c, "POST", "/local/scripts/read", Some(&serde_json::json!({ "path": path }))).await {
            Err(e) if e.message == "script.elsewhere" => {}
            r => return r,
        }
    }
    let f: ScriptFile = tokio::task::spawn_blocking(move || scripts::read(&path)).await.map_err(|e| Error::Io(std::io::Error::other(e)))??;
    Ok(serde_json::to_value(f).map_err(Error::from)?)
}

/// Grava na pasta de scripts com o nome montado no backend; devolve o caminho.
#[tauri::command]
pub async fn save_script_file(name: String, script_type: ScriptType, content: String) -> Result<String> {
    let path = tokio::task::spawn_blocking(move || scripts::save(&scripts::scripts_dir(), &name, script_type, &content))
        .await
        .map_err(|e| Error::Io(std::io::Error::other(e)))??;
    tracing::info!(target: "audit", path = %path, "script salvo pelo editor");
    Ok(path)
}
