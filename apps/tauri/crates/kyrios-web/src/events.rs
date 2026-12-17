//! Eventos ao vivo para o navegador: mesmos nomes e formatos que a janela do
//! app recebe (`src-tauri/src/events.rs`), então o React não sabe a diferença.
//!
//! Barramento global: quem executa (agendador do serviço, "executar agora" do
//! painel) publica sem precisar conhecer o servidor HTTP.

use std::sync::OnceLock;

use kyrios_core::backup::{BackupObserver, BackupProfile, BackupRun};
use kyrios_core::executor::{RunObserver, Stream};
use kyrios_core::lease::Owner;
use kyrios_core::model::{HistoryEntry, Task};
use kyrios_core::scheduler::SchedulerHooks;
use serde::Serialize;
use serde_json::{json, Value};
use tokio::sync::broadcast;

#[derive(Clone, Debug)]
pub struct Event {
    pub name: &'static str,
    pub payload: Value,
}

fn bus() -> &'static broadcast::Sender<Event> {
    static BUS: OnceLock<broadcast::Sender<Event>> = OnceLock::new();
    // Log ao vivo é rajada: assinante lento perde linhas (Lagged) em vez de
    // segurar quem executa a tarefa.
    BUS.get_or_init(|| broadcast::channel(1024).0)
}

pub fn subscribe() -> broadcast::Receiver<Event> {
    bus().subscribe()
}

pub fn publish(name: &'static str, payload: impl Serialize) {
    // Sem assinante (ninguém com o painel aberto) o envio falha: não é erro.
    let _ = bus().send(Event { name, payload: serde_json::to_value(payload).unwrap_or(Value::Null) });
}

/// Escopo para receber o evento: a mesma leitura que a tela correspondente exige.
pub fn scope(name: &str) -> &'static str {
    match name.split("://").next().unwrap_or("") {
        "run" => "tasks:view",
        "backup" => "backups:view",
        "sync" => "sync:view",
        "retention" => "retention:view",
        _ => "monitor:view",
    }
}

/// Observador que publica no barramento. O serviço e o painel o usam.
pub struct BusHooks;

impl RunObserver for BusHooks {
    fn output(&self, task: &Task, stream: Stream, line: &str) {
        publish("run://output", json!({ "taskId": task.id, "stream": stream, "line": line }));
    }
}

impl BackupObserver for BusHooks {
    fn step(&self, p: &BackupProfile, database: &str) {
        publish("backup://step", json!({ "profileId": p.id, "database": database }));
    }
}

impl kyrios_core::sync::run::SyncObserver for BusHooks {
    fn progress(&self, p: &kyrios_core::sync::SyncProfile, done: usize, total: usize, rel: &str) {
        publish("sync://progress", json!({ "profileId": p.id, "done": done, "total": total, "rel": rel }));
    }
}

impl SchedulerHooks for BusHooks {
    fn on_finished(&self, e: &HistoryEntry) {
        publish("run://finished", e);
    }
    fn on_backup_finished(&self, r: &BackupRun) {
        publish("backup://finished", r);
    }
    fn on_retention_finished(&self, r: &kyrios_core::retention::repo::RetentionRun) {
        publish("retention://finished", r);
    }
    fn on_sync_finished(&self, r: &kyrios_core::sync::SyncRun) {
        publish("sync://finished", r);
    }
    fn on_ownership_change(&self, _owns: bool, _owner: Option<&Owner>) {
        publish("scheduler://ownership", ());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn publica_com_o_formato_da_janela_e_escopo_por_tela() {
        let mut rx = subscribe();
        BusHooks.on_ownership_change(true, None);
        publish("sync://progress", json!({ "profileId": "p", "done": 1, "total": 2, "rel": "a.txt" }));
        assert_eq!(rx.recv().await.unwrap().name, "scheduler://ownership");
        let e = rx.recv().await.unwrap();
        assert_eq!((e.name, e.payload["rel"].as_str()), ("sync://progress", Some("a.txt")));
        assert_eq!(scope("run://output"), "tasks:view");
        assert_eq!(scope("scheduler://ownership"), "monitor:view");
    }
}
