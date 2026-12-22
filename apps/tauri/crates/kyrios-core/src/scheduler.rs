//! Motor do agendador, o mesmo na GUI e no serviço.
//!
//! A cada `TICK_SECS` renova o lease (ver `lease.rs`); só o dono executa. Uma
//! tarefa dispara no máximo uma vez por minuto do cron e nunca se sobrepõe a si
//! mesma — uma execução lenta não ganha uma segunda cópia no minuto seguinte.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{DateTime, Local, Timelike};
use libsql::Connection;

use crate::backup::repo::BackupRepo;
use crate::sync::run::SyncObserver;
use crate::sync::{SyncProfile, SyncRepo, SyncRun};
use crate::retention::repo::{self as retention_repo, RetentionProfile, RetentionRepo, RetentionRun};
use crate::backup::{self, BackupObserver, BackupProfile, BackupRun, BackupStatus, DbResult, ToolPaths};

use crate::cron::CronSchedule;
use crate::executor::{self, RunObserver, Stream};
use crate::runs::{self, LiveStatus, RunKind};
use crate::lease::{Lease, Owner, Role, TICK_SECS};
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
/// Quantas execuções (tarefa, backup, sincronismo, retenção) estão em curso
/// NESTE processo. A atualização recusa instalar com algo rodando: o
/// instalador fecha o app e deixaria um backup ou cópia pela metade.
static RUNNING: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

pub fn running_work() -> usize {
    RUNNING.load(std::sync::atomic::Ordering::SeqCst)
}

/// Conta enquanto viver; o Drop desconta mesmo em erro ou panic.
pub struct WorkGuard(());

impl WorkGuard {
    pub fn new() -> Self {
        RUNNING.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        WorkGuard(())
    }
}

impl Default for WorkGuard {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for WorkGuard {
    fn drop(&mut self) {
        RUNNING.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

pub async fn run_and_record(conn: &Connection, task: &Task, observer: &dyn RunObserver) -> Result<HistoryEntry> {
    let _work = WorkGuard::new();
    let live = runs::start(conn, RunKind::Task, &task.id, &task.name).await;
    live.expect_steps(1);
    live.step(&format!("runs.step.script|{}", task.script_path));
    let entry = executor::run(task, &runs::Tap { inner: observer, live: &live }).await;
    let status = if entry.status == crate::model::RunStatus::Success { LiveStatus::Success } else { LiveStatus::Failed };
    live.finish(status, &entry.message).await;
    let history = HistoryRepo(conn);
    history.insert(&entry).await?;
    history.prune(HISTORY_KEEP).await?;
    Ok(entry)
}

/// Roda um perfil de backup e grava o histórico. Senha ilegível (perfil
/// copiado de outra máquina: DPAPI é por máquina) vira execução com erro
/// registrada, não silêncio.
pub async fn run_backup_and_record(conn: &Connection, profile: &BackupProfile, tools: &ToolPaths, obs: &dyn BackupObserver) -> Result<BackupRun> {
    let _work = WorkGuard::new();
    let live = runs::start(conn, RunKind::Backup, &profile.id, &profile.name).await;
    let targets = profile.targets.iter().filter(|t| t.enabled).count();
    live.expect_steps(profile.databases.len().max(1) * (1 + targets));
    let run = match BackupRepo::secrets(profile) {
        Ok(secrets) => backup::run_profile(profile, &secrets, tools, &runs::Tap { inner: obs, live: &live }).await,
        Err(e) => BackupRun {
            id: uuid::Uuid::new_v4().to_string(),
            profile_id: profile.id.clone(),
            profile_name: profile.name.clone(),
            started_at: chrono::Utc::now(),
            duration_ms: 0,
            status: BackupStatus::Error,
            total_size: 0,
            learned_host_keys: vec![],
            results: vec![DbResult { database: String::new(), success: false, message: e.code().into(), file_path: None, size: 0, remote_only: false, uploads: vec![] }],
        },
    };
    for r in &run.results {
        let stream = if r.success { Stream::Stdout } else { Stream::Stderr };
        live.output(stream, &format!("{}: {}", r.database, r.message));
        for u in r.uploads.iter().filter(|u| !u.success) {
            live.output(Stream::Stderr, &format!("{} → {}: {}", r.database, u.target, u.message));
        }
    }
    let status = match run.status {
        BackupStatus::Success => LiveStatus::Success,
        BackupStatus::Partial => LiveStatus::Partial,
        BackupStatus::Error => LiveStatus::Failed,
    };
    // `finish` antes de qualquer `?`: erro de banco daqui em diante não deixa
    // a execução "rodando" até virar abandonada.
    live.finish(status, "").await;
    let repo = BackupRepo(conn);
    for (target, key) in &run.learned_host_keys {
        repo.pin_host_key(target, key).await?;
    }
    repo.record(&run).await?;
    Ok(run)
}

pub fn due_backups<'a>(profiles: &'a [BackupProfile], now: &DateTime<Local>) -> Vec<&'a BackupProfile> {
    profiles
        .iter()
        .filter(|p| p.enabled)
        .filter(|p| CronSchedule::parse(&p.cron_expression).map(|c| c.matches(now)).unwrap_or(false))
        .collect()
}

pub fn due_retention<'a>(profiles: &'a [RetentionProfile], now: &DateTime<Local>) -> Vec<&'a RetentionProfile> {
    profiles
        .iter()
        .filter(|p| p.enabled)
        .filter(|p| CronSchedule::parse(&p.cron_expression).map(|c| c.matches(now)).unwrap_or(false))
        .collect()
}

/// Sem cron = só por tarefa ou manual.
pub fn due_syncs<'a>(profiles: &'a [SyncProfile], now: &DateTime<Local>) -> Vec<&'a SyncProfile> {
    profiles
        .iter()
        .filter(|p| p.enabled && !p.cron_expression.is_empty())
        .filter(|p| CronSchedule::parse(&p.cron_expression).map(|c| c.matches(now)).unwrap_or(false))
        .collect()
}

/// Roda os sincronismos presos à tarefa e avisa cada um. Erro de banco só
/// vai para o log: a tarefa em si já foi registrada.
pub async fn run_task_syncs<H: SchedulerHooks>(conn: &Connection, entry: &HistoryEntry, hooks: &H) {
    match crate::sync::run::after_task(conn, entry, hooks).await {
        Ok(runs) => runs.iter().for_each(|r| hooks.on_sync_finished(r)),
        Err(e) => tracing::error!("sincronismo após {}: {e}", entry.task_name),
    }
}

/// Quem quer saber o que o agendador fez (janela, log do serviço).
pub trait SchedulerHooks: RunObserver + BackupObserver + SyncObserver {
    fn on_finished(&self, _entry: &HistoryEntry) {}
    fn on_backup_finished(&self, _run: &BackupRun) {}
    fn on_retention_finished(&self, _run: &RetentionRun) {}
    fn on_sync_finished(&self, _run: &SyncRun) {}
    fn on_ownership_change(&self, _owns: bool, _owner: Option<&Owner>) {}
}

/// Evita disparo duplo no mesmo minuto e sobreposição da mesma tarefa.
#[derive(Default)]
pub struct FireGuard {
    last_minute: HashMap<String, DateTime<Local>>,
    running: HashSet<String>,
}

impl FireGuard {
    pub fn try_start(&mut self, task_id: &str, minute: DateTime<Local>) -> bool {
        if self.running.contains(task_id) || self.last_minute.get(task_id) == Some(&minute) {
            return false;
        }
        self.last_minute.insert(task_id.to_string(), minute);
        self.running.insert(task_id.to_string());
        true
    }
    /// Para o vigia de pasta: sem trava por minuto (várias mudanças no mesmo
    /// minuto são execuções legítimas), só impede sobreposição.
    pub fn try_start_now(&mut self, key: &str) -> bool {
        self.running.insert(key.to_string())
    }
    pub fn is_running(&self, key: &str) -> bool {
        self.running.contains(key)
    }
    pub fn finish(&mut self, task_id: &str) {
        self.running.remove(task_id);
    }
}

/// Executa o alvo de um pedido como o "executar agora" da janela e devolve
/// (status, mensagem) para o pedido.
async fn run_requested<H: SchedulerHooks>(conn: &Connection, req: &crate::requests::RunRequest, hooks: &H) -> Result<(String, String)> {
    match req.kind {
        RunKind::Task => {
            let task = TaskRepo(conn).get(&req.target_id).await?;
            let entry = run_and_record(conn, &task, hooks).await?;
            hooks.on_finished(&entry);
            run_task_syncs(conn, &entry, hooks).await;
            Ok((entry.status.as_str().into(), entry.message))
        }
        RunKind::Backup => {
            let profile = BackupRepo(conn).get(&req.target_id).await?;
            let tools = crate::backup::tools::load(conn).await.unwrap_or_default().paths();
            let run = run_backup_and_record(conn, &profile, &tools, hooks).await?;
            hooks.on_backup_finished(&run);
            Ok((run.status.as_str().into(), String::new()))
        }
        RunKind::Sync => {
            let profile = SyncRepo(conn).get(&req.target_id).await?;
            let run = crate::sync::run::run_and_record(conn, &profile, "manual", hooks).await?;
            hooks.on_sync_finished(&run);
            Ok((run.status.clone(), run.error.clone().unwrap_or_default()))
        }
        RunKind::Retention => {
            let profile = RetentionRepo(conn).get(&req.target_id).await?;
            let run = retention_repo::run_and_record(conn, &profile).await?;
            hooks.on_retention_finished(&run);
            Ok((run.status.clone(), run.error.clone().unwrap_or_default()))
        }
        RunKind::Memory => Err(crate::Error::Validation("kind".into())),
    }
}

pub struct Scheduler<H: SchedulerHooks + 'static> {
    conn: Connection,
    role: Role,
    hooks: Arc<H>,
    guard: Arc<Mutex<FireGuard>>,
    owns: bool,
    /// Criado no primeiro tique (precisa do runtime para o despachante).
    watchers: Option<crate::sync::watch::Watchers>,
    /// Última leitura de cada pasta da Rede (vira borda para pré/pós).
    network_hooks: Arc<tokio::sync::Mutex<crate::syncthing::hooks::Bridge>>,
    /// Estado do gatilho por consumo da limpeza de RAM (histerese).
    memory_usage: crate::memory::trigger::UsageTrigger,
    memory_cleaner: Arc<dyn crate::memory::sys::Cleaner>,
}

impl<H: SchedulerHooks + 'static> Scheduler<H> {
    pub fn new(conn: Connection, role: Role, hooks: Arc<H>) -> Self {
        Self {
            conn,
            role,
            hooks,
            guard: Default::default(),
            owns: false,
            watchers: None,
            network_hooks: Default::default(),
            memory_usage: Default::default(),
            memory_cleaner: Arc::new(crate::memory::sys::SystemCleaner),
        }
    }

    /// Para testes: limpeza de RAM contra um sistema falso.
    pub fn with_memory_cleaner(mut self, cleaner: Arc<dyn crate::memory::sys::Cleaner>) -> Self {
        self.memory_cleaner = cleaner;
        self
    }

    /// Um tique: renova o lease e, se for o dono, dispara o que venceu.
    pub async fn tick(&mut self) -> Result<bool> {
        let lease = Lease::new(&self.conn, self.role);
        let owns = lease.refresh().await?;
        if owns != self.owns {
            self.owns = owns;
            let owner = lease.owner().await.ok().flatten();
            tracing::info!(role = self.role.as_str(), owns, "lease do agendador mudou");
            self.hooks.on_ownership_change(owns, owner.as_ref());
        }
        if !owns {
            if let Some(w) = &mut self.watchers {
                w.stop_all();
            }
            return Ok(false);
        }
        let now = Local::now().with_second(0).and_then(|t| t.with_nanosecond(0)).expect("minuto válido");
        // Antes do cron: o pedido manual não espera o que venceu neste minuto.
        if let Err(e) = self.requests_tick().await {
            tracing::warn!("pedidos de execução: {e}");
        }
        let tasks = TaskRepo(&self.conn).list().await?;
        for task in due_tasks(&tasks, &now).into_iter().cloned() {
            if !self.guard.lock().unwrap().try_start(&task.id, now) {
                continue;
            }
            let (conn, hooks, guard) = (self.conn.clone(), self.hooks.clone(), self.guard.clone());
            tokio::spawn(async move {
                match run_and_record(&conn, &task, hooks.as_ref()).await {
                    Ok(entry) => {
                        hooks.on_finished(&entry);
                        run_task_syncs(&conn, &entry, hooks.as_ref()).await;
                    }
                    Err(e) => tracing::error!("falha ao registrar {}: {e}", task.name),
                }
                guard.lock().unwrap().finish(&task.id);
            });
        }
        for profile in due_backups(&BackupRepo(&self.conn).list().await?, &now).into_iter().cloned() {
            let key = format!("backup:{}", profile.id);
            if !self.guard.lock().unwrap().try_start(&key, now) {
                continue;
            }
            let (conn, hooks, guard) = (self.conn.clone(), self.hooks.clone(), self.guard.clone());
            tokio::spawn(async move {
                let tools = crate::backup::tools::load(&conn).await.unwrap_or_default().paths();
                match run_backup_and_record(&conn, &profile, &tools, hooks.as_ref()).await {
                    Ok(run) => hooks.on_backup_finished(&run),
                    Err(e) => tracing::error!("falha ao registrar backup {}: {e}", profile.name),
                }
                guard.lock().unwrap().finish(&key);
            });
        }
        for profile in due_retention(&RetentionRepo(&self.conn).list().await?, &now).into_iter().cloned() {
            let key = format!("retention:{}", profile.id);
            if !self.guard.lock().unwrap().try_start(&key, now) {
                continue;
            }
            let (conn, hooks, guard) = (self.conn.clone(), self.hooks.clone(), self.guard.clone());
            tokio::spawn(async move {
                match retention_repo::run_and_record(&conn, &profile).await {
                    Ok(run) => hooks.on_retention_finished(&run),
                    Err(e) => tracing::error!("falha ao registrar retenção {}: {e}", profile.name),
                }
                guard.lock().unwrap().finish(&key);
            });
        }
        // Limpeza de RAM: só o serviço. Na GUI de um usuário comum faltaria
        // o privilégio das listas standby/modificada e a execução sairia
        // pela metade; o pedido manual espera o serviço (ou vence).
        if self.role == Role::Service {
            if let Err(e) = self.memory_tick(&now).await {
                tracing::warn!("limpeza de RAM: {e}");
            }
        }
        let syncs = SyncRepo(&self.conn).list().await?;
        if self.watchers.is_none() {
            self.watchers = Some(self.spawn_watch_dispatcher());
        }
        if let Some(w) = &mut self.watchers {
            w.reconcile(&syncs, true);
        }
        for profile in due_syncs(&syncs, &now).into_iter().cloned() {
            let key = format!("sync:{}", profile.id);
            if !self.guard.lock().unwrap().try_start(&key, now) {
                continue;
            }
            let (conn, hooks, guard) = (self.conn.clone(), self.hooks.clone(), self.guard.clone());
            tokio::spawn(async move {
                match crate::sync::run::run_and_record(&conn, &profile, "schedule", hooks.as_ref()).await {
                    Ok(run) => hooks.on_sync_finished(&run),
                    Err(e) => tracing::error!("falha ao registrar sincronismo {}: {e}", profile.name),
                }
                guard.lock().unwrap().finish(&key);
            });
        }
        self.spawn_network_hooks().await?;
        Ok(true)
    }

    /// "Executar agora" pedido pela CLI (`requests.rs`). Passa pelo mesmo
    /// `FireGuard` do cron: alvo já rodando neste processo vira `busy`, nunca
    /// uma segunda cópia em paralelo.
    async fn requests_tick(&self) -> Result<()> {
        use crate::requests::{self, RequestStatus};
        for req in requests::take_pending(&self.conn, self.role.as_str(), chrono::Utc::now().timestamp_millis()).await? {
            let key = match req.kind {
                RunKind::Task => req.target_id.clone(),
                RunKind::Backup => format!("backup:{}", req.target_id),
                RunKind::Sync => format!("sync:{}", req.target_id),
                RunKind::Retention => format!("retention:{}", req.target_id),
                RunKind::Memory => {
                    requests::finish(&self.conn, &req.id, RequestStatus::Missing, None, "").await?;
                    continue;
                }
            };
            if !self.guard.lock().unwrap().try_start_now(&key) {
                requests::finish(&self.conn, &req.id, RequestStatus::Busy, None, "").await?;
                continue;
            }
            tracing::info!(kind = req.kind.as_str(), target = %req.target_id, by = %req.requested_by, "execução pedida");
            let (conn, hooks, guard) = (self.conn.clone(), self.hooks.clone(), self.guard.clone());
            tokio::spawn(async move {
                let outcome = run_requested(&conn, &req, hooks.as_ref()).await;
                let r = match outcome {
                    Ok((status, message)) => requests::finish(&conn, &req.id, RequestStatus::Done, Some(&status), &message).await,
                    Err(crate::Error::TaskNotFound(_) | crate::Error::BackupProfileNotFound(_) | crate::Error::SyncProfileNotFound(_) | crate::Error::RetentionProfileNotFound(_)) => {
                        requests::finish(&conn, &req.id, RequestStatus::Missing, None, "").await
                    }
                    Err(e) => requests::finish(&conn, &req.id, RequestStatus::Done, Some("error"), e.code()).await,
                };
                if let Err(e) = r {
                    tracing::error!("não fechou o pedido {}: {e}", req.id);
                }
                guard.lock().unwrap().finish(&key);
            });
        }
        Ok(())
    }

    /// Pedido manual, cron ou consumo — nessa ordem; uma limpeza por vez.
    async fn memory_tick(&mut self, minute: &DateTime<Local>) -> Result<()> {
        use crate::memory::{self, trigger::schedule_due, TriggerMode};
        const KEY: &str = "memory";
        if self.guard.lock().unwrap().is_running(KEY) {
            return Ok(());
        }
        let cfg = memory::load(&self.conn).await?;
        let now_ms = chrono::Utc::now().timestamp_millis();
        let fire = if let Some(req) = memory::take_request(&self.conn, now_ms).await? {
            tracing::info!(by = req.by.as_str(), "limpeza de RAM pedida");
            self.guard.lock().unwrap().try_start_now(KEY).then_some("manual")
        } else if schedule_due(&cfg, minute) {
            let last = memory::last_run_ms(&self.conn).await?;
            (memory::trigger::schedule_gap_ok(last, now_ms) && self.guard.lock().unwrap().try_start(KEY, *minute)).then_some("schedule")
        } else if cfg.enabled && cfg.trigger == TriggerMode::Usage {
            let cleaner = self.memory_cleaner.clone();
            let load = tokio::task::spawn_blocking(move || cleaner.snapshot()).await.map_err(|_| crate::Error::Memory("memory.readFailed".into()))??.load_percent;
            let last = memory::last_run_ms(&self.conn).await?;
            (self.memory_usage.observe(&cfg, now_ms, load, last) && self.guard.lock().unwrap().try_start_now(KEY)).then_some("usage")
        } else {
            self.memory_usage = Default::default();
            None
        };
        let Some(trigger) = fire else { return Ok(()) };
        let (conn, guard, cleaner) = (self.conn.clone(), self.guard.clone(), self.memory_cleaner.clone());
        tokio::spawn(async move {
            if let Err(e) = memory::run_and_record(&conn, &cfg, trigger, cleaner).await {
                tracing::error!("falha ao registrar limpeza de RAM: {e}");
            }
            guard.lock().unwrap().finish(KEY);
        });
        Ok(())
    }

    /// Tarefa antes/depois do sincronismo das pastas da Rede e compactação.
    /// Fora do caminho do tique: a leitura do progresso vai ao daemon e não
    /// pode atrasar o que agenda. Sem pasta configurada nem procura o daemon.
    async fn spawn_network_hooks(&self) -> Result<()> {
        use crate::syncthing::{compress::Compressor, daemon::Daemon, hooks::HooksRepo};
        if HooksRepo(&self.conn).all().await?.is_empty() {
            return Ok(());
        }
        let key = "network:hooks".to_string();
        if !self.guard.lock().unwrap().try_start_now(&key) {
            return Ok(());
        }
        let (conn, hooks, guard, bridge) = (self.conn.clone(), self.hooks.clone(), self.guard.clone(), self.network_hooks.clone());
        tokio::spawn(async move {
            if let Some((client, _)) = Daemon::new(crate::syncthing::home()).find_running().await {
                let run = |task: Task| {
                    let (conn, hooks) = (conn.clone(), hooks.clone());
                    async move {
                        match run_and_record(&conn, &task, hooks.as_ref()).await {
                            Ok(entry) => {
                                hooks.on_finished(&entry);
                                run_task_syncs(&conn, &entry, hooks.as_ref()).await;
                                entry.status == crate::model::RunStatus::Success
                            }
                            Err(e) => {
                                tracing::error!("falha ao registrar {}: {e}", task.name);
                                false
                            }
                        }
                    }
                };
                let compressor = Compressor::configured(&conn).await;
                if let Err(e) = bridge.lock().await.check(&conn, &client, &compressor, run).await {
                    tracing::warn!("verificação do sincronismo da rede falhou: {e}");
                }
            }
            guard.lock().unwrap().finish(&key);
        });
        Ok(())
    }

    /// Despachante do vigia: dispara o sincronismo com gatilho `watch` se o
    /// perfil não estiver rodando (senão o vigia reagenda).
    fn spawn_watch_dispatcher(&self) -> crate::sync::watch::Watchers {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let (conn, hooks, guard) = (self.conn.clone(), self.hooks.clone(), self.guard.clone());
        tokio::spawn(crate::sync::watch::dispatch(rx, move |id| {
            let key = format!("sync:{id}");
            if !guard.lock().unwrap().try_start_now(&key) {
                return false;
            }
            let (conn, hooks, guard, id) = (conn.clone(), hooks.clone(), guard.clone(), id.to_string());
            tokio::spawn(async move {
                // Relê o perfil: pode ter sido desligado ou editado desde o aviso.
                match SyncRepo(&conn).get(&id).await {
                    Ok(p) if p.enabled && p.watch_enabled => match crate::sync::run::run_and_record(&conn, &p, "watch", hooks.as_ref()).await {
                        Ok(run) => hooks.on_sync_finished(&run),
                        Err(e) => tracing::error!("falha ao registrar sincronismo {}: {e}", p.name),
                    },
                    _ => {}
                }
                guard.lock().unwrap().finish(&key);
            });
            true
        }));
        crate::sync::watch::Watchers::new(tx)
    }

    /// Laço até `shutdown` resolver; solta o lease na saída para o outro
    /// processo assumir sem esperar o heartbeat vencer.
    pub async fn run_until(mut self, shutdown: impl std::future::Future<Output = ()>) {
        tokio::pin!(shutdown);
        loop {
            if let Err(e) = self.tick().await {
                tracing::error!(role = self.role.as_str(), "tique do agendador falhou: {e}");
            }
            tokio::select! {
                _ = &mut shutdown => break,
                _ = tokio::time::sleep(Duration::from_secs(TICK_SECS)) => {}
            }
        }
        if let Err(e) = Lease::new(&self.conn, self.role).release().await {
            tracing::warn!("não soltou o lease: {e}");
        }
    }

    pub async fn run_forever(self) {
        self.run_until(std::future::pending()).await
    }
}

#[cfg(test)]
mod work_tests {
    #[test]
    fn contador_desconta_mesmo_em_panic() {
        // Outros testes rodam execuções em paralelo e mexem no mesmo contador:
        // mede o próprio efeito, não o valor absoluto.
        use super::{WorkGuard, RUNNING};
        use std::sync::atomic::Ordering::SeqCst;
        let a = WorkGuard::new();
        assert!(super::running_work() >= 1);
        drop(a);
        let r = std::panic::catch_unwind(|| {
            let _g = WorkGuard::new();
            panic!("falha no meio");
        });
        assert!(r.is_err());
        // Uma contagem que vazasse ficaria presa acima de zero para sempre;
        // aqui o guard foi solto pelo unwind, então o valor volta a cair.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while RUNNING.load(SeqCst) > 0 && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(RUNNING.load(SeqCst), 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::ScriptKind;
    use chrono::{TimeZone, Utc};
    use crate::db::{Db, DbConfig};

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

    #[test]
    fn guarda_nao_repete_o_minuto_nem_sobrepoe() {
        let mut g = FireGuard::default();
        let m1 = Local.with_ymd_and_hms(2026, 12, 10, 3, 0, 0).unwrap();
        let m2 = Local.with_ymd_and_hms(2026, 12, 10, 3, 1, 0).unwrap();
        assert!(g.try_start("a", m1));
        assert!(!g.try_start("a", m1), "mesmo minuto, tique seguinte");
        assert!(!g.try_start("a", m2), "ainda rodando");
        g.finish("a");
        assert!(!g.try_start("a", m1));
        assert!(g.try_start("a", m2));
    }

    struct Quiet;
    impl RunObserver for Quiet {}
    impl crate::backup::BackupObserver for Quiet {}
    impl crate::sync::run::SyncObserver for Quiet {}
    impl SchedulerHooks for Quiet {}

    #[tokio::test]
    async fn gui_passiva_nao_executa_quando_o_servico_e_dono() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = DbConfig::Local { path: dir.path().join("k.db") };
        let db = Db::open(&cfg).await.unwrap();
        // O "serviço" precisa ser um processo vivo de verdade, checado pelo
        // `is_pid_alive` real. Antes era o PID 1, que no Windows não existe
        // (lá a GUI via o dono morto e tomava o lease: falha só do teste).
        let mut alive = crate::testutil::live_process();
        let svc = Lease::with_pid(db.conn(), Role::Service, alive.id());
        assert!(svc.refresh().await.unwrap());
        let mut gui = Scheduler::new(db.conn().clone(), Role::Gui, Arc::new(Quiet));
        assert!(!gui.tick().await.unwrap());
        let mut service = Scheduler::new(db.conn().clone(), Role::Service, Arc::new(Quiet));
        assert!(!service.tick().await.unwrap(), "segundo serviço também espera");
        alive.kill().unwrap();
        alive.wait().unwrap();
        assert!(gui.tick().await.unwrap(), "serviço morto: a GUI assume");
    }

    #[tokio::test]
    async fn pedido_manual_so_o_dono_executa_e_nunca_em_paralelo() {
        use crate::requests::{self, RequestStatus};
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&DbConfig::Local { path: dir.path().join("k.db") }).await.unwrap();
        let (src, dst) = (dir.path().join("src"), dir.path().join("dst"));
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("a.txt"), b"oi").unwrap();
        let input: crate::sync::SyncInput = serde_json::from_value(serde_json::json!({
            "name": "Manual", "sourcePath": src.display().to_string(), "dest": {"engine": "local", "path": dst.display().to_string()}
        })).unwrap();
        let p = SyncRepo(db.conn()).create(input).await.unwrap();
        let mut alive = crate::testutil::live_process();
        assert!(Lease::with_pid(db.conn(), Role::Service, alive.id()).refresh().await.unwrap());
        let req = requests::request(db.conn(), RunKind::Sync, &p.id, "cli:teste").await.unwrap();
        // GUI passiva não consome o pedido.
        let mut gui = Scheduler::new(db.conn().clone(), Role::Gui, Arc::new(Quiet));
        assert!(!gui.tick().await.unwrap());
        assert_eq!(requests::get(db.conn(), &req.id).await.unwrap().unwrap().status, RequestStatus::Pending);
        alive.kill().unwrap();
        alive.wait().unwrap();
        // Dono executa, com o mesmo guarda das execuções agendadas.
        let mut owner = Scheduler::new(db.conn().clone(), Role::Gui, Arc::new(Quiet));
        assert!(owner.tick().await.unwrap());
        let mut done = None;
        for _ in 0..200 {
            let r = requests::get(db.conn(), &req.id).await.unwrap().unwrap();
            if r.status.is_final() {
                done = Some(r);
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        let done = done.expect("pedido terminou");
        assert_eq!((done.status, done.run_status.as_deref(), done.taken_by.as_deref()), (RequestStatus::Done, Some("success"), Some(format!("gui:{}", std::process::id()).as_str())));
        assert!(dst.join("a.txt").exists());
        // Alvo já rodando no dono: o pedido vira `busy`, sem segunda cópia.
        owner.guard.lock().unwrap().try_start_now(&format!("sync:{}", p.id));
        let again = requests::request(db.conn(), RunKind::Sync, &p.id, "cli:teste").await.unwrap();
        owner.requests_tick().await.unwrap();
        assert_eq!(requests::get(db.conn(), &again.id).await.unwrap().unwrap().status, RequestStatus::Busy);
    }

    #[tokio::test]
    async fn dono_do_lease_vigia_a_pasta_e_sincroniza_sozinho() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&DbConfig::Local { path: dir.path().join("k.db") }).await.unwrap();
        let (src, dst) = (dir.path().join("src"), dir.path().join("dst"));
        std::fs::create_dir_all(&src).unwrap();
        let input: crate::sync::SyncInput = serde_json::from_value(serde_json::json!({
            "name": "Vigiado", "sourcePath": src.display().to_string(), "dest": {"engine": "local", "path": dst.display().to_string()},
            "watchEnabled": true, "watchDebounceMs": 300
        })).unwrap();
        SyncRepo(db.conn()).create(input).await.unwrap();
        let mut s = Scheduler::new(db.conn().clone(), Role::Service, Arc::new(Quiet));
        assert!(s.tick().await.unwrap());
        std::fs::write(src.join("novo.txt"), b"oi").unwrap();
        let mut ok = false;
        // 10 s de teto: com o workspace inteiro testando em paralelo, 4 s já
        // estourou (medido). Sai assim que o arquivo chega.
        for _ in 0..200 {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            if dst.join("novo.txt").exists() {
                ok = true;
                break;
            }
        }
        assert!(ok, "mudança na origem chegou ao destino sem agenda");
        let h = SyncRepo(db.conn()).history(5).await.unwrap();
        assert_eq!(h[0].trigger, "watch");
    }

    /// Sistema falso para a limpeza de RAM: uso fixo, conta as limpezas.
    struct FakeRam {
        load: u8,
        cleans: std::sync::atomic::AtomicUsize,
    }
    impl crate::memory::sys::Cleaner for FakeRam {
        fn snapshot(&self) -> Result<crate::memory::sys::MemSnapshot> {
            Ok(crate::memory::sys::MemSnapshot { total: 100, available: 100 - self.load as u64, load_percent: self.load })
        }
        fn clean(&self, _: &crate::memory::sys::CleanOptions) -> crate::memory::sys::CleanReport {
            self.cleans.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            crate::memory::sys::CleanReport { steps_ok: 1, ..Default::default() }
        }
    }

    async fn wait_memory_runs(conn: &Connection, n: usize) -> usize {
        for _ in 0..100 {
            let h = crate::memory::history(conn, 10).await.unwrap();
            if h.len() >= n {
                return h.len();
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        crate::memory::history(conn, 10).await.unwrap().len()
    }

    #[tokio::test]
    async fn limpeza_de_ram_por_consumo_roda_no_servico_uma_vez_ate_rearmar() {
        use crate::memory::{self, MemoryConfig, TriggerMode};
        let db = Db::open(&DbConfig::Memory).await.unwrap();
        memory::save(db.conn(), MemoryConfig { enabled: true, trigger: TriggerMode::Usage, sustain_secs: 0, ..Default::default() }).await.unwrap();
        let ram = Arc::new(FakeRam { load: 95, cleans: Default::default() });
        let mut s = Scheduler::new(db.conn().clone(), Role::Service, Arc::new(Quiet)).with_memory_cleaner(ram.clone());
        assert!(s.tick().await.unwrap());
        assert_eq!(wait_memory_runs(db.conn(), 1).await, 1);
        assert_eq!(memory::history(db.conn(), 1).await.unwrap()[0].trigger, "usage");
        // Uso continua alto: desarmado, não limpa de novo.
        s.tick().await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        assert_eq!(ram.cleans.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn pedido_manual_so_o_servico_executa() {
        use crate::memory;
        let db = Db::open(&DbConfig::Memory).await.unwrap();
        let ram = Arc::new(FakeRam { load: 40, cleans: Default::default() });
        memory::request_run(db.conn(), "window").await.unwrap();
        // GUI dona do lease (sem serviço): o pedido fica esperando.
        let mut gui = Scheduler::new(db.conn().clone(), Role::Gui, Arc::new(Quiet)).with_memory_cleaner(ram.clone());
        assert!(gui.tick().await.unwrap());
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        assert_eq!(ram.cleans.load(std::sync::atomic::Ordering::SeqCst), 0);
        assert!(memory::status(db.conn()).await.unwrap().pending.is_some());
        let mut svc = Scheduler::new(db.conn().clone(), Role::Service, Arc::new(Quiet)).with_memory_cleaner(ram.clone());
        assert!(svc.tick().await.unwrap(), "serviço toma o lease da GUI");
        assert_eq!(wait_memory_runs(db.conn(), 1).await, 1);
        assert_eq!(memory::history(db.conn(), 1).await.unwrap()[0].trigger, "manual");
        assert!(memory::status(db.conn()).await.unwrap().pending.is_none());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn execucao_aparece_no_registro_ao_vivo_com_a_saida() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&DbConfig::Local { path: dir.path().join("k.db") }).await.unwrap();
        let mut task = t("* * * * *", true);
        task.script_path = "/bin/echo".into();
        task.arguments = vec!["olá do serviço".into()];
        let entry = run_and_record(db.conn(), &task, &Quiet).await.unwrap();
        assert_eq!(entry.status, crate::model::RunStatus::Success);
        let recent = crate::runs::recent(db.conn()).await.unwrap();
        assert_eq!(recent.len(), 1);
        assert_eq!(recent[0].target_id, task.id);
        assert_eq!(recent[0].status, crate::runs::LiveStatus::Success);
        let d = crate::runs::detail(db.conn(), &recent[0].run_id, 0).await.unwrap().unwrap();
        assert_eq!(d.lines[0].text, "olá do serviço");
        assert_eq!(d.steps[0].label, "runs.step.script|/bin/echo");
    }

}
