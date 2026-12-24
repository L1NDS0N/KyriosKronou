//! De onde vêm os dados da janela.
//!
//! - **Direto** (padrão): a janela abre o banco e disputa o lease.
//! - **Serviço** (`--via-service`): a janela não abre nada na pasta de dados.
//!   Os pedidos vão pelo canal local e quem executa e agenda é só o serviço;
//!   aqui ficam as partes de quem está na frente da tela (diálogos, salvar o
//!   arquivo, Explorer, UAC), com a conta dela.
//!
//! O modo é decidido uma vez, ao abrir, e a janela não troca no meio: cair
//! para o banco quando o serviço para faria dela um segundo agendador sem
//! ninguém pedir.

use std::path::PathBuf;

use kyrios_core::backup::artifacts;
use kyrios_core::backup::repo::BackupRepo;
use kyrios_local::Client;
use libsql::Connection;
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::Value;
use tauri::{AppHandle, Emitter, Manager};

use crate::{events, AppState};

pub const SERVICE_FLAG: &str = "--via-service";

pub fn wants_service() -> bool {
    std::env::args().any(|a| a == SERVICE_FLAG)
}

/// `{ code, message }`, como `kyrios_core::Error`, mas com qualquer código: o
/// do serviço passa adiante como veio.
#[derive(Debug, Serialize)]
pub struct AppError {
    pub code: String,
    pub message: String,
}

impl From<kyrios_core::Error> for AppError {
    fn from(e: kyrios_core::Error) -> Self {
        Self { code: e.code().into(), message: e.to_string() }
    }
}
impl From<std::io::Error> for AppError {
    fn from(e: std::io::Error) -> Self {
        kyrios_core::Error::from(e).into()
    }
}
impl From<kyrios_local::Error> for AppError {
    fn from(e: kyrios_local::Error) -> Self {
        Self { code: e.code().into(), message: e.to_string() }
    }
}

pub type AppResult<T> = Result<T, AppError>;

pub enum Backend {
    Direct(Connection),
    Service(Client),
}

/// Só um dos dois é gerenciado, conforme o modo.
pub fn of(app: &AppHandle) -> Backend {
    match app.try_state::<Client>() {
        Some(c) => Backend::Service(c.inner().clone()),
        None => Backend::Direct(app.state::<AppState>().db.conn().clone()),
    }
}

pub async fn request(c: &Client, method: &str, path: &str, body: Option<&Value>) -> AppResult<Value> {
    let r = c.request(method, path, body).await?;
    if r.ok() {
        return Ok(r.body);
    }
    let s = |k: &str| r.body.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
    let code = Some(s("code")).filter(|c| !c.is_empty()).unwrap_or_else(|| format!("service.http{}", r.status));
    Err(AppError { code, message: s("message") })
}

pub async fn fetch<T: DeserializeOwned>(c: &Client, method: &str, path: &str, body: Option<&Value>) -> AppResult<T> {
    let v = request(c, method, path, body).await?;
    serde_json::from_value(v).map_err(|e| kyrios_core::Error::from(e).into())
}

/// Segmento de caminho vindo de um id: nunca vira outra rota.
pub fn segment(id: &str) -> String {
    id.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

#[tauri::command]
pub fn window_backend(app: AppHandle) -> &'static str {
    match app.try_state::<Client>() {
        Some(_) => "service",
        None => "direct",
    }
}

/// Um pedido da tela ao serviço. A tela não ganha nada com isto que a conta
/// não tivesse: quem decide é o serviço, pela conta do Windows.
#[tauri::command]
pub async fn service_request(app: AppHandle, method: String, path: String, body: Option<Value>) -> AppResult<Value> {
    let Backend::Service(c) = of(&app) else {
        return Err(AppError { code: "service.offline".into(), message: "direct".into() });
    };
    let v = request(&c, &method, &path, body.as_ref()).await?;
    if let Some(event) = finished_event(&method, &path) {
        let _ = app.emit(event, &v);
    }
    Ok(v)
}

/// "Executar agora" terminado: no modo direto o agendador da janela avisa as
/// outras telas; aqui quem executou foi outro processo.
fn finished_event(method: &str, path: &str) -> Option<&'static str> {
    let mut p = path.strip_prefix("/api/").filter(|_| method == "POST")?.split('/');
    match (p.next()?, p.next()?, p.next()?, p.next()) {
        ("tasks", _, "run", None) => Some(events::RUN_FINISHED),
        ("backups", _, "run", None) => Some(events::BACKUP_FINISHED),
        ("retention", _, "run", None) => Some(events::RETENTION_FINISHED),
        ("sync", _, "run", None) => Some(events::SYNC_FINISHED),
        _ => None,
    }
}

// ─── Arquivos de backup ───

pub struct Found {
    pub path: PathBuf,
    pub folder: String,
    pub file_name: Option<String>,
}

/// A pasta do perfil (`name` = `None`) ou um arquivo dela.
pub async fn find_backup(app: &AppHandle, profile_id: &str, name: Option<&str>) -> AppResult<Found> {
    let files = |code: &str| AppError::from(kyrios_core::Error::Files(code.into()));
    match of(app) {
        Backend::Direct(conn) => {
            let p = BackupRepo(&conn).get(profile_id.trim()).await.map_err(|_| files("artifact.profileMissing"))?;
            match name {
                Some(n) => {
                    let a = artifacts::find_artifact(&p, n).map_err(files)?;
                    Ok(Found { path: a.file_path, folder: a.folder.display().to_string(), file_name: Some(a.file_name) })
                }
                None => {
                    let f = artifacts::resolve_folder(&p).map_err(files)?;
                    Ok(Found { folder: f.display().to_string(), path: f, file_name: None })
                }
            }
        }
        Backend::Service(c) => {
            let id = segment(profile_id.trim());
            let path = match name {
                Some(n) => format!("/local/backups/{id}/artifact?name={}", segment(n)),
                None => format!("/local/backups/{id}/folder"),
            };
            let v = request(&c, "GET", &path, None).await?;
            let s = |k: &str| v.get(k).and_then(Value::as_str).map(String::from);
            Ok(Found { path: s("path").unwrap_or_default().into(), folder: s("folder").unwrap_or_default(), file_name: s("fileName") })
        }
    }
}

// ─── O que a janela guarda sozinha no modo serviço ───

/// Preferência é de quem usa a janela: sem o banco, fica no perfil do Windows.
#[derive(serde::Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
struct OwnPrefs {
    close_to_tray: bool,
}
impl Default for OwnPrefs {
    fn default() -> Self {
        Self { close_to_tray: kyrios_core::settings::Settings::default().close_to_tray }
    }
}

fn prefs_file(app: &AppHandle) -> AppResult<PathBuf> {
    app.path().app_config_dir().map(|d| d.join("window.json")).map_err(|e| std::io::Error::other(e).into())
}

pub async fn close_to_tray(app: &AppHandle) -> AppResult<bool> {
    match of(app) {
        Backend::Direct(conn) => Ok(kyrios_core::settings::load(&conn).await?.close_to_tray),
        // Sem arquivo, ou estragado: o padrão.
        Backend::Service(_) => Ok(std::fs::read(prefs_file(app)?).ok().and_then(|b| serde_json::from_slice::<OwnPrefs>(&b).ok()).unwrap_or_default().close_to_tray),
    }
}

pub async fn set_close_to_tray(app: &AppHandle, on: bool) -> AppResult<()> {
    match of(app) {
        Backend::Direct(conn) => {
            let mut s = kyrios_core::settings::load(&conn).await?;
            s.close_to_tray = on;
            Ok(kyrios_core::settings::save(&conn, &s).await?)
        }
        Backend::Service(_) => {
            let f = prefs_file(app)?;
            if let Some(d) = f.parent() {
                std::fs::create_dir_all(d)?;
            }
            Ok(std::fs::write(f, serde_json::to_vec(&OwnPrefs { close_to_tray: on }).map_err(kyrios_core::Error::from)?)?)
        }
    }
}

/// Log da janela no modo serviço: a pasta de dados não é dela.
pub fn own_log_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA").or_else(|| std::env::var_os("XDG_STATE_HOME")).map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    base.join(kyrios_core::paths::APP_DIR).join("logs")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn id_nao_escapa_da_rota() {
        assert_eq!(segment("a1-b_2"), "a1-b_2");
        assert_eq!(segment("../x?y=1#z"), "..%2Fx%3Fy%3D1%23z");
        assert_eq!(segment("é"), "%C3%A9");
    }

    #[test]
    fn so_executar_agora_avisa_as_telas() {
        assert_eq!(finished_event("POST", "/api/tasks/1/run"), Some(events::RUN_FINISHED));
        assert_eq!(finished_event("POST", "/api/sync/1/run"), Some(events::SYNC_FINISHED));
        for (m, p) in [("GET", "/api/tasks/1/run"), ("POST", "/api/tasks"), ("POST", "/api/memory/run"), ("POST", "/api/tasks/1/run/x"), ("POST", "/local/tasks/1/run")] {
            assert_eq!(finished_event(m, p), None, "{m} {p}");
        }
    }
}
