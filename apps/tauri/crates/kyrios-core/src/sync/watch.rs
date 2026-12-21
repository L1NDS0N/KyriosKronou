//! "Vigiar a pasta": sincroniza logo depois que a origem muda.
//!
//! Só o dono do lease vigia (mesma regra das execuções agendadas): GUI e
//! serviço vigiando juntos rodariam o mesmo sincronismo duas vezes. Rajadas
//! de eventos (um zip sendo gravado gera dezenas) viram uma execução só, depois
//! de `watch_debounce_ms` sem novidade. Mudança que chega com o sincronismo
//! já rodando não se perde: reagenda para depois que ele terminar.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};
use tokio::time::Instant;

use super::planner::{compile_excludes, is_excluded};
use super::SyncProfile;

pub const MIN_DEBOUNCE_MS: u64 = 250;
pub const MAX_DEBOUNCE_MS: u64 = 3_600_000;
pub const DEFAULT_DEBOUNCE_MS: u64 = 1500;

/// (perfil, espera) — a espera viaja com o aviso para o despachante não
/// precisar consultar o banco.
pub type Signal = (String, Duration);

struct Active {
    _watcher: RecommendedWatcher,
    /// O que, se mudar no perfil, exige recriar o vigia.
    fingerprint: String,
}

pub struct Watchers {
    tx: UnboundedSender<Signal>,
    active: HashMap<String, Active>,
}

fn fingerprint(p: &SyncProfile) -> String {
    format!("{}\u{0}{}\u{0}{}", p.source_path, p.excludes.join("\u{1}"), p.watch_debounce_ms)
}

impl Watchers {
    pub fn new(tx: UnboundedSender<Signal>) -> Self {
        Self { tx, active: HashMap::new() }
    }

    pub fn watching(&self) -> Vec<String> {
        let mut v: Vec<String> = self.active.keys().cloned().collect();
        v.sort();
        v
    }

    pub fn stop_all(&mut self) {
        if !self.active.is_empty() {
            tracing::info!(n = self.active.len(), "vigias de pasta desligados");
        }
        self.active.clear();
    }

    /// Deixa vigiando exatamente os perfis ativos com "vigiar" ligado.
    /// Origem inacessível só gera aviso no log; tenta de novo no próximo tique.
    pub fn reconcile(&mut self, profiles: &[SyncProfile], owns: bool) {
        if !owns {
            return self.stop_all();
        }
        let wanted: HashMap<&str, &SyncProfile> = profiles.iter().filter(|p| p.enabled && p.watch_enabled).map(|p| (p.id.as_str(), p)).collect();
        self.active.retain(|id, a| wanted.get(id.as_str()).is_some_and(|p| fingerprint(p) == a.fingerprint));
        for (id, p) in wanted {
            if self.active.contains_key(id) {
                continue;
            }
            match self.start(p) {
                Ok(w) => {
                    tracing::info!(profile = %p.name, source = %p.source_path, "vigiando pasta");
                    self.active.insert(id.to_string(), Active { _watcher: w, fingerprint: fingerprint(p) });
                }
                Err(e) => tracing::warn!(profile = %p.name, source = %p.source_path, "não foi possível vigiar a pasta: {e}"),
            }
        }
    }

    fn start(&self, p: &SyncProfile) -> notify::Result<RecommendedWatcher> {
        let root = PathBuf::from(&p.source_path);
        let excludes = compile_excludes(&p.excludes);
        let (tx, id) = (self.tx.clone(), p.id.clone());
        let delay = Duration::from_millis(p.watch_debounce_ms.clamp(MIN_DEBOUNCE_MS, MAX_DEBOUNCE_MS));
        let r2 = root.clone();
        let mut w = notify::recommended_watcher(move |res: notify::Result<Event>| {
            let Ok(ev) = res else { return };
            // Leitura não muda nada; sem isto o próprio sincronismo lendo a
            // origem dispararia outro sincronismo.
            if matches!(ev.kind, EventKind::Access(_)) {
                return;
            }
            let relevant = ev.paths.is_empty()
                || ev.paths.iter().any(|path| {
                    let rel = path.strip_prefix(&r2).map(|r| r.to_string_lossy().replace('\\', "/")).unwrap_or_default();
                    rel.is_empty() || !is_excluded(&rel, &excludes)
                });
            if relevant {
                let _ = tx.send((id.clone(), delay));
            }
        })?;
        w.watch(&root, RecursiveMode::Recursive)?;
        Ok(w)
    }
}

/// Despachante: junta os avisos por perfil e chama `fire` quando o perfil
/// fica `espera` sem novidade. `fire` devolve `false` se não pôde começar
/// (já rodando): o perfil é reagendado, para a mudança não se perder.
pub async fn dispatch(mut rx: UnboundedReceiver<Signal>, mut fire: impl FnMut(&str) -> bool) {
    let mut due: HashMap<String, (Instant, Duration)> = HashMap::new();
    loop {
        let next = due.values().map(|(at, _)| *at).min();
        tokio::select! {
            msg = rx.recv() => match msg {
                Some((id, delay)) => { due.insert(id, (Instant::now() + delay, delay)); }
                None => break,
            },
            _ = async { match next { Some(at) => tokio::time::sleep_until(at).await, None => std::future::pending().await } } => {
                let now = Instant::now();
                let ready: Vec<String> = due.iter().filter(|(_, (at, _))| *at <= now).map(|(id, _)| id.clone()).collect();
                for id in ready {
                    let (_, delay) = due.remove(&id).unwrap();
                    if !fire(&id) {
                        due.insert(id, (now + delay.max(Duration::from_secs(2)), delay));
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    fn profile(src: &std::path::Path, watch: bool) -> SyncProfile {
        serde_json::from_value(serde_json::json!({
            "id": "p1", "name": "P", "description": "", "sourcePath": src.display().to_string(),
            "dest": {"engine": "local", "path": "/tmp/nao-usado"}, "mode": "incremental", "mirror": false,
            "excludes": ["*.tmp"], "retention": {}, "cronExpression": "", "triggerTaskId": null, "triggerOnFailure": false,
            "enabled": true, "watchEnabled": watch, "watchDebounceMs": 300,
            "createdAt": "2026-01-01T00:00:00Z", "updatedAt": "2026-01-01T00:00:00Z", "lastRun": null, "lastStatus": null
        }))
        .unwrap()
    }

    async fn wait_until(mut f: impl FnMut() -> bool) -> bool {
        for _ in 0..60 {
            if f() {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        false
    }

    #[tokio::test]
    async fn rajada_vira_um_disparo_e_excluidos_nao_disparam() {
        let d = tempfile::tempdir().unwrap();
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let fired = Arc::new(Mutex::new(Vec::<String>::new()));
        let f2 = fired.clone();
        tokio::spawn(dispatch(rx, move |id| { f2.lock().unwrap().push(id.to_string()); true }));
        let mut w = Watchers::new(tx);
        w.reconcile(&[profile(d.path(), true)], true);
        assert_eq!(w.watching(), vec!["p1"]);

        std::fs::write(d.path().join("lixo.tmp"), b"x").unwrap();
        tokio::time::sleep(Duration::from_millis(700)).await;
        assert!(fired.lock().unwrap().is_empty(), "arquivo excluído não dispara");

        for i in 0..10 {
            std::fs::write(d.path().join(format!("f{i}.txt")), b"x").unwrap();
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(wait_until(|| !fired.lock().unwrap().is_empty()).await);
        tokio::time::sleep(Duration::from_millis(600)).await;
        assert_eq!(*fired.lock().unwrap(), vec!["p1"], "uma execução para a rajada inteira");
    }

    #[tokio::test]
    async fn sem_lease_ou_desligado_nao_vigia() {
        let d = tempfile::tempdir().unwrap();
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let mut w = Watchers::new(tx);
        w.reconcile(&[profile(d.path(), true)], false);
        assert!(w.watching().is_empty());
        w.reconcile(&[profile(d.path(), true)], true);
        assert_eq!(w.watching().len(), 1);
        w.reconcile(&[profile(d.path(), false)], true);
        assert!(w.watching().is_empty());
        let mut gone = profile(&d.path().join("nao-existe"), true);
        gone.enabled = true;
        w.reconcile(&[gone], true);
        assert!(w.watching().is_empty(), "origem inexistente só avisa");
    }

    #[tokio::test]
    async fn ocupado_reagenda_em_vez_de_perder() {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let calls = Arc::new(Mutex::new(0));
        let c2 = calls.clone();
        // Primeira tentativa: "já rodando"; a seguinte começa.
        tokio::spawn(dispatch(rx, move |_| { let mut n = c2.lock().unwrap(); *n += 1; *n > 1 }));
        tx.send(("p".into(), Duration::from_millis(50))).unwrap();
        assert!(wait_until(|| *calls.lock().unwrap() >= 2).await);
    }
}
