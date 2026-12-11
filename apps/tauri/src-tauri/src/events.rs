//! Eventos empurrados para a janela. Nomes espelhados em `src/api/client.ts`.

use kyrios_core::backup::{BackupObserver, BackupProfile, BackupRun};
use kyrios_core::executor::{RunObserver, Stream};
use kyrios_core::lease::Owner;
use kyrios_core::model::{HistoryEntry, Task};
use kyrios_core::scheduler::SchedulerHooks;
use serde::Serialize;
use tauri::{AppHandle, Emitter};

pub const RUN_OUTPUT: &str = "run://output";
pub const RUN_FINISHED: &str = "run://finished";
pub const OWNERSHIP: &str = "scheduler://ownership";
pub const BACKUP_STEP: &str = "backup://step";
pub const BACKUP_FINISHED: &str = "backup://finished";
pub const RETENTION_FINISHED: &str = "retention://finished";

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct BackupStep<'a> {
    profile_id: &'a str,
    database: &'a str,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct OutputLine<'a> {
    task_id: &'a str,
    stream: Stream,
    line: &'a str,
}

pub struct WindowHooks(pub AppHandle);

impl RunObserver for WindowHooks {
    fn output(&self, task: &Task, stream: Stream, line: &str) {
        let _ = self.0.emit(RUN_OUTPUT, OutputLine { task_id: &task.id, stream, line });
    }
}

impl BackupObserver for WindowHooks {
    fn step(&self, p: &BackupProfile, database: &str) {
        let _ = self.0.emit(BACKUP_STEP, BackupStep { profile_id: &p.id, database });
    }
}

impl SchedulerHooks for WindowHooks {
    fn on_backup_finished(&self, run: &BackupRun) {
        let _ = self.0.emit(BACKUP_FINISHED, run);
    }
    fn on_retention_finished(&self, run: &kyrios_core::retention::repo::RetentionRun) {
        let _ = self.0.emit(RETENTION_FINISHED, run);
    }
    fn on_finished(&self, entry: &HistoryEntry) {
        emit_finished(&self.0, entry);
    }
    fn on_ownership_change(&self, _owns: bool, _owner: Option<&Owner>) {
        // A janela relê `scheduler_status`; o evento é só o aviso.
        let _ = self.0.emit(OWNERSHIP, ());
    }
}

pub fn emit_finished(app: &AppHandle, entry: &HistoryEntry) {
    let _ = app.emit(RUN_FINISHED, entry);
}
