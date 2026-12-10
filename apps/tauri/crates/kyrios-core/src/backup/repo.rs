//! Persistência dos perfis e do histórico de backup.

use chrono::{DateTime, Utc};
use libsql::{params, Connection};

use super::{BackupProfile, BackupProfileInput, BackupRun, BackupStatus, DbResult, Engine, SqlServerFormat, ALL_DATABASES, DEFAULT_MYSQL_ARGS, DEFAULT_NAMING, DEFAULT_TIMEOUT_SECS};
use crate::cron::CronSchedule;
use crate::{secrets, Error, Result};

pub const BACKUP_HISTORY_KEEP: u32 = 2000;

pub struct BackupRepo<'a>(pub &'a Connection);

impl BackupRepo<'_> {
    pub async fn list(&self) -> Result<Vec<BackupProfile>> {
        let mut rows = self.0.query("SELECT data, password, enabled, cron_expression, last_run, last_status FROM backup_profiles ORDER BY name COLLATE NOCASE", ()).await?;
        let mut out = Vec::new();
        while let Some(r) = rows.next().await? {
            out.push(from_row(&r)?);
        }
        Ok(out)
    }

    pub async fn get(&self, id: &str) -> Result<BackupProfile> {
        let mut rows = self.0.query("SELECT data, password, enabled, cron_expression, last_run, last_status FROM backup_profiles WHERE id=?1", params![id]).await?;
        match rows.next().await? {
            Some(r) => from_row(&r),
            None => Err(Error::BackupProfileNotFound(id.into())),
        }
    }

    pub async fn create(&self, input: BackupProfileInput) -> Result<BackupProfile> {
        let now = Utc::now();
        let p = build(uuid::Uuid::new_v4().to_string(), input, None, now, now)?;
        self.insert(&p).await?;
        Ok(p)
    }

    /// Grava um perfil já montado (importação). A senha já vem cifrada.
    pub async fn insert(&self, p: &BackupProfile) -> Result<()> {
        self.0
            .execute(
                "INSERT INTO backup_profiles (id, name, enabled, cron_expression, data, password, last_run, last_status) VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
                params![p.id.clone(), p.name.clone(), p.enabled as i64, p.cron_expression.clone(), serde_json::to_string(p)?, p.password.clone(), p.last_run.map(|d| d.to_rfc3339()), p.last_status.clone()],
            )
            .await?;
        Ok(())
    }

    pub async fn update(&self, id: &str, input: BackupProfileInput) -> Result<BackupProfile> {
        let old = self.get(id).await?;
        let mut p = build(old.id.clone(), input, Some(old.password.clone()), old.created_at, Utc::now())?;
        p.upload_targets = old.upload_targets;
        p.last_run = old.last_run;
        p.last_status = old.last_status;
        self.save(&p).await?;
        Ok(p)
    }

    pub async fn set_enabled(&self, id: &str, enabled: bool) -> Result<BackupProfile> {
        let mut p = self.get(id).await?;
        p.enabled = enabled;
        p.updated_at = Utc::now();
        self.save(&p).await?;
        Ok(p)
    }

    async fn save(&self, p: &BackupProfile) -> Result<()> {
        self.0
            .execute(
                "UPDATE backup_profiles SET name=?2, enabled=?3, cron_expression=?4, data=?5, password=?6 WHERE id=?1",
                params![p.id.clone(), p.name.clone(), p.enabled as i64, p.cron_expression.clone(), serde_json::to_string(p)?, p.password.clone()],
            )
            .await?;
        Ok(())
    }

    pub async fn delete(&self, id: &str) -> Result<()> {
        if self.0.execute("DELETE FROM backup_profiles WHERE id=?1", params![id]).await? == 0 {
            return Err(Error::BackupProfileNotFound(id.into()));
        }
        Ok(())
    }

    pub async fn record(&self, run: &BackupRun) -> Result<()> {
        self.0
            .execute(
                "INSERT INTO backup_history (id, profile_id, profile_name, started_at, duration_ms, status, total_size, results) VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
                params![run.id.clone(), run.profile_id.clone(), run.profile_name.clone(), run.started_at.to_rfc3339(), run.duration_ms as i64, run.status.as_str(), run.total_size as i64, serde_json::to_string(&run.results)?],
            )
            .await?;
        self.0
            .execute("UPDATE backup_profiles SET last_run=?2, last_status=?3 WHERE id=?1", params![run.profile_id.clone(), run.started_at.to_rfc3339(), run.status.as_str()])
            .await?;
        self.0
            .execute("DELETE FROM backup_history WHERE id NOT IN (SELECT id FROM backup_history ORDER BY started_at DESC LIMIT ?1)", params![BACKUP_HISTORY_KEEP])
            .await?;
        Ok(())
    }

    pub async fn history(&self, limit: u32) -> Result<Vec<BackupRun>> {
        let mut rows = self.0.query("SELECT id, profile_id, profile_name, started_at, duration_ms, status, total_size, results FROM backup_history ORDER BY started_at DESC LIMIT ?1", params![limit]).await?;
        let mut out = Vec::new();
        while let Some(r) = rows.next().await? {
            let results: Vec<DbResult> = serde_json::from_str(&r.get::<String>(7)?)?;
            out.push(BackupRun {
                id: r.get(0)?,
                profile_id: r.get(1)?,
                profile_name: r.get(2)?,
                started_at: ts(&r.get::<String>(3)?)?,
                duration_ms: r.get::<i64>(4)? as u64,
                status: BackupStatus::parse(&r.get::<String>(5)?),
                total_size: r.get::<i64>(6)? as u64,
                results,
            });
        }
        Ok(out)
    }
}

fn ts(s: &str) -> Result<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(s).map(|d| d.with_timezone(&Utc)).map_err(|e| Error::Validation(e.to_string()))
}

/// As colunas mandam sobre o JSON: `set_enabled`/`record` só tocam nelas.
fn from_row(r: &libsql::Row) -> Result<BackupProfile> {
    let mut p: BackupProfile = serde_json::from_str(&r.get::<String>(0)?)?;
    p.password = r.get(1)?;
    p.enabled = r.get::<i64>(2)? != 0;
    p.cron_expression = r.get(3)?;
    p.last_run = r.get::<Option<String>>(4)?.as_deref().map(ts).transpose()?;
    p.last_status = r.get(5)?;
    Ok(p)
}

/// Valida a entrada da UI. `old_password` é a senha cifrada atual (edição).
fn build(id: String, i: BackupProfileInput, old_password: Option<String>, created_at: DateTime<Utc>, updated_at: DateTime<Utc>) -> Result<BackupProfile> {
    let req = |v: &str, field: &str| if v.trim().is_empty() { Err(Error::Validation(field.into())) } else { Ok(v.trim().to_string()) };
    let name = req(&i.name, "name")?;
    let host = req(&i.host, "host")?;
    let user = req(&i.user, "user")?;
    let backup_path = req(&i.backup_path, "backupPath")?;
    CronSchedule::parse(&i.cron_expression)?;
    let databases: Vec<String> = i.databases.iter().map(|d| d.trim().to_string()).filter(|d| !d.is_empty()).collect();
    if i.engine == Engine::Sqlserver && (databases.is_empty() || databases.iter().any(|d| d == ALL_DATABASES)) {
        return Err(Error::Validation("databases".into()));
    }
    let password = match i.password {
        Some(p) => secrets::protect(&p)?,
        None => old_password.unwrap_or_default(),
    };
    let extra_args = i.extra_args.unwrap_or_else(|| if i.engine == Engine::Mysql { DEFAULT_MYSQL_ARGS.iter().map(|s| s.to_string()).collect() } else { vec![] });
    Ok(BackupProfile {
        id,
        name,
        description: i.description.trim().into(),
        engine: i.engine,
        host,
        port: i.port.unwrap_or(i.engine.default_port()),
        user,
        password,
        databases,
        backup_path,
        naming_pattern: i.naming_pattern.filter(|s| !s.trim().is_empty()).unwrap_or_else(|| DEFAULT_NAMING.into()),
        compression: i.compression,
        compression_level: i.compression_level.unwrap_or(6).clamp(1, 9),
        extra_args: extra_args.into_iter().map(|a| a.trim().to_string()).filter(|a| !a.is_empty()).collect(),
        sqlserver_format: if i.engine == Engine::Sqlserver { i.sqlserver_format } else { SqlServerFormat::Bak },
        encrypt: i.encrypt,
        cron_expression: i.cron_expression.trim().into(),
        enabled: i.enabled,
        timeout_secs: i.timeout_secs.unwrap_or(DEFAULT_TIMEOUT_SECS).max(60),
        upload_targets: serde_json::Value::Array(vec![]),
        created_at,
        updated_at,
        last_run: None,
        last_status: None,
    })
}


#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{Db, DbConfig};

    fn input() -> BackupProfileInput {
        serde_json::from_value(serde_json::json!({
            "name": "ERP", "engine": "mysql", "host": "localhost", "user": "root",
            "password": "Sénh@", "databases": ["erp", " "], "backupPath": "C:\\bk", "cronExpression": "0 2 * * *"
        }))
        .unwrap()
    }

    #[tokio::test]
    async fn senha_cifrada_mantida_na_edicao_e_fora_do_json() {
        let db = Db::open(&DbConfig::Memory).await.unwrap();
        let c = db.conn().clone();
        let repo = BackupRepo(&c);
        let p = repo.create(input()).await.unwrap();
        assert_eq!(p.databases, vec!["erp"]);
        assert_eq!(p.port, 3306);
        assert!(p.extra_args.contains(&"--single-transaction".to_string()));
        assert_ne!(p.password, "Sénh@");
        assert_eq!(secrets::unprotect(&p.password).unwrap(), "Sénh@");
        assert!(!serde_json::to_string(&p).unwrap().contains(&p.password), "senha nunca sai serializada");

        let mut edit = input();
        edit.password = None;
        edit.name = "ERP 2".into();
        let p2 = repo.update(&p.id, edit).await.unwrap();
        assert_eq!(secrets::unprotect(&repo.get(&p.id).await.unwrap().password).unwrap(), "Sénh@");
        assert_eq!(p2.name, "ERP 2");

        let mut clear = input();
        clear.password = Some(String::new());
        assert!(repo.update(&p.id, clear).await.unwrap().password.is_empty());
    }

    #[tokio::test]
    async fn sqlserver_exige_bancos_e_historico_atualiza_perfil() {
        let db = Db::open(&DbConfig::Memory).await.unwrap();
        let c = db.conn().clone();
        let repo = BackupRepo(&c);
        let mut i = input();
        i.engine = Engine::Sqlserver;
        i.databases = vec![];
        assert!(matches!(repo.create(i).await, Err(Error::Validation(f)) if f == "databases"));

        let p = repo.create(input()).await.unwrap();
        let run = BackupRun { id: "r1".into(), profile_id: p.id.clone(), profile_name: p.name.clone(), started_at: Utc::now(), duration_ms: 5, status: BackupStatus::Partial, total_size: 10, results: vec![] };
        repo.record(&run).await.unwrap();
        assert_eq!(repo.get(&p.id).await.unwrap().last_status.as_deref(), Some("partial"));
        assert_eq!(repo.history(10).await.unwrap()[0].status, BackupStatus::Partial);
        repo.set_enabled(&p.id, false).await.unwrap();
        assert!(!repo.list().await.unwrap()[0].enabled);
    }
}
