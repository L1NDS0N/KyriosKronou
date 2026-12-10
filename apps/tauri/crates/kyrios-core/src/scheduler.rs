//! Laço do agendador: a cada minuto, roda as tarefas habilitadas cujo cron casa.
//!
//! TODO(paridade): o lease com heartbeat do `schedulerCore.js` (serviço toma da
//! GUI, GUI nunca toma de volta; `EPERM` ao checar PID = vivo) entra junto com
//! o binário de serviço. Até lá, só a GUI agenda.

use std::sync::Arc;

use chrono::{DateTime, Local, Timelike};
use libsql::Connection;

use crate::cron::CronSchedule;
use crate::executor::{self, RunObserver};
use crate::model::{HistoryEntry, Task};
use crate::repo::{HistoryRepo, TaskRepo};
use crate::Result;

/// Quantas execuções o histórico guarda.
pub const HISTORY_KEEP: u32 = 5000;

/// Tarefas que devem rodar no minuto de `now`. Expressão inválida no banco é
/// ignorada (a validação de entrada impede, mas o banco pode ter sido editado).
pub fn due_tasks<'a>(tasks: &'a [Task], now: &DateTime<Local>) -> Vec<&'a Task> {
    tasks
        .iter()
        .filter(|t| t.enabled)
        .filter(|t| CronSchedule::parse(&t.cron_expression).map(|c| c.matches(now)).unwrap_or(false))
        .collect()
}

/// Roda uma tarefa e grava o resultado.
pub async fn run_and_record(conn: &Connection, task: &Task, observer: &dyn RunObserver) -> Result<HistoryEntry> {
    let entry = executor::run(task, observer).await;
    let history = HistoryRepo(conn);
    history.insert(&entry).await?;
    history.prune(HISTORY_KEEP).await?;
    Ok(entry)
}

/// Laço infinito. `on_finish` avisa a UI de cada execução concluída.
pub async fn run_forever<O, F>(conn: Connection, observer: Arc<O>, on_finish: F)
where
    O: RunObserver + 'static,
    F: Fn(&HistoryEntry) + Send + Sync + 'static,
{
    let on_finish = Arc::new(on_finish);
    let mut last_minute: Option<DateTime<Local>> = None;
    loop {
        let now = Local::now().with_second(0).and_then(|t| t.with_nanosecond(0)).expect("minuto válido");
        // Dorme até perto da virada; nunca dispara duas vezes o mesmo minuto.
        if last_minute != Some(now) {
            last_minute = Some(now);
            match TaskRepo(&conn).list().await {
                Ok(tasks) => {
                    for task in due_tasks(&tasks, &now).into_iter().cloned() {
                        let (conn, observer, on_finish) = (conn.clone(), observer.clone(), on_finish.clone());
                        tokio::spawn(async move {
                            match run_and_record(&conn, &task, observer.as_ref()).await {
                                Ok(entry) => on_finish(&entry),
                                Err(e) => tracing::error!("falha ao registrar {}: {e}", task.name),
                            }
                        });
                    }
                }
                Err(e) => tracing::error!("agendador não leu as tarefas: {e}"),
            }
        }
        let secs_left = 60 - Local::now().second() as u64;
        tokio::time::sleep(std::time::Duration::from_secs(secs_left.clamp(1, 60))).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::ScriptKind;
    use chrono::{TimeZone, Utc};

    fn t(cron: &str, enabled: bool) -> Task {
        Task {
            id: cron.into(),
            name: cron.into(),
            cron_expression: cron.into(),
            script_path: "x".into(),
            script_kind: ScriptKind::Exe,
            arguments: vec![],
            working_directory: None,
            description: String::new(),
            enabled,
            timeout_secs: 1,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        }
    }

    #[test]
    fn so_habilitadas_e_que_casam() {
        let tasks = vec![t("0 3 * * *", true), t("0 3 * * *", false), t("0 4 * * *", true), t("lixo", true)];
        let now = Local.with_ymd_and_hms(2026, 12, 10, 3, 0, 0).unwrap();
        let due = due_tasks(&tasks, &now);
        assert_eq!(due.len(), 1);
        assert!(due[0].enabled);
    }
}
