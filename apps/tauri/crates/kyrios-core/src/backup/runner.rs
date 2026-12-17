//! Executa um perfil: um arquivo por banco, depois compressão.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use chrono::{DateTime, Local, Utc};
use serde::{Deserialize, Serialize};

use super::upload::{self, UploadOutcome};
use super::{compress, dump_extension, file_stem, human_size, mysql, sqlserver, BackupProfile, Compression, Connection, Engine, SqlServerFormat, ALL_DATABASES};

/// Caminhos de ferramentas configurados (vazio = procurar).
#[derive(Debug, Clone, Default)]
pub struct ToolPaths {
    pub mysqldump: Option<String>,
    pub sqlpackage: Option<String>,
    pub seven_zip: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DbResult {
    pub database: String,
    pub success: bool,
    pub message: String,
    pub file_path: Option<String>,
    pub size: u64,
    /// `.bak` gravado no host do SQL Server, fora desta máquina.
    pub remote_only: bool,
    #[serde(default)]
    pub uploads: Vec<UploadOutcome>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BackupStatus {
    Success,
    Partial,
    Error,
}

impl BackupStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            BackupStatus::Success => "success",
            BackupStatus::Partial => "partial",
            BackupStatus::Error => "error",
        }
    }
    pub fn parse(s: &str) -> Self {
        match s {
            "success" => BackupStatus::Success,
            "partial" => BackupStatus::Partial,
            _ => BackupStatus::Error,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupRun {
    pub id: String,
    pub profile_id: String,
    pub profile_name: String,
    pub started_at: DateTime<Utc>,
    pub duration_ms: u64,
    pub status: BackupStatus,
    pub total_size: u64,
    pub results: Vec<DbResult>,
    /// Chaves SFTP vistas pela primeira vez, para fixar (id do destino, chave).
    #[serde(skip)]
    pub learned_host_keys: Vec<(String, String)>,
}

impl BackupRun {
    /// Sucesso só se todo banco E todo envio deram certo; erro se nenhum
    /// banco saiu. Upload falho com dump bom é parcial: o arquivo existe,
    /// mas não chegou aonde devia.
    pub fn compute_status(results: &[DbResult]) -> BackupStatus {
        let dumped = results.iter().filter(|r| r.success).count();
        let all_up = results.iter().all(|r| r.uploads.iter().all(|u| u.success));
        if dumped == 0 {
            BackupStatus::Error
        } else if dumped == results.len() && all_up {
            BackupStatus::Success
        } else {
            BackupStatus::Partial
        }
    }
}

pub trait BackupObserver: Send + Sync {
    fn step(&self, _profile: &BackupProfile, _database: &str) {}
}
pub struct NoopBackupObserver;
impl BackupObserver for NoopBackupObserver {}

/// Remove o arquivo no `Drop` a menos que `keep()` seja chamado: dump pela
/// metade nunca fica com cara de backup.
struct Partial(Option<PathBuf>);
impl Partial {
    fn keep(mut self) -> PathBuf {
        self.0.take().expect("caminho")
    }
}
impl Drop for Partial {
    fn drop(&mut self) {
        if let Some(p) = &self.0 {
            let _ = std::fs::remove_file(p);
        }
    }
}

fn fail(database: &str, message: impl Into<String>) -> DbResult {
    DbResult { database: database.into(), success: false, message: message.into(), file_path: None, size: 0, remote_only: false, uploads: vec![] }
}

/// Senhas já decifradas: do banco e de cada destino (por id).
#[derive(Default)]
pub struct Secrets {
    pub database: String,
    pub targets: HashMap<String, String>,
}

pub async fn run_profile(profile: &BackupProfile, secrets: &Secrets, tools: &ToolPaths, obs: &dyn BackupObserver) -> BackupRun {
    let password = secrets.database.as_str();
    let started_at = Utc::now();
    let clock = Instant::now();
    let conn = Connection {
        engine: profile.engine,
        host: profile.host.clone(),
        port: profile.port,
        user: profile.user.clone(),
        password: password.to_string(),
        encrypt: profile.encrypt,
    };
    let databases: Vec<String> = if profile.databases.is_empty() { vec![ALL_DATABASES.into()] } else { profile.databases.clone() };

    let mut results = Vec::new();
    let mut learned = Vec::new();
    if let Err(e) = std::fs::create_dir_all(&profile.backup_path) {
        // .bak remoto escreve no servidor; a pasta local pode não existir aqui.
        if !(profile.engine == Engine::Sqlserver && profile.sqlserver_format == SqlServerFormat::Bak) {
            results = databases.iter().map(|d| fail(d, format!("{}: {e}", profile.backup_path))).collect();
        }
    }
    if results.is_empty() {
        for db in &databases {
            obs.step(profile, db);
            let mut r = backup_one(profile, &conn, db, tools, Local::now()).await;
            send(profile, secrets, &mut r, &mut learned, obs).await;
            results.push(r);
        }
    }

    BackupRun {
        id: uuid::Uuid::new_v4().to_string(),
        profile_id: profile.id.clone(),
        profile_name: profile.name.clone(),
        started_at,
        duration_ms: clock.elapsed().as_millis() as u64,
        status: BackupRun::compute_status(&results),
        total_size: results.iter().map(|r| r.size).sum(),
        results,
        learned_host_keys: learned,
    }
}

/// Envia o arquivo de um banco para cada destino habilitado.
async fn send(p: &BackupProfile, secrets: &Secrets, r: &mut DbResult, learned: &mut Vec<(String, String)>, obs: &dyn BackupObserver) {
    let targets: Vec<_> = p.targets.iter().filter(|t| t.enabled).collect();
    let Some(file) = r.file_path.clone().filter(|_| r.success && !r.remote_only && !targets.is_empty()) else {
        return;
    };
    let timeout = Duration::from_secs(p.timeout_secs.max(60) as u64);
    for t in targets {
        obs.step(p, &format!("{} → {}", r.database, t.label()));
        let pw = secrets.targets.get(&t.id).map(String::as_str).unwrap_or("");
        let (outcome, l) = upload::upload(t, pw, Path::new(&file), timeout).await;
        if let Some(k) = l.host_key {
            learned.push((t.id.clone(), k));
        }
        r.uploads.push(outcome);
    }
    if !p.keep_local && r.uploads.iter().all(|u| u.success) && std::fs::remove_file(&file).is_ok() {
        r.file_path = None;
    }
}

async fn backup_one(p: &BackupProfile, conn: &Connection, db: &str, tools: &ToolPaths, now: DateTime<Local>) -> DbResult {
    let timeout = Duration::from_secs(p.timeout_secs.max(60) as u64);
    let stem = file_stem(&p.naming_pattern, db, now);
    let dump_name = format!("{stem}{}", dump_extension(p));
    let dir = Path::new(&p.backup_path);
    let final_dump = dir.join(&dump_name);

    match (p.engine, p.sqlserver_format) {
        (Engine::Mysql, _) => {
            let Some(tool) = mysql::find_mysqldump(tools.mysqldump.as_deref()) else {
                return fail(db, "tool.mysqldumpMissing");
            };
            let part = Partial(Some(dir.join(format!("{dump_name}.part"))));
            if let Err(e) = mysql::dump(&tool, conn, &p.extra_args, db, part.0.as_ref().unwrap(), timeout).await {
                return fail(db, e);
            }
            if let Err(e) = std::fs::rename(part.0.as_ref().unwrap(), &final_dump) {
                return fail(db, e.to_string());
            }
            part.keep();
        }
        (Engine::Sqlserver, _) if db == ALL_DATABASES => return fail(db, "backup.sqlserverNeedsDatabases"),
        (Engine::Sqlserver, SqlServerFormat::Bak) => {
            if let Err(e) = sqlserver::backup_native(conn, db, &final_dump, timeout).await {
                return fail(db, e);
            }
            if !final_dump.exists() {
                // O SQL Server gravou no disco DELE. Sem arquivo aqui, nada a comprimir.
                return DbResult { database: db.into(), success: true, message: "backup.remoteOnly".into(), file_path: Some(final_dump.display().to_string()), size: 0, remote_only: true, uploads: vec![] };
            }
        }
        (Engine::Sqlserver, SqlServerFormat::Bacpac) => {
            let Some(tool) = sqlserver::find_sqlpackage(tools.sqlpackage.as_deref()) else {
                return fail(db, "tool.sqlpackageMissing");
            };
            let part = Partial(Some(dir.join(format!("{dump_name}.part"))));
            if let Err(e) = sqlserver::backup_bacpac(&tool, conn, db, part.0.as_ref().unwrap(), timeout).await {
                return fail(db, e);
            }
            if let Err(e) = std::fs::rename(part.0.as_ref().unwrap(), &final_dump) {
                return fail(db, e.to_string());
            }
            part.keep();
        }
    }

    let file = match compress_dump(p, &final_dump, tools, timeout).await {
        Ok(f) => f,
        Err(e) => return fail(db, format!("compression: {e}")),
    };
    let size = std::fs::metadata(&file).map(|m| m.len()).unwrap_or(0);
    DbResult { database: db.into(), success: true, message: human_size(size), file_path: Some(file.display().to_string()), size, remote_only: false, uploads: vec![] }
}

/// Comprime e apaga o dump. Se a compressão falhar, o arquivo comprimido pela
/// metade é apagado e o dump fica — ele ainda é a única cópia boa.
async fn compress_dump(p: &BackupProfile, dump: &Path, tools: &ToolPaths, timeout: Duration) -> Result<PathBuf, String> {
    if p.compression == Compression::None {
        return Ok(dump.to_path_buf());
    }
    let out = PathBuf::from(format!("{}{}", dump.display(), p.compression.extension()));
    let part = Partial(Some(PathBuf::from(format!("{}.part", out.display()))));
    let tmp = part.0.clone().unwrap();
    match p.compression {
        Compression::Zip => {
            let (src, dst, level) = (dump.to_path_buf(), tmp.clone(), p.compression_level);
            tokio::task::spawn_blocking(move || compress::zip_file(&src, &dst, level))
                .await
                .map_err(|e| e.to_string())?
                .map_err(|e| e.to_string())?;
        }
        Compression::SevenZip => {
            let tool = compress::find_7z(tools.seven_zip.as_deref()).ok_or("tool.sevenZipMissing")?;
            // 7z escolhe o formato pela extensão do destino; `.part` não é
            // `.7z`, mas `-t7z` fixa o formato.
            compress::seven_zip(&tool, dump, &tmp, p.compression_level, timeout).await?;
        }
        Compression::None => unreachable!(),
    }
    std::fs::rename(&tmp, &out).map_err(|e| e.to_string())?;
    part.keep();
    let _ = std::fs::remove_file(dump);
    Ok(out)
}
