//! Perfis, histórico e trava de execução da retenção.

use std::time::Instant;

use chrono::{DateTime, Utc};
use libsql::{params, Connection};
use serde::{Deserialize, Serialize};

use super::fs::{apply, scan, validate_folder, Applied};
use super::plan::{plan_deletion, Plan};
use super::policy::{compile, Policy};
use crate::cron::CronSchedule;
use crate::lease::is_pid_alive;
use crate::{Error, Result};

pub const HISTORY_KEEP: u32 = 1000;
/// Trava com dono vivo há mais que isto é considerada abandonada (PID
/// reaproveitado pelo sistema depois de um crash).
const LOCK_STALE_MS: i64 = 6 * 3600 * 1000;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RetentionProfile {
    pub id: String,
    pub name: String,
    pub description: String,
    pub folder_path: String,
    pub policy: Policy,
    pub cron_expression: String,
    pub enabled: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub last_run: Option<DateTime<Utc>>,
    pub last_status: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RetentionInput {
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub folder_path: String,
    #[serde(default)]
    pub policy: Policy,
    pub cron_expression: String,
    #[serde(default = "yes")]
    pub enabled: bool,
}
fn yes() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RetentionRun {
    pub id: String,
    pub profile_id: String,
    pub profile_name: String,
    pub folder_path: String,
    pub started_at: DateTime<Utc>,
    pub duration_ms: u64,
    /// success, partial (alguma exclusão falhou), error, busy (pasta já em
    /// execução por outro perfil/processo — nada foi tocado).
    pub status: String,
    pub deleted: usize,
    pub freed: u64,
    pub planned: usize,
    #[serde(default)]
    pub failed: Vec<super::fs::Failure>,
    #[serde(default)]
    pub removed: Vec<super::fs::Removed>,
    #[serde(default)]
    pub removed_truncated: bool,
    pub error: Option<String>,
}

pub struct RetentionRepo<'a>(pub &'a Connection);

fn ts(s: &str) -> Result<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(s).map(|d| d.with_timezone(&Utc)).map_err(|e| Error::Validation(e.to_string()))
}

fn validate(i: RetentionInput, id: String, created_at: DateTime<Utc>) -> Result<RetentionProfile> {
    let name = i.name.trim().to_string();
    if name.is_empty() || name.chars().count() > 200 {
        return Err(Error::Validation("name".into()));
    }
    let folder = validate_folder(&i.folder_path).map_err(|c| Error::Retention(c.into()))?;
    CronSchedule::parse(&i.cron_expression)?;
    compile(&i.policy).map_err(|e| Error::Retention(e.code()))?;
    let now = Utc::now();
    Ok(RetentionProfile {
        id,
        name,
        description: i.description.trim().into(),
        folder_path: folder.display().to_string(),
        policy: Policy { date_pattern: i.policy.date_pattern.trim().into(), extensions: i.policy.extensions.as_deref().map(|e| super::policy::normalize_extensions(Some(e))), ..i.policy },
        cron_expression: i.cron_expression.split_whitespace().collect::<Vec<_>>().join(" "),
        enabled: i.enabled,
        created_at,
        updated_at: now,
        last_run: None,
        last_status: None,
    })
}

const COLS: &str = "data, enabled, cron_expression, last_run, last_status";

fn from_row(r: &libsql::Row) -> Result<RetentionProfile> {
    let mut p: RetentionProfile = serde_json::from_str(&r.get::<String>(0)?)?;
    p.enabled = r.get::<i64>(1)? != 0;
    p.cron_expression = r.get(2)?;
    p.last_run = r.get::<Option<String>>(3)?.as_deref().map(ts).transpose()?;
    p.last_status = r.get(4)?;
    Ok(p)
}

impl RetentionRepo<'_> {
    pub async fn list(&self) -> Result<Vec<RetentionProfile>> {
        let mut rows = self.0.query(&format!("SELECT {COLS} FROM retention_profiles ORDER BY name COLLATE NOCASE"), ()).await?;
        let mut out = vec![];
        while let Some(r) = rows.next().await? {
            out.push(from_row(&r)?);
        }
        Ok(out)
    }

    pub async fn get(&self, id: &str) -> Result<RetentionProfile> {
        let mut rows = self.0.query(&format!("SELECT {COLS} FROM retention_profiles WHERE id=?1"), params![id]).await?;
        match rows.next().await? {
            Some(r) => from_row(&r),
            None => Err(Error::RetentionProfileNotFound(id.into())),
        }
    }

    pub async fn insert(&self, p: &RetentionProfile) -> Result<()> {
        self.0
            .execute(
                "INSERT INTO retention_profiles (id, name, enabled, cron_expression, data, last_run, last_status) VALUES (?1,?2,?3,?4,?5,?6,?7)",
                params![p.id.clone(), p.name.clone(), p.enabled as i64, p.cron_expression.clone(), serde_json::to_string(p)?, p.last_run.map(|d| d.to_rfc3339()), p.last_status.clone()],
            )
            .await?;
        Ok(())
    }

    pub async fn create(&self, i: RetentionInput) -> Result<RetentionProfile> {
        let p = validate(i, uuid::Uuid::new_v4().to_string(), Utc::now())?;
        self.insert(&p).await?;
        Ok(p)
    }

    pub async fn update(&self, id: &str, i: RetentionInput) -> Result<RetentionProfile> {
        let old = self.get(id).await?;
        let mut p = validate(i, old.id.clone(), old.created_at)?;
        (p.last_run, p.last_status) = (old.last_run, old.last_status);
        self.save(&p).await?;
        Ok(p)
    }

    async fn save(&self, p: &RetentionProfile) -> Result<()> {
        self.0
            .execute(
                "UPDATE retention_profiles SET name=?2, enabled=?3, cron_expression=?4, data=?5 WHERE id=?1",
                params![p.id.clone(), p.name.clone(), p.enabled as i64, p.cron_expression.clone(), serde_json::to_string(p)?],
            )
            .await?;
        Ok(())
    }

    pub async fn set_enabled(&self, id: &str, enabled: bool) -> Result<RetentionProfile> {
        let mut p = self.get(id).await?;
        p.enabled = enabled;
        p.updated_at = Utc::now();
        self.save(&p).await?;
        Ok(p)
    }

    pub async fn delete(&self, id: &str) -> Result<()> {
        if self.0.execute("DELETE FROM retention_profiles WHERE id=?1", params![id]).await? == 0 {
            return Err(Error::RetentionProfileNotFound(id.into()));
        }
        Ok(())
    }

    pub async fn record(&self, run: &RetentionRun) -> Result<()> {
        self.0
            .execute(
                "INSERT OR IGNORE INTO retention_history (id, profile_id, profile_name, started_at, status, data) VALUES (?1,?2,?3,?4,?5,?6)",
                params![run.id.clone(), run.profile_id.clone(), run.profile_name.clone(), run.started_at.to_rfc3339(), run.status.clone(), serde_json::to_string(run)?],
            )
            .await?;
        if run.status != "busy" {
            self.0
                .execute("UPDATE retention_profiles SET last_run=?2, last_status=?3 WHERE id=?1", params![run.profile_id.clone(), run.started_at.to_rfc3339(), run.status.clone()])
                .await?;
        }
        self.0
            .execute("DELETE FROM retention_history WHERE id NOT IN (SELECT id FROM retention_history ORDER BY started_at DESC LIMIT ?1)", params![HISTORY_KEEP])
            .await?;
        Ok(())
    }

    pub async fn history(&self, limit: u32) -> Result<Vec<RetentionRun>> {
        let mut rows = self.0.query("SELECT data FROM retention_history ORDER BY started_at DESC LIMIT ?1", params![limit]).await?;
        let mut out = vec![];
        while let Some(r) = rows.next().await? {
            out.push(serde_json::from_str(&r.get::<String>(0)?)?);
        }
        Ok(out)
    }
}

/// Windows não diferencia maiúsculas em caminho: `D:\Bk` e `d:\bk\` são a
/// mesma pasta e não podem ter duas execuções.
pub fn folder_key(folder: &str) -> String {
    let k = folder.trim().trim_end_matches(['/', '\\']).replace('/', "\\");
    if cfg!(windows) { k.to_lowercase() } else { k }
}

/// Uma execução por pasta, entre perfis e entre processos (GUI × serviço).
/// Dono morto libera na hora (mesma regra do lease: EPERM = vivo).
pub async fn try_lock(conn: &Connection, folder: &str, pid: u32) -> Result<bool> {
    let key = folder_key(folder);
    let now = Utc::now().timestamp_millis();
    let tx = crate::db::transaction(conn).await?;
    {
        let mut rows = tx.query("SELECT pid, ts FROM retention_locks WHERE folder_key=?1", params![key.clone()]).await?;
        if let Some(r) = rows.next().await? {
            let (owner, at) = (r.get::<i64>(0)? as u32, r.get::<i64>(1)?);
            if is_pid_alive(owner) && now - at < LOCK_STALE_MS {
                return Ok(false); // drop = rollback
            }
        }
    }
    tx.execute("INSERT OR REPLACE INTO retention_locks (folder_key, pid, ts) VALUES (?1,?2,?3)", params![key, pid as i64, now]).await?;
    tx.commit().await?;
    Ok(true)
}

pub async fn unlock(conn: &Connection, folder: &str, pid: u32) -> Result<()> {
    conn.execute("DELETE FROM retention_locks WHERE folder_key=?1 AND pid=?2", params![folder_key(folder), pid as i64]).await?;
    Ok(())
}

/// Prévia: exatamente o plano que a execução seguiria agora.
pub async fn preview(folder: &str, policy: &Policy) -> Result<Plan> {
    let root = validate_folder(folder).map_err(|c| Error::Retention(c.into()))?;
    let c = compile(policy).map_err(|e| Error::Retention(e.code()))?;
    let files = tokio::task::spawn_blocking(move || scan(&root)).await.map_err(|e| Error::Retention(e.to_string()))??;
    Ok(plan_deletion(files, &c, Utc::now().timestamp_millis()))
}

/// Análise da pasta para sugerir a política: usa nomes e datas de
/// modificação juntos, com o padrão e os formatos que o formulário já tem.
pub async fn analyze_folder(folder: &str, policy: &Policy) -> Result<super::analyze::Analysis> {
    let root = validate_folder(folder).map_err(|c| Error::Retention(c.into()))?;
    let c = compile(&Policy { by_age: true, ..policy.clone() }).map_err(|e| Error::Retention(e.code()))?;
    let files = tokio::task::spawn_blocking(move || scan(&root)).await.map_err(|e| Error::Retention(e.to_string()))??;
    let files = super::plan::filter_by_extension(files, &c.extensions);
    let o = super::analyze::Opts { use_names: true, use_metadata: true, pattern: c.pattern.as_ref() };
    Ok(super::analyze::analyze(&files, &o, Utc::now().timestamp_millis()))
}

/// Executa e grava. Nunca devolve erro do trabalho em si: ele vira uma
/// execução com status `error` no histórico.
pub async fn run_and_record(conn: &Connection, p: &RetentionProfile) -> Result<RetentionRun> {
    let _work = crate::scheduler::WorkGuard::new();
    let started_at = Utc::now();
    let clock = Instant::now();
    let pid = std::process::id();
    let mut run = RetentionRun {
        id: uuid::Uuid::new_v4().to_string(), profile_id: p.id.clone(), profile_name: p.name.clone(), folder_path: p.folder_path.clone(),
        started_at, duration_ms: 0, status: "error".into(), deleted: 0, freed: 0, planned: 0, failed: vec![], removed: vec![], removed_truncated: false, error: None,
    };
    let live = crate::runs::start(conn, crate::runs::RunKind::Retention, &p.id, &p.name).await;
    live.expect_steps(1);
    live.step(&format!("runs.step.retention|{}", p.folder_path));
    // Erro de banco na trava não pode sair por `?` antes do `finish`: a
    // execução ficaria "rodando" até virar abandonada.
    let mut unlocked = Ok(());
    let locked = match try_lock(conn, &p.folder_path, pid).await {
        Ok(l) => l,
        Err(e) => {
            live.finish(crate::runs::LiveStatus::Failed, e.code()).await;
            return Err(e);
        }
    };
    if !locked {
        run.status = "busy".into();
        run.error = Some("retention.busy".into());
    } else {
        let outcome = execute(p).await;
        unlocked = unlock(conn, &p.folder_path, pid).await;
        match outcome {
            Ok(a) => {
                run.status = if a.failed.is_empty() { "success" } else { "partial" }.into();
                (run.deleted, run.freed, run.planned, run.failed, run.removed, run.removed_truncated) = (a.deleted, a.freed, a.planned, a.failed, a.removed, a.removed_truncated);
            }
            Err(e) => run.error = Some(match e { Error::Retention(c) => c, other => other.to_string() }),
        }
    }
    run.duration_ms = clock.elapsed().as_millis() as u64;
    for r in &run.removed {
        live.output(crate::executor::Stream::Stdout, &r.rel);
    }
    for f in &run.failed {
        live.output(crate::executor::Stream::Stderr, &format!("{}: {}", f.rel, f.message));
    }
    let status = match run.status.as_str() {
        "success" => crate::runs::LiveStatus::Success,
        "partial" => crate::runs::LiveStatus::Partial,
        _ => crate::runs::LiveStatus::Failed,
    };
    live.finish(status, run.error.as_deref().unwrap_or("")).await;
    unlocked?;
    RetentionRepo(conn).record(&run).await?;
    Ok(run)
}

async fn execute(p: &RetentionProfile) -> Result<Applied> {
    let root = validate_folder(&p.folder_path).map_err(|c| Error::Retention(c.into()))?;
    let c = compile(&p.policy).map_err(|e| Error::Retention(e.code()))?;
    tokio::task::spawn_blocking(move || -> Result<Applied> {
        let files = scan(&root)?;
        let plan = plan_deletion(files, &c, Utc::now().timestamp_millis());
        Ok(apply(&root, &plan))
    })
    .await
    .map_err(|e| Error::Retention(e.to_string()))?
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{Db, DbConfig};

    fn input(folder: &str) -> RetentionInput {
        serde_json::from_value(serde_json::json!({
            "name": " Backups ERP ", "folderPath": folder, "cronExpression": "0  4 * * *",
            "policy": {"enabled": true, "dateSource": "names", "byAge": true, "keepDays": 30, "minKeep": 0}
        })).unwrap()
    }

    #[tokio::test]
    async fn crud_valida_e_executa_de_verdade() {
        let db = Db::open(&DbConfig::Memory).await.unwrap();
        let c = db.conn().clone();
        let repo = RetentionRepo(&c);
        let d = tempfile::tempdir().unwrap();
        for n in ["backup-20200101.zip", "backup-20200102.zip", "leia.txt"] {
            std::fs::write(d.path().join(n), b"12345").unwrap();
        }
        std::fs::write(d.path().join(format!("backup-{}.zip", Utc::now().format("%Y%m%d"))), b"x").unwrap();

        let p = repo.create(input(&d.path().display().to_string())).await.unwrap();
        assert_eq!((p.name.as_str(), p.cron_expression.as_str()), ("Backups ERP", "0 4 * * *"));
        assert_eq!(repo.create(input(&crate::testutil::abs("/"))).await.unwrap_err().to_string(), "retention.folderIsRoot");
        let mut bad = input(&d.path().display().to_string());
        bad.policy.by_age = false;
        assert_eq!(repo.create(bad).await.unwrap_err().to_string(), "retention.noCriteria");

        let prev = preview(&p.folder_path, &p.policy).await.unwrap();
        assert_eq!(prev.delete.len(), 2);
        let run = run_and_record(&c, &p).await.unwrap();
        assert_eq!((run.status.as_str(), run.deleted, run.freed, run.planned), ("success", 2, 10, 2));
        assert_eq!(std::fs::read_dir(d.path()).unwrap().count(), 2);
        let got = repo.get(&p.id).await.unwrap();
        assert_eq!(got.last_status.as_deref(), Some("success"));
        assert_eq!(repo.history(10).await.unwrap()[0].removed.len(), 2);

        // Editar mantém metadados de execução.
        let got = repo.update(&p.id, input(&p.folder_path)).await.unwrap();
        assert!(got.last_run.is_some());
    }

    /// Antes, o `?` da trava saía antes do `finish` e a execução ficava
    /// "rodando" até virar abandonada.
    #[tokio::test]
    async fn erro_de_banco_na_trava_termina_a_execucao() {
        let db = Db::open(&DbConfig::Memory).await.unwrap();
        let c = db.conn().clone();
        let d = tempfile::tempdir().unwrap();
        let p = RetentionRepo(&c).create(input(&d.path().display().to_string())).await.unwrap();
        c.execute("DROP TABLE retention_locks", ()).await.unwrap();
        assert!(run_and_record(&c, &p).await.is_err());
        assert!(crate::runs::active(&c).await.unwrap().is_empty());
        let r = crate::runs::recent(&c).await.unwrap();
        assert_eq!((r.len(), r[0].status), (1, crate::runs::LiveStatus::Failed));
    }

    #[tokio::test]
    async fn uma_execucao_por_pasta_entre_processos() {
        let d = tempfile::tempdir().unwrap();
        let db = Db::open(&DbConfig::Local { path: d.path().join("k.db") }).await.unwrap();
        let c = db.conn().clone();
        let folder = d.path().display().to_string();
        assert!(try_lock(&c, &folder, std::process::id()).await.unwrap());
        // Outro perfil (mesmo processo) na mesma pasta, escrita diferente: ocupado.
        let alt = if cfg!(windows) { folder.to_uppercase() + "\\" } else { format!("{folder}/") };
        assert!(!try_lock(&c, &alt, std::process::id()).await.unwrap());
        let p = RetentionRepo(&c).create(input(&folder)).await.unwrap();
        let run = run_and_record(&c, &p).await.unwrap();
        assert_eq!(run.status, "busy");
        assert!(RetentionRepo(&c).get(&p.id).await.unwrap().last_status.is_none(), "busy não conta como execução");
        unlock(&c, &folder, std::process::id()).await.unwrap();
        assert!(try_lock(&c, &folder, std::process::id()).await.unwrap());
        unlock(&c, &folder, std::process::id()).await.unwrap();
        // Dono morto: libera na hora.
        c.execute("INSERT INTO retention_locks VALUES (?1, 999999, ?2)", params![folder_key(&folder), Utc::now().timestamp_millis()]).await.unwrap();
        assert!(try_lock(&c, &folder, std::process::id()).await.unwrap());
    }
}
