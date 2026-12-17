//! Perfis e histórico do sincronismo.

use chrono::{DateTime, Utc};
use libsql::{params, Connection};
use serde::{Deserialize, Serialize};

use super::dest::{check_fs_root, Destination, EngineKind};
use super::planner::{compile_exclude, Mode};
use crate::cron::CronSchedule;
use crate::retention::fs::Failure;
use crate::retention::policy::{compile, Policy};
use crate::{secrets, Error, Result};

pub const HISTORY_KEEP: u32 = 1000;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SyncProfile {
    pub id: String,
    pub name: String,
    pub description: String,
    pub source_path: String,
    pub dest: Destination,
    /// Cifrada (`dpapi:`/`plain:`). Nunca vai para a UI: `skip_serializing`
    /// garante que nem um `serde_json::to_value` descuidado a vaze.
    #[serde(skip_serializing, default)]
    pub password: String,
    #[serde(default)]
    pub has_password: bool,
    pub mode: Mode,
    pub mirror: bool,
    pub excludes: Vec<String>,
    /// Limpeza de conteúdo antigo NO DESTINO, depois da cópia. Desligada
    /// por padrão: sincronismo nunca apaga por conta própria.
    pub retention: Policy,
    /// Vazio = só por tarefa ou manual.
    pub cron_expression: String,
    /// Roda ao fim desta tarefa (só se ela deu certo, salvo `trigger_on_failure`).
    pub trigger_task_id: Option<String>,
    pub trigger_on_failure: bool,
    /// Sincroniza logo após mudanças na origem (só no dono do lease).
    #[serde(default)]
    pub watch_enabled: bool,
    #[serde(default = "default_debounce")]
    pub watch_debounce_ms: u64,
    pub enabled: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub last_run: Option<DateTime<Utc>>,
    pub last_status: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncInput {
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub source_path: String,
    pub dest: Destination,
    /// None = manter a salva; Some("") = apagar.
    #[serde(default)]
    pub password: Option<String>,
    #[serde(default)]
    pub mode: Mode,
    #[serde(default)]
    pub mirror: bool,
    #[serde(default)]
    pub excludes: Vec<String>,
    #[serde(default)]
    pub retention: Policy,
    #[serde(default)]
    pub cron_expression: String,
    #[serde(default)]
    pub trigger_task_id: Option<String>,
    #[serde(default)]
    pub trigger_on_failure: bool,
    #[serde(default)]
    pub watch_enabled: bool,
    #[serde(default = "default_debounce")]
    pub watch_debounce_ms: u64,
    #[serde(default = "yes")]
    pub enabled: bool,
}
fn yes() -> bool {
    true
}
fn default_debounce() -> u64 {
    super::watch::DEFAULT_DEBOUNCE_MS
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncRun {
    pub id: String,
    pub profile_id: String,
    pub profile_name: String,
    pub dest: String,
    pub started_at: DateTime<Utc>,
    pub duration_ms: u64,
    /// schedule, manual, task
    pub trigger: String,
    /// success, partial, error, busy
    pub status: String,
    pub copied: usize,
    pub copied_bytes: u64,
    pub deleted: usize,
    pub skipped: usize,
    pub total_source: usize,
    #[serde(default)]
    pub failed: Vec<Failure>,
    #[serde(default)]
    pub failed_truncated: bool,
    pub retention_deleted: usize,
    pub retention_freed: u64,
    pub retention_error: Option<String>,
    pub error: Option<String>,
}

pub struct SyncRepo<'a>(pub &'a Connection);

fn ts(s: &str) -> Result<DateTime<Utc>> {
    Ok(DateTime::parse_from_rfc3339(s).map_err(|e| Error::Validation(e.to_string()))?.with_timezone(&Utc))
}

fn same_path(a: &str, b: &str) -> bool {
    let norm = |s: &str| {
        let s = s.trim().replace('\\', "/").trim_end_matches('/').to_string();
        if cfg!(windows) { s.to_lowercase() } else { s }
    };
    norm(a) == norm(b)
}

/// `inner` é `outer` ou está dentro dela.
pub fn is_within(inner: &str, outer: &str) -> bool {
    let norm = |s: &str| {
        let s = s.trim().replace('\\', "/").trim_end_matches('/').to_string();
        if cfg!(windows) { s.to_lowercase() } else { s }
    };
    let (i, o) = (norm(inner), norm(outer));
    i == o || i.starts_with(&format!("{o}/"))
}

/// Regras que impedem um sincronismo de se destruir: destino dentro da
/// origem cresce sem fim; origem dentro do destino com espelho apaga a
/// própria origem (ela aparece no destino e "não existe" na origem).
pub fn check_paths(source: &str, dest: &Destination) -> std::result::Result<(), String> {
    if !dest.engine.is_fs() {
        if dest.host.trim().is_empty() {
            return Err("sync.hostRequired".into());
        }
        return Ok(());
    }
    check_fs_root(&dest.path)?;
    if same_path(source, &dest.path) || is_within(&dest.path, source) {
        return Err("sync.destInsideSource".into());
    }
    if is_within(source, &dest.path) {
        return Err("sync.sourceInsideDest".into());
    }
    Ok(())
}

fn validate(i: SyncInput, id: String, old: Option<&SyncProfile>) -> Result<SyncProfile> {
    let name = i.name.trim().to_string();
    if name.is_empty() || name.chars().count() > 200 {
        return Err(Error::Validation("name".into()));
    }
    let source = crate::retention::fs::validate_folder(&i.source_path).map_err(|c| Error::Sync(c.replace("retention.folder", "sync.source")))?;
    let source_path = source.display().to_string();
    let mut dest = i.dest;
    dest.path = dest.path.trim().to_string();
    dest.host = dest.host.trim().to_string();
    dest.user = dest.user.trim().to_string();
    dest.host_key = dest.host_key.map(|k| k.trim().to_string()).filter(|k| !k.is_empty());
    if dest.engine != EngineKind::Sftp {
        dest.host_key = None;
    }
    if !matches!(dest.engine, EngineKind::Ftp) {
        dest.tls = false;
    }
    if dest.engine == EngineKind::Local {
        (dest.host, dest.user, dest.port) = (String::new(), String::new(), None);
    }
    // Trocar de servidor esquece a chave fixada do anterior.
    if let Some(o) = old {
        if o.dest.host != dest.host || o.dest.port != dest.port || o.dest.engine != dest.engine {
            dest.host_key = dest.host_key.filter(|k| o.dest.host_key.as_deref() != Some(k.as_str()));
        }
    }
    check_paths(&source_path, &dest).map_err(Error::Sync)?;
    let cron = i.cron_expression.split_whitespace().collect::<Vec<_>>().join(" ");
    if !cron.is_empty() {
        CronSchedule::parse(&cron)?;
    }
    let excludes: Vec<String> = i.excludes.iter().map(|e| e.trim().to_string()).filter(|e| !e.is_empty()).collect();
    if let Some(bad) = excludes.iter().find(|e| compile_exclude(e).is_none()) {
        return Err(Error::Sync(format!("sync.badExclude|{bad}")));
    }
    if i.retention.enabled {
        compile(&i.retention).map_err(|e| Error::Sync(e.code()))?;
    }
    let password = match (i.password, old) {
        (Some(p), _) if p.is_empty() => String::new(),
        (Some(p), _) => secrets::protect(&p)?,
        (None, Some(o)) => o.password.clone(),
        (None, None) => String::new(),
    };
    let now = Utc::now();
    Ok(SyncProfile {
        id,
        name,
        description: i.description.trim().into(),
        source_path,
        dest,
        has_password: !password.is_empty(),
        password,
        mode: i.mode,
        mirror: i.mirror,
        excludes,
        retention: i.retention,
        cron_expression: cron,
        trigger_task_id: i.trigger_task_id.filter(|t| !t.trim().is_empty()),
        trigger_on_failure: i.trigger_on_failure,
        watch_enabled: i.watch_enabled,
        watch_debounce_ms: i.watch_debounce_ms.clamp(super::watch::MIN_DEBOUNCE_MS, super::watch::MAX_DEBOUNCE_MS),
        enabled: i.enabled,
        created_at: old.map_or(now, |o| o.created_at),
        updated_at: now,
        last_run: old.and_then(|o| o.last_run),
        last_status: old.and_then(|o| o.last_status.clone()),
    })
}

const COLS: &str = "data, password, enabled, cron_expression, last_run, last_status";

fn from_row(r: &libsql::Row) -> Result<SyncProfile> {
    let mut p: SyncProfile = serde_json::from_str(&r.get::<String>(0)?)?;
    p.password = r.get(1)?;
    p.has_password = !p.password.is_empty();
    p.enabled = r.get::<i64>(2)? != 0;
    p.cron_expression = r.get(3)?;
    p.last_run = r.get::<Option<String>>(4)?.as_deref().map(ts).transpose()?;
    p.last_status = r.get(5)?;
    Ok(p)
}

impl SyncRepo<'_> {
    async fn query(&self, filter: &str, p: impl libsql::params::IntoParams) -> Result<Vec<SyncProfile>> {
        let mut rows = self.0.query(&format!("SELECT {COLS} FROM sync_profiles {filter} ORDER BY name COLLATE NOCASE"), p).await?;
        let mut out = vec![];
        while let Some(r) = rows.next().await? {
            out.push(from_row(&r)?);
        }
        Ok(out)
    }

    pub async fn list(&self) -> Result<Vec<SyncProfile>> {
        self.query("", ()).await
    }

    pub async fn for_task(&self, task_id: &str) -> Result<Vec<SyncProfile>> {
        self.query("WHERE trigger_task_id=?1", params![task_id]).await
    }

    pub async fn get(&self, id: &str) -> Result<SyncProfile> {
        self.query("WHERE id=?1", params![id]).await?.pop().ok_or_else(|| Error::SyncProfileNotFound(id.into()))
    }

    pub async fn insert(&self, p: &SyncProfile) -> Result<()> {
        self.0
            .execute(
                "INSERT INTO sync_profiles (id, name, enabled, cron_expression, trigger_task_id, data, password, last_run, last_status) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)",
                params![p.id.clone(), p.name.clone(), p.enabled as i64, p.cron_expression.clone(), p.trigger_task_id.clone(), serde_json::to_string(p)?, p.password.clone(), p.last_run.map(|d| d.to_rfc3339()), p.last_status.clone()],
            )
            .await?;
        Ok(())
    }

    pub async fn create(&self, i: SyncInput) -> Result<SyncProfile> {
        let p = validate(i, uuid::Uuid::new_v4().to_string(), None)?;
        self.insert(&p).await?;
        Ok(p)
    }

    pub async fn update(&self, id: &str, i: SyncInput) -> Result<SyncProfile> {
        let old = self.get(id).await?;
        let p = validate(i, old.id.clone(), Some(&old))?;
        self.save(&p).await?;
        Ok(p)
    }

    async fn save(&self, p: &SyncProfile) -> Result<()> {
        self.0
            .execute(
                "UPDATE sync_profiles SET name=?2, enabled=?3, cron_expression=?4, trigger_task_id=?5, data=?6, password=?7 WHERE id=?1",
                params![p.id.clone(), p.name.clone(), p.enabled as i64, p.cron_expression.clone(), p.trigger_task_id.clone(), serde_json::to_string(p)?, p.password.clone()],
            )
            .await?;
        Ok(())
    }

    pub async fn set_enabled(&self, id: &str, enabled: bool) -> Result<SyncProfile> {
        let mut p = self.get(id).await?;
        (p.enabled, p.updated_at) = (enabled, Utc::now());
        self.save(&p).await?;
        Ok(p)
    }

    /// Fixa a chave SFTP vista na primeira conexão (não troca uma já fixada).
    pub async fn pin_host_key(&self, id: &str, key: &str) -> Result<()> {
        let mut p = self.get(id).await?;
        if p.dest.host_key.as_deref().is_some_and(|k| !k.is_empty()) {
            return Ok(());
        }
        p.dest.host_key = Some(key.into());
        self.save(&p).await
    }

    pub async fn delete(&self, id: &str) -> Result<()> {
        if self.0.execute("DELETE FROM sync_profiles WHERE id=?1", params![id]).await? == 0 {
            return Err(Error::SyncProfileNotFound(id.into()));
        }
        Ok(())
    }

    pub async fn record(&self, run: &SyncRun) -> Result<()> {
        self.0
            .execute(
                "INSERT OR IGNORE INTO sync_history (id, profile_id, profile_name, started_at, status, data) VALUES (?1,?2,?3,?4,?5,?6)",
                params![run.id.clone(), run.profile_id.clone(), run.profile_name.clone(), run.started_at.to_rfc3339(), run.status.clone(), serde_json::to_string(run)?],
            )
            .await?;
        if run.status != "busy" {
            self.0
                .execute("UPDATE sync_profiles SET last_run=?2, last_status=?3 WHERE id=?1", params![run.profile_id.clone(), run.started_at.to_rfc3339(), run.status.clone()])
                .await?;
        }
        self.0
            .execute("DELETE FROM sync_history WHERE id NOT IN (SELECT id FROM sync_history ORDER BY started_at DESC LIMIT ?1)", params![HISTORY_KEEP])
            .await?;
        Ok(())
    }

    pub async fn history(&self, limit: u32) -> Result<Vec<SyncRun>> {
        let mut rows = self.0.query("SELECT data FROM sync_history ORDER BY started_at DESC LIMIT ?1", params![limit]).await?;
        let mut out = vec![];
        while let Some(r) = rows.next().await? {
            out.push(serde_json::from_str(&r.get::<String>(0)?)?);
        }
        Ok(out)
    }
}
