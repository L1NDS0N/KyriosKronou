//! Executa um perfil: um arquivo por banco, depois compressão.

use std::collections::{HashMap, HashSet};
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
        let mut used = HashSet::new();
        for db in &databases {
            obs.step(profile, db);
            let now = Local::now();
            let stem = unique_stem(&profile.naming_pattern, db, databases.len() > 1, now, &mut used);
            let mut r = backup_one(profile, &conn, db, tools, &stem).await;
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
    // Destino SMB apontando para a própria pasta do backup: o "envio" é o
    // mesmo arquivo, e apagar o local apagaria a única cópia.
    let same = |remote: &Option<String>| match (remote.as_ref().map(std::fs::canonicalize), std::fs::canonicalize(&file)) {
        (Some(Ok(a)), Ok(b)) => a == b,
        _ => false,
    };
    if !p.keep_local && r.uploads.iter().all(|u| u.success && !same(&u.remote_path)) && std::fs::remove_file(&file).is_ok() {
        r.file_path = None;
    }
}

/// Nome do arquivo de um banco, sem repetir nesta execução. Um padrão sem
/// `{database}` dava o mesmo nome a todos os bancos do perfil: cada dump
/// sobrescrevia o anterior e a execução ainda saía como sucesso.
fn unique_stem(pattern: &str, db: &str, many: bool, now: DateTime<Local>, used: &mut HashSet<String>) -> String {
    let stem = match pattern.trim() {
        p if many && !p.is_empty() && !p.contains("{database}") => file_stem(&format!("{p}_{{database}}"), db, now),
        p => file_stem(p, db, now),
    };
    // `a/b` e `a:b` viram o mesmo nome; e o Windows não diferencia caixa.
    let mut name = stem.clone();
    let mut n = 2;
    while !used.insert(name.to_lowercase()) {
        name = format!("{stem}_{n}");
        n += 1;
    }
    name
}

/// Ferramenta que saiu com código 0 sem gravar nada não fez backup.
fn finish_dump(part: Partial, final_dump: &Path) -> Result<(), String> {
    let tmp = part.0.as_ref().unwrap();
    if std::fs::metadata(tmp).map_err(|e| e.to_string())?.len() == 0 {
        return Err("backup.emptyDump".into());
    }
    std::fs::rename(tmp, final_dump).map_err(|e| e.to_string())?;
    part.keep();
    Ok(())
}

async fn backup_one(p: &BackupProfile, conn: &Connection, db: &str, tools: &ToolPaths, stem: &str) -> DbResult {
    let timeout = Duration::from_secs(p.timeout_secs.max(60) as u64);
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
            if let Err(e) = finish_dump(part, &final_dump) {
                return fail(db, e);
            }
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
            if let Err(e) = finish_dump(part, &final_dump) {
                return fail(db, e);
            }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bancos_do_mesmo_perfil_nunca_dividem_o_arquivo() {
        let now = Local::now();
        let mut used = HashSet::new();
        let mut stem = |p: &str, db: &str, many| unique_stem(p, db, many, now, &mut used);
        assert_eq!(stem("diario", "erp", true), "diario_erp");
        assert_eq!(stem("diario", "folha", true), "diario_folha");
        assert_eq!(stem("{database}", "a/b", true), "a_b");
        assert_eq!(stem("{database}", "A:B", true), "A_B_2");
        assert_eq!(stem("unico", "erp", false), "unico", "um banco só: o nome é o que a pessoa escolheu");
    }

    /// mysqldump falso: grava no `--result-file` o que o caso pede.
    #[cfg(unix)]
    fn fake_dump(dir: &Path, body: &str) -> ToolPaths {
        use std::os::unix::fs::PermissionsExt;
        let tool = dir.join("mysqldump");
        std::fs::write(&tool, format!("#!/bin/sh\nfor a in \"$@\"; do case \"$a\" in --result-file=*) printf '{body}' > \"${{a#--result-file=}}\";; esac; done\n")).unwrap();
        std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
        ToolPaths { mysqldump: Some(tool.display().to_string()), ..Default::default() }
    }

    #[cfg(unix)]
    async fn profile(folder: &Path, extra: serde_json::Value) -> BackupProfile {
        let db = crate::db::Db::open(&crate::db::DbConfig::Memory).await.unwrap();
        let mut v = serde_json::json!({
            "name": "ERP", "engine": "mysql", "host": "h", "user": "u", "databases": ["erp", "folha"], "namingPattern": "diario",
            "backupPath": folder.display().to_string(), "cronExpression": "0 3 * * *", "compression": "none"
        });
        v.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        super::super::repo::BackupRepo(db.conn()).create(serde_json::from_value(v).unwrap()).await.unwrap()
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn dois_bancos_dois_arquivos_e_dump_vazio_e_erro() {
        let d = tempfile::tempdir().unwrap();
        let folder = d.path().join("bk");
        let p = profile(&folder, serde_json::json!({})).await;
        let run = run_profile(&p, &Secrets::default(), &fake_dump(d.path(), "dados"), &NoopBackupObserver).await;
        assert_eq!(run.status, BackupStatus::Success, "{:?}", run.results);
        assert!(folder.join("diario_erp.sql").exists() && folder.join("diario_folha.sql").exists());

        let run = run_profile(&p, &Secrets::default(), &fake_dump(d.path(), ""), &NoopBackupObserver).await;
        assert_eq!((run.status, run.results[0].message.as_str()), (BackupStatus::Error, "backup.emptyDump"));
        assert_eq!(std::fs::read(folder.join("diario_erp.sql")).unwrap(), b"dados", "o backup bom de antes continua lá");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn destino_igual_a_pasta_local_nao_apaga_a_unica_copia() {
        let d = tempfile::tempdir().unwrap();
        let folder = d.path().join("bk");
        let mut p = profile(&folder, serde_json::json!({"databases": ["erp"]})).await;
        p.keep_local = false;
        let target = |path: &Path| -> upload::UploadTarget {
            crate::sync::Destination { engine: crate::sync::EngineKind::Smb, path: path.display().to_string(), ..Default::default() }.as_target()
        };
        let tools = fake_dump(d.path(), "dados");
        p.targets = vec![target(&folder)];
        let run = run_profile(&p, &Secrets::default(), &tools, &NoopBackupObserver).await;
        assert!(folder.join("diario.sql").exists() && run.results[0].file_path.is_some());
        p.targets = vec![target(&d.path().join("nas"))];
        run_profile(&p, &Secrets::default(), &tools, &NoopBackupObserver).await;
        assert!(d.path().join("nas/diario.sql").exists() && !folder.join("diario.sql").exists());
    }
}
