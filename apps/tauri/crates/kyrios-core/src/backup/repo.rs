//! Persistência dos perfis e do histórico de backup.

use chrono::{DateTime, Utc};
use libsql::{params, Connection};
use serde::Serialize;

use super::upload::UploadTarget;
use super::{BackupProfile, Secrets, TargetInput, BackupProfileInput, BackupRun, BackupStatus, DbResult, Engine, SqlServerFormat, ALL_DATABASES, DEFAULT_MYSQL_ARGS, DEFAULT_NAMING, DEFAULT_TIMEOUT_SECS};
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
        for p in &mut out {
            p.targets = self.targets(&p.id).await?;
        }
        Ok(out)
    }

    async fn targets(&self, profile_id: &str) -> Result<Vec<UploadTarget>> {
        let mut rows = self.0.query("SELECT data, password FROM backup_targets WHERE profile_id=?1 ORDER BY position", params![profile_id]).await?;
        let mut out = Vec::new();
        while let Some(r) = rows.next().await? {
            let mut t: UploadTarget = serde_json::from_str(&r.get::<String>(0)?)?;
            t.password = r.get(1)?;
            t.has_password = !t.password.is_empty();
            out.push(t);
        }
        Ok(out)
    }

    /// Regrava os destinos do perfil (a lista da UI é a verdade).
    async fn save_targets(&self, p: &BackupProfile) -> Result<()> {
        self.0.execute("DELETE FROM backup_targets WHERE profile_id=?1", params![p.id.clone()]).await?;
        for (i, t) in p.targets.iter().enumerate() {
            self.0
                .execute(
                    "INSERT INTO backup_targets (id, profile_id, position, data, password) VALUES (?1,?2,?3,?4,?5)",
                    params![t.id.clone(), p.id.clone(), i as i64, serde_json::to_string(t)?, t.password.clone()],
                )
                .await?;
        }
        Ok(())
    }

    /// Fixa a chave SFTP aprendida na primeira conexão. Não sobrescreve uma
    /// já fixada: trocar a chave é decisão do operador, na tela.
    pub async fn pin_host_key(&self, target_id: &str, key: &str) -> Result<()> {
        let mut rows = self.0.query("SELECT data FROM backup_targets WHERE id=?1", params![target_id]).await?;
        let Some(r) = rows.next().await? else { return Ok(()) };
        let mut t: UploadTarget = serde_json::from_str(&r.get::<String>(0)?)?;
        if t.host_key.as_deref().is_some_and(|k| !k.is_empty()) {
            return Ok(());
        }
        t.host_key = Some(key.to_string());
        self.0.execute("UPDATE backup_targets SET data=?2 WHERE id=?1", params![target_id, serde_json::to_string(&t)?]).await?;
        Ok(())
    }

    /// Senhas em claro para executar. Falha se alguma não puder ser lida
    /// (perfil vindo de outra máquina: DPAPI é por máquina).
    pub fn secrets(p: &BackupProfile) -> Result<Secrets> {
        let mut s = Secrets { database: secrets::unprotect(&p.password)?, ..Default::default() };
        for t in &p.targets {
            s.targets.insert(t.id.clone(), secrets::unprotect(&t.password)?);
        }
        Ok(s)
    }

    pub async fn get(&self, id: &str) -> Result<BackupProfile> {
        let mut rows = self.0.query("SELECT data, password, enabled, cron_expression, last_run, last_status FROM backup_profiles WHERE id=?1", params![id]).await?;
        match rows.next().await? {
            Some(r) => {
                let mut p = from_row(&r)?;
                p.targets = self.targets(&p.id).await?;
                Ok(p)
            }
            None => Err(Error::BackupProfileNotFound(id.into())),
        }
    }

    pub async fn create(&self, input: BackupProfileInput) -> Result<BackupProfile> {
        let now = Utc::now();
        let p = build(uuid::Uuid::new_v4().to_string(), input, None, &[], now, now)?;
        self.insert(&p).await?;
        Ok(p)
    }

    /// Grava um perfil já montado (importação). A senha já vem cifrada.
    pub async fn insert(&self, p: &BackupProfile) -> Result<()> {
        self.0
            .execute(
                "INSERT INTO backup_profiles (id, name, enabled, cron_expression, data, password, last_run, last_status) VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
                params![p.id.clone(), p.name.clone(), p.enabled as i64, p.cron_expression.clone(), profile_json(p)?, p.password.clone(), p.last_run.map(|d| d.to_rfc3339()), p.last_status.clone()],
            )
            .await?;
        self.save_targets(p).await
    }

    pub async fn update(&self, id: &str, input: BackupProfileInput) -> Result<BackupProfile> {
        let old = self.get(id).await?;
        let mut p = build(old.id.clone(), input, Some(old.password.clone()), &old.targets, old.created_at, Utc::now())?;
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
                params![p.id.clone(), p.name.clone(), p.enabled as i64, p.cron_expression.clone(), profile_json(p)?, p.password.clone()],
            )
            .await?;
        self.save_targets(p).await
    }

    pub async fn delete(&self, id: &str) -> Result<()> {
        // Sem depender de `PRAGMA foreign_keys` (desligado por padrão no SQLite).
        self.0.execute("DELETE FROM backup_targets WHERE profile_id=?1", params![id]).await?;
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

    /// Totais do histórico (de um perfil ou de todos), contados no banco.
    pub async fn stats(&self, profile_id: Option<&str>) -> Result<HistoryStats> {
        let mut rows = self
            .0
            .query(
                "SELECT COUNT(*), COALESCE(SUM(status = 'success'), 0), COALESCE(SUM(status <> 'success'), 0), MAX(started_at), COALESCE(SUM(total_size), 0)
                 FROM backup_history WHERE ?1 IS NULL OR profile_id = ?1",
                params![profile_id.map(String::from)],
            )
            .await?;
        let r = rows.next().await?.ok_or_else(|| Error::Validation("stats".into()))?;
        Ok(HistoryStats {
            total: r.get::<i64>(0)? as u64,
            success: r.get::<i64>(1)? as u64,
            failed: r.get::<i64>(2)? as u64,
            last_run: r.get::<Option<String>>(3)?.map(|s| ts(&s)).transpose()?,
            total_size: r.get::<i64>(4)? as u64,
        })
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
                learned_host_keys: vec![],
            });
        }
        Ok(out)
    }
}

/// Partial conta como falha, como no Electron: alguém precisa olhar.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct HistoryStats {
    pub total: u64,
    pub success: u64,
    pub failed: u64,
    pub last_run: Option<DateTime<Utc>>,
    pub total_size: u64,
}

/// JSON do perfil sem os destinos (eles têm tabela própria).
pub(crate) fn profile_json(p: &BackupProfile) -> Result<String> {
    let mut v = serde_json::to_value(p)?;
    if let Some(o) = v.as_object_mut() {
        o.remove("targets");
    }
    Ok(serde_json::to_string(&v)?)
}

/// Valida e monta os destinos. Senha e chave fixada do existente são
/// preservadas quando a UI não as muda.
fn build_targets(inputs: Vec<TargetInput>, old: &[UploadTarget]) -> Result<Vec<UploadTarget>> {
    use super::upload::TargetKind;
    inputs
        .into_iter()
        .map(|i| {
            let prev = i.id.as_deref().and_then(|id| old.iter().find(|t| t.id == id));
            let host = i.host.trim().to_string();
            let path = i.path.trim().to_string();
            match i.kind {
                TargetKind::Smb if super::upload::smb::share_root(&path).is_none() && cfg!(windows) => return Err(Error::Validation("targetPath".into())),
                TargetKind::Ftp | TargetKind::Sftp if host.is_empty() => return Err(Error::Validation("targetHost".into())),
                _ => {}
            }
            let password = match i.password {
                Some(p) => secrets::protect(&p)?,
                None => prev.map(|t| t.password.clone()).unwrap_or_default(),
            };
            // Outro servidor = outra chave: a fixada só vale para o mesmo endereço.
            let same_server = prev.is_some_and(|t| t.host == host && t.port == i.port && t.kind == i.kind);
            // `Some("")` desfixa; `Some(k)` é a chave que o operador viu no
            // teste e aceitou; `None` mantém a atual se o servidor é o mesmo.
            let host_key = match i.host_key {
                Some(k) if k.trim().is_empty() => None,
                Some(k) => Some(k.trim().to_string()),
                None if same_server => prev.and_then(|t| t.host_key.clone()),
                None => None,
            };
            Ok(UploadTarget {
                id: prev.map(|t| t.id.clone()).unwrap_or_else(|| uuid::Uuid::new_v4().to_string()),
                kind: i.kind,
                host,
                port: i.port,
                user: i.user.trim().to_string(),
                has_password: !password.is_empty(),
                password,
                path,
                tls: i.tls,
                host_key,
                enabled: i.enabled,
            })
        })
        .collect()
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
fn build(id: String, i: BackupProfileInput, old_password: Option<String>, old_targets: &[UploadTarget], created_at: DateTime<Utc>, updated_at: DateTime<Utc>) -> Result<BackupProfile> {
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
        targets: build_targets(i.targets, old_targets)?,
        keep_local: i.keep_local,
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
        let run = BackupRun { id: "r1".into(), profile_id: p.id.clone(), profile_name: p.name.clone(), started_at: Utc::now(), duration_ms: 5, status: BackupStatus::Partial, total_size: 10, results: vec![], learned_host_keys: vec![] };
        repo.record(&run).await.unwrap();
        assert_eq!(repo.get(&p.id).await.unwrap().last_status.as_deref(), Some("partial"));
        assert_eq!(repo.history(10).await.unwrap()[0].status, BackupStatus::Partial);
        let st = repo.stats(Some(&p.id)).await.unwrap();
        assert_eq!((st.total, st.success, st.failed, st.total_size), (1, 0, 1, 10));
        assert!(st.last_run.is_some());
        assert_eq!(repo.stats(Some("outro")).await.unwrap().total, 0);
        assert_eq!(repo.stats(None).await.unwrap().total, 1);
        repo.set_enabled(&p.id, false).await.unwrap();
        assert!(!repo.list().await.unwrap()[0].enabled);
    }

    #[tokio::test]
    async fn destinos_preservam_senha_e_chave_so_no_mesmo_servidor() {
        let db = Db::open(&DbConfig::Memory).await.unwrap();
        let c = db.conn().clone();
        let repo = BackupRepo(&c);
        let mut i = input();
        i.targets = serde_json::from_value(serde_json::json!([
            {"kind": "sftp", "host": "s1", "user": "u", "password": "Fé", "path": "/b"},
            {"kind": "ftp", "host": "f", "user": "u", "password": "x"}
        ])).unwrap();
        let p = repo.create(i).await.unwrap();
        let (sftp, ftp) = (p.targets[0].clone(), p.targets[1].clone());
        assert!(sftp.has_password);
        assert!(!serde_json::to_string(&p).unwrap().contains(&sftp.password), "senha do destino não sai");
        repo.pin_host_key(&sftp.id, "SHA256:abc").await.unwrap();
        repo.pin_host_key(&sftp.id, "SHA256:outra").await.unwrap();
        let got = repo.get(&p.id).await.unwrap();
        assert_eq!(got.targets[0].host_key.as_deref(), Some("SHA256:abc"), "pin não é sobrescrito");
        assert_eq!(BackupRepo::secrets(&got).unwrap().targets[&sftp.id], "Fé");

        // Edição sem senha, mesmo servidor: mantém senha e chave. FTP removido.
        let mut e = input();
        e.password = None;
        e.targets = serde_json::from_value(serde_json::json!([{"id": sftp.id, "kind": "sftp", "host": "s1", "user": "u2", "path": "/c"}])).unwrap();
        let got = repo.update(&p.id, e).await.unwrap();
        assert_eq!(got.targets.len(), 1);
        assert_eq!((got.targets[0].user.as_str(), got.targets[0].host_key.as_deref()), ("u2", Some("SHA256:abc")));
        assert_eq!(BackupRepo::secrets(&repo.get(&p.id).await.unwrap()).unwrap().targets[&sftp.id], "Fé");
        assert!(!BackupRepo::secrets(&got).unwrap().targets.contains_key(&ftp.id));

        // Outro servidor: a chave fixada deixa de valer.
        let mut e = input();
        e.password = None;
        e.targets = serde_json::from_value(serde_json::json!([{"id": sftp.id, "kind": "sftp", "host": "s2", "user": "u"}])).unwrap();
        assert_eq!(repo.update(&p.id, e).await.unwrap().targets[0].host_key, None);

        repo.delete(&p.id).await.unwrap();
        let mut rows = c.query("SELECT count(*) FROM backup_targets", ()).await.unwrap();
        assert_eq!(rows.next().await.unwrap().unwrap().get::<i64>(0).unwrap(), 0);
    }

    #[test]
    fn status_considera_uploads() {
        use crate::backup::upload::UploadOutcome;
        let up = |ok| UploadOutcome { target_id: "t".into(), target: "x".into(), success: ok, message: String::new(), remote_path: None };
        let r = |ok, ups: Vec<UploadOutcome>| DbResult { database: "d".into(), success: ok, message: String::new(), file_path: None, size: 0, remote_only: false, uploads: ups };
        assert_eq!(BackupRun::compute_status(&[r(true, vec![up(true)])]), BackupStatus::Success);
        assert_eq!(BackupRun::compute_status(&[r(true, vec![up(true), up(false)])]), BackupStatus::Partial);
        assert_eq!(BackupRun::compute_status(&[r(true, vec![]), r(false, vec![])]), BackupStatus::Partial);
        assert_eq!(BackupRun::compute_status(&[r(false, vec![])]), BackupStatus::Error);
    }
}
