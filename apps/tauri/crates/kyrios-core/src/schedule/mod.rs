//! Agenda: tudo o que tem cron (tarefas, backups, sincronismos, retenção)
//! numa forma só, para o calendário e para o aviso de conflito.
//!
//! Porta `calendarData.js` e `scheduleAdvisor.js`. No Electron só tarefas e
//! backups entravam; sincronismo e retenção ficavam invisíveis no calendário e
//! nunca eram avisados como colisão, embora disputem o mesmo disco às 02:00.

pub mod advisor;
pub mod calendar;

use libsql::Connection;
use serde::{Deserialize, Serialize};

use crate::backup::repo::BackupRepo;
use crate::repo::TaskRepo;
use crate::retention::repo::RetentionRepo;
use crate::sync::SyncRepo;
use crate::Result;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ScheduleKind {
    Task,
    Backup,
    Sync,
    Retention,
}

/// Um item agendado. `id` só é único dentro do tipo (ids vindos do Electron
/// podem repetir entre tarefas e perfis), por isso a identidade é `(kind, id)`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduleSource {
    pub kind: ScheduleKind,
    pub id: String,
    pub name: String,
    pub cron: String,
    pub enabled: bool,
}

/// Todos os itens com cron, habilitados ou não. Sincronismo sem cron (só por
/// tarefa, manual ou vigiando a pasta) não tem horário e fica de fora.
pub async fn collect_sources(conn: &Connection) -> Result<Vec<ScheduleSource>> {
    let mut out = Vec::new();
    let mut push = |kind, id: String, name: String, cron: String, enabled| {
        if !cron.trim().is_empty() {
            out.push(ScheduleSource { kind, id, name, cron, enabled });
        }
    };
    for t in TaskRepo(conn).list().await? {
        push(ScheduleKind::Task, t.id, t.name, t.cron_expression, t.enabled);
    }
    for p in BackupRepo(conn).list().await? {
        push(ScheduleKind::Backup, p.id, p.name, p.cron_expression, p.enabled);
    }
    for p in SyncRepo(conn).list().await? {
        push(ScheduleKind::Sync, p.id, p.name, p.cron_expression, p.enabled);
    }
    for p in RetentionRepo(conn).list().await? {
        push(ScheduleKind::Retention, p.id, p.name, p.cron_expression, p.enabled);
    }
    Ok(out)
}
