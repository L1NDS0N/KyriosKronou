//! Eventos empurrados para a janela. Nomes espelhados em `src/api/events.ts`.

use kyrios_core::executor::{RunObserver, Stream};
use kyrios_core::model::{HistoryEntry, Task};
use serde::Serialize;
use tauri::{AppHandle, Emitter};

pub const RUN_OUTPUT: &str = "run://output";
pub const RUN_FINISHED: &str = "run://finished";

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct OutputLine<'a> {
    task_id: &'a str,
    stream: Stream,
    line: &'a str,
}

pub struct WindowObserver(pub AppHandle);

impl RunObserver for WindowObserver {
    fn output(&self, task: &Task, stream: Stream, line: &str) {
        let _ = self.0.emit(RUN_OUTPUT, OutputLine { task_id: &task.id, stream, line });
    }
}

pub fn emit_finished(app: &AppHandle, entry: &HistoryEntry) {
    let _ = app.emit(RUN_FINISHED, entry);
}
