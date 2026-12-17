//! Acesso a dados. Toda SQL do app mora aqui; o resto do código fala em tipos
//! de domínio.

use chrono::{DateTime, Utc};
use libsql::{params, Connection, Row};

use crate::cron::CronSchedule;
use crate::model::{DashboardStats, HistoryEntry, RunStatus, ScriptKind, Task, TaskInput, DEFAULT_TIMEOUT_SECS};
use crate::{Error, Result};

const TASK_COLS: &str = "id, name, cron_expression, script_path, script_kind, arguments, working_directory, description, enabled, timeout_secs, created_at, updated_at";

pub struct TaskRepo<'a>(pub &'a Connection);

impl TaskRepo<'_> {
    pub async fn list(&self) -> Result<Vec<Task>> {
        let mut rows = self.0.query(&format!("SELECT {TASK_COLS} FROM tasks ORDER BY name COLLATE NOCASE"), ()).await?;
        let mut out = Vec::new();
        while let Some(row) = rows.next().await? {
            out.push(task_from_row(&row)?);
        }
        Ok(out)
    }

    pub async fn get(&self, id: &str) -> Result<Task> {
        let mut rows = self.0.query(&format!("SELECT {TASK_COLS} FROM tasks WHERE id = ?1"), params![id]).await?;
        match rows.next().await? {
            Some(row) => task_from_row(&row),
            None => Err(Error::TaskNotFound(id.to_string())),
        }
    }

    pub async fn create(&self, input: TaskInput) -> Result<Task> {
        let now = Utc::now();
        let task = build_task(uuid::Uuid::new_v4().to_string(), input, now, now)?;
        self.0
            .execute(
                &format!("INSERT INTO tasks ({TASK_COLS}) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)"),
                task_params(&task)?,
            )
            .await?;
        Ok(task)
    }

    pub async fn update(&self, id: &str, input: TaskInput) -> Result<Task> {
        let existing = self.get(id).await?;
        let task = build_task(existing.id, input, existing.created_at, Utc::now())?;
        self.0
            .execute(
                "UPDATE tasks SET name=?2, cron_expression=?3, script_path=?4, script_kind=?5, arguments=?6, \
                 working_directory=?7, description=?8, enabled=?9, timeout_secs=?10, created_at=?11, updated_at=?12 WHERE id=?1",
                task_params(&task)?,
            )
            .await?;
        Ok(task)
    }

    pub async fn set_enabled(&self, id: &str, enabled: bool) -> Result<Task> {
        let n = self
            .0
            .execute("UPDATE tasks SET enabled=?2, updated_at=?3 WHERE id=?1", params![id, enabled as i64, Utc::now().to_rfc3339()])
            .await?;
        if n == 0 {
            return Err(Error::TaskNotFound(id.to_string()));
        }
        self.get(id).await
    }

    pub async fn delete(&self, id: &str) -> Result<()> {
        let n = self.0.execute("DELETE FROM tasks WHERE id=?1", params![id]).await?;
        if n == 0 {
            return Err(Error::TaskNotFound(id.to_string()));
        }
        Ok(())
    }
}

/// Valida a entrada e monta a tarefa. Única porta de entrada de dados da UI.
fn build_task(id: String, input: TaskInput, created_at: DateTime<Utc>, updated_at: DateTime<Utc>) -> Result<Task> {
    let name = input.name.trim().to_string();
    if name.is_empty() {
        return Err(Error::Validation("name".into()));
    }
    let script_path = input.script_path.trim().to_string();
    if script_path.is_empty() {
        return Err(Error::Validation("scriptPath".into()));
    }
    let cron = CronSchedule::parse(&input.cron_expression)?;
    Ok(Task {
        id,
        name,
        cron_expression: cron.source().to_string(),
        script_kind: input.script_kind.unwrap_or_else(|| ScriptKind::from_path(&script_path)),
        script_path,
        arguments: input.arguments.into_iter().filter(|a| !a.is_empty()).collect(),
        working_directory: input.working_directory.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()),
        description: input.description,
        enabled: input.enabled,
        timeout_secs: input.timeout_secs.filter(|&t| t > 0).unwrap_or(DEFAULT_TIMEOUT_SECS),
        created_at,
        updated_at,
    })
}

fn task_params(t: &Task) -> Result<impl libsql::params::IntoParams> {
    Ok(params![
        t.id.clone(),
        t.name.clone(),
        t.cron_expression.clone(),
        t.script_path.clone(),
        t.script_kind.as_str(),
        serde_json::to_string(&t.arguments)?,
        t.working_directory.clone(),
        t.description.clone(),
        t.enabled as i64,
        t.timeout_secs as i64,
        t.created_at.to_rfc3339(),
        t.updated_at.to_rfc3339(),
    ])
}

fn ts(s: String) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(&s).map(|d| d.with_timezone(&Utc)).unwrap_or_default()
}

fn task_from_row(r: &Row) -> Result<Task> {
    Ok(Task {
        id: r.get(0)?,
        name: r.get(1)?,
        cron_expression: r.get(2)?,
        script_path: r.get(3)?,
        script_kind: ScriptKind::parse(&r.get::<String>(4)?).unwrap_or(ScriptKind::Exe),
        arguments: serde_json::from_str(&r.get::<String>(5)?).unwrap_or_default(),
        working_directory: r.get(6)?,
        description: r.get(7)?,
        enabled: r.get::<i64>(8)? != 0,
        timeout_secs: r.get::<i64>(9)? as u32,
        created_at: ts(r.get(10)?),
        updated_at: ts(r.get(11)?),
    })
}

pub struct HistoryRepo<'a>(pub &'a Connection);

const HISTORY_COLS: &str = "id, task_id, task_name, started_at, duration_ms, status, exit_code, message, stdout, stderr";

impl HistoryRepo<'_> {
    pub async fn insert(&self, e: &HistoryEntry) -> Result<()> {
        self.0
            .execute(
                &format!("INSERT INTO history ({HISTORY_COLS}) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)"),
                params![
                    e.id.clone(),
                    e.task_id.clone(),
                    e.task_name.clone(),
                    e.started_at.to_rfc3339(),
                    e.duration_ms as i64,
                    e.status.as_str(),
                    e.exit_code.map(|c| c as i64),
                    e.message.clone(),
                    e.stdout.clone(),
                    e.stderr.clone(),
                ],
            )
            .await?;
        Ok(())
    }

    pub async fn recent(&self, limit: u32, task_id: Option<&str>) -> Result<Vec<HistoryEntry>> {
        let mut rows = match task_id {
            Some(id) => {
                self.0
                    .query(
                        &format!("SELECT {HISTORY_COLS} FROM history WHERE task_id=?1 ORDER BY started_at DESC LIMIT ?2"),
                        params![id, limit as i64],
                    )
                    .await?
            }
            None => {
                self.0
                    .query(&format!("SELECT {HISTORY_COLS} FROM history ORDER BY started_at DESC LIMIT ?1"), params![limit as i64])
                    .await?
            }
        };
        let mut out = Vec::new();
        while let Some(r) = rows.next().await? {
            out.push(HistoryEntry {
                id: r.get(0)?,
                task_id: r.get(1)?,
                task_name: r.get(2)?,
                started_at: ts(r.get(3)?),
                duration_ms: r.get::<i64>(4)? as u64,
                status: RunStatus::parse(&r.get::<String>(5)?),
                exit_code: r.get::<Option<i64>>(6)?.map(|c| c as i32),
                message: r.get(7)?,
                stdout: r.get(8)?,
                stderr: r.get(9)?,
            });
        }
        Ok(out)
    }

    /// Mantém só as `keep` execuções mais recentes.
    pub async fn prune(&self, keep: u32) -> Result<u64> {
        Ok(self
            .0
            .execute(
                "DELETE FROM history WHERE id NOT IN (SELECT id FROM history ORDER BY started_at DESC LIMIT ?1)",
                params![keep as i64],
            )
            .await?)
    }
}

pub async fn dashboard_stats(conn: &Connection, since: DateTime<Utc>) -> Result<DashboardStats> {
    let mut rows = conn
        .query(
            "SELECT (SELECT COUNT(*) FROM tasks), (SELECT COUNT(*) FROM tasks WHERE enabled=1), \
             (SELECT COUNT(*) FROM history WHERE status='success' AND started_at >= ?1), \
             (SELECT COUNT(*) FROM history WHERE status!='success' AND started_at >= ?1)",
            params![since.to_rfc3339()],
        )
        .await?;
    let r = rows.next().await?.expect("SELECT sem FROM sempre devolve uma linha");
    Ok(DashboardStats {
        total_tasks: r.get::<i64>(0)? as u32,
        active_tasks: r.get::<i64>(1)? as u32,
        success_today: r.get::<i64>(2)? as u32,
        errors_today: r.get::<i64>(3)? as u32,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{Db, DbConfig};

    fn input(name: &str, cron: &str) -> TaskInput {
        TaskInput {
            name: name.into(),
            cron_expression: cron.into(),
            script_path: r"C:\scripts\backup.ps1".into(),
            script_kind: None,
            arguments: vec!["-Full".into(), "".into()],
            working_directory: Some("  ".into()),
            description: String::new(),
            enabled: true,
            timeout_secs: None,
        }
    }

    #[tokio::test]
    async fn crud_de_tarefas() {
        let db = Db::open(&DbConfig::Memory).await.unwrap();
        let repo = TaskRepo(db.conn());
        let t = repo.create(input("Backup", "0  3 * * *")).await.unwrap();
        assert_eq!(t.script_kind, ScriptKind::Ps1);
        assert_eq!(t.cron_expression, "0 3 * * *");
        assert_eq!(t.arguments, vec!["-Full"]);
        assert_eq!(t.working_directory, None);

        let t2 = repo.update(&t.id, input("Backup diário", "0 4 * * *")).await.unwrap();
        assert_eq!(t2.created_at, t.created_at);
        assert!(!repo.set_enabled(&t.id, false).await.unwrap().enabled);
        assert_eq!(repo.list().await.unwrap().len(), 1);
        repo.delete(&t.id).await.unwrap();
        assert!(matches!(repo.get(&t.id).await, Err(Error::TaskNotFound(_))));
    }

    #[tokio::test]
    async fn rejeita_entrada_invalida() {
        let db = Db::open(&DbConfig::Memory).await.unwrap();
        let repo = TaskRepo(db.conn());
        assert!(matches!(repo.create(input(" ", "* * * * *")).await, Err(Error::Validation(_))));
        assert!(matches!(repo.create(input("x", "61 * * * *")).await, Err(Error::InvalidCron(_))));
    }

    #[tokio::test]
    async fn arquivo_local_persiste_e_migra_uma_vez() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = DbConfig::Local { path: dir.path().join("k.db") };
        {
            let db = Db::open(&cfg).await.unwrap();
            TaskRepo(db.conn()).create(input("A", "* * * * *")).await.unwrap();
        }
        let db = Db::open(&cfg).await.unwrap();
        assert_eq!(TaskRepo(db.conn()).list().await.unwrap().len(), 1);
    }
}
