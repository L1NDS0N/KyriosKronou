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

/// Até quantos minutos de atraso do próprio laço são recuperados. Mais que
/// isto é máquina suspensa ou relógio acertado, não um tique lento.
const CATCH_UP_MINUTES: i64 = 10;

/// Minutos do cron a conferir neste tique: os que passaram desde o último, não
/// só o atual. O tique espera o banco (até 5 s por consulta ocupada) e podia
/// pular um minuto inteiro — e o backup das 3h com ele.
///
/// Relógio que voltou alguns minutos (acerto de hora) não repete o que já foi
/// conferido. A conta é por instante: a volta do horário de verão não entra aqui.
pub fn minutes_to_check(last: Option<DateTime<Local>>, now: DateTime<Local>) -> Vec<DateTime<Local>> {
    let Some(last) = last else { return vec![now] };
    let gap = (now - last).num_minutes();
    match gap {
        0 => vec![now],
        1..=CATCH_UP_MINUTES => (0..gap).rev().map(|i| now - chrono::Duration::minutes(i)).collect(),
        g if (-CATCH_UP_MINUTES..0).contains(&g) => vec![],
        g => {
            tracing::warn!(minutes = g, "agendador ficou parado (máquina suspensa ou relógio alterado): o que venceu nesse intervalo não rodou");
            vec![now]
        }
    }
}

fn fires(cron: &str, minutes: &[DateTime<Local>]) -> bool {
    CronSchedule::parse(cron).map(|c| minutes.iter().any(|m| c.matches(m))).unwrap_or(false)
}

/// Tarefas que devem rodar em algum dos `minutes`. Expressão inválida no banco é
/// ignorada (a validação de entrada impede, mas o banco pode ter sido editado).
pub fn due_tasks<'a>(tasks: &'a [Task], minutes: &[DateTime<Local>]) -> Vec<&'a Task> {
    tasks
        .iter()
        .filter(|t| t.enabled)
        .filter(|t| fires(&t.cron_expression, minutes))
        .collect()
}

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

/// Roda uma tarefa e grava o resultado.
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

pub fn due_backups<'a>(profiles: &'a [BackupProfile], minutes: &[DateTime<Local>]) -> Vec<&'a BackupProfile> {
    profiles
        .iter()
        .filter(|p| p.enabled)
        .filter(|p| fires(&p.cron_expression, minutes))
        .collect()
}

pub fn due_retention<'a>(profiles: &'a [RetentionProfile], minutes: &[DateTime<Local>]) -> Vec<&'a RetentionProfile> {
    profiles
        .iter()
        .filter(|p| p.enabled)
        .filter(|p| fires(&p.cron_expression, minutes))
        .collect()
}

/// Sem cron = só por tarefa ou manual.
pub fn due_syncs<'a>(profiles: &'a [SyncProfile], minutes: &[DateTime<Local>]) -> Vec<&'a SyncProfile> {
    profiles
        .iter()
        .filter(|p| p.enabled && !p.cron_expression.is_empty())
        .filter(|p| fires(&p.cron_expression, minutes))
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

/// Vez de um alvo no [`FireGuard`]. Devolvida no `Drop`: se a execução der
/// pânico, o alvo não fica "rodando" até o serviço reiniciar (o `finish` no
/// fim da tarefa nunca era chamado, e o backup não disparava mais).
struct Turn {
    guard: Arc<Mutex<FireGuard>>,
    key: String,
}

impl Drop for Turn {
    fn drop(&mut self) {
        self.guard.lock().unwrap_or_else(|e| e.into_inner()).finish(&self.key);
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
    /// Último minuto conferido como dono (ver [`minutes_to_check`]).
    last_minute: Option<DateTime<Local>>,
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
            last_minute: None,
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
            self.last_minute = None;
            if let Some(w) = &mut self.watchers {
                w.stop_all();
            }
            return Ok(false);
        }
        let now = Local::now().with_second(0).and_then(|t| t.with_nanosecond(0)).expect("minuto válido");
        let minutes = minutes_to_check(self.last_minute, now);
        self.last_minute = Some(self.last_minute.map_or(now, |l| if minutes.is_empty() { l } else { now }));
        // Cada tipo por si: um perfil ilegível no banco não pode calar os
        // outros. Com um `?` só, uma linha estragada de backup parava também a
        // retenção e o sincronismo, a cada tique, para sempre.
        let note = |what: &str, r: Result<()>| {
            if let Err(e) = r {
                tracing::error!("agendador, {what}: {e}");
            }
        };
        // Antes do cron: o pedido manual não espera o que venceu neste minuto.
        note("pedidos de execução", self.requests_tick().await);
        note("tarefas", self.tasks_tick(&minutes, now).await);
        note("backups", self.backups_tick(&minutes, now).await);
        note("retenção", self.retention_tick(&minutes, now).await);
        // Limpeza de RAM: só o serviço. Na GUI de um usuário comum faltaria
        // o privilégio das listas standby/modificada e a execução sairia
        // pela metade; o pedido manual espera o serviço (ou vence).
        if self.role == Role::Service {
            note("limpeza de RAM", self.memory_tick(&now).await);
        }
        note("sincronismos", self.syncs_tick(&minutes, now).await);
        note("rede", self.spawn_network_hooks().await);
        Ok(true)
    }

    /// Vez do alvo neste minuto, ou `None` se já rodou, está rodando aqui ou
    /// está com o outro processo (a troca de lease entre janela e serviço não
    /// espera o que a janela começou).
    async fn turn(&self, kind: RunKind, target_id: &str, key: String, minute: DateTime<Local>) -> Option<Turn> {
        if !self.guard.lock().unwrap().try_start(&key, minute) {
            return None;
        }
        let turn = Turn { guard: self.guard.clone(), key };
        // Banco ocupado aqui não pode custar o backup: na dúvida, roda.
        if runs::elsewhere(&self.conn, kind, target_id, Some(minute.timestamp_millis())).await.unwrap_or(false) {
            tracing::info!(kind = kind.as_str(), target = %target_id, "já executado pelo outro processo; não repete");
            return None;
        }
        Some(turn)
    }

    async fn tasks_tick(&self, minutes: &[DateTime<Local>], now: DateTime<Local>) -> Result<()> {
        let tasks = TaskRepo(&self.conn).list().await?;
        for task in due_tasks(&tasks, minutes).into_iter().cloned() {
            let Some(turn) = self.turn(RunKind::Task, &task.id, task.id.clone(), now).await else { continue };
            let (conn, hooks) = (self.conn.clone(), self.hooks.clone());
            tokio::spawn(async move {
                let _turn = turn;
                match run_and_record(&conn, &task, hooks.as_ref()).await {
                    Ok(entry) => {
                        hooks.on_finished(&entry);
                        run_task_syncs(&conn, &entry, hooks.as_ref()).await;
                    }
                    Err(e) => tracing::error!("falha ao registrar {}: {e}", task.name),
                }
            });
        }
        Ok(())
    }

    async fn backups_tick(&self, minutes: &[DateTime<Local>], now: DateTime<Local>) -> Result<()> {
        for profile in due_backups(&BackupRepo(&self.conn).list().await?, minutes).into_iter().cloned() {
            let Some(turn) = self.turn(RunKind::Backup, &profile.id, format!("backup:{}", profile.id), now).await else { continue };
            let (conn, hooks) = (self.conn.clone(), self.hooks.clone());
            tokio::spawn(async move {
                let _turn = turn;
                let tools = crate::backup::tools::load(&conn).await.unwrap_or_default().paths();
                match run_backup_and_record(&conn, &profile, &tools, hooks.as_ref()).await {
                    Ok(run) => hooks.on_backup_finished(&run),
                    Err(e) => tracing::error!("falha ao registrar backup {}: {e}", profile.name),
                }
            });
        }
        Ok(())
    }

    async fn retention_tick(&self, minutes: &[DateTime<Local>], now: DateTime<Local>) -> Result<()> {
        for profile in due_retention(&RetentionRepo(&self.conn).list().await?, minutes).into_iter().cloned() {
            let Some(turn) = self.turn(RunKind::Retention, &profile.id, format!("retention:{}", profile.id), now).await else { continue };
            let (conn, hooks) = (self.conn.clone(), self.hooks.clone());
            tokio::spawn(async move {
                let _turn = turn;
                match retention_repo::run_and_record(&conn, &profile).await {
                    Ok(run) => hooks.on_retention_finished(&run),
                    Err(e) => tracing::error!("falha ao registrar retenção {}: {e}", profile.name),
                }
            });
        }
        Ok(())
    }

    async fn syncs_tick(&mut self, minutes: &[DateTime<Local>], now: DateTime<Local>) -> Result<()> {
        let syncs = SyncRepo(&self.conn).list().await?;
        if self.watchers.is_none() {
            self.watchers = Some(self.spawn_watch_dispatcher());
        }
        if let Some(w) = &mut self.watchers {
            w.reconcile(&syncs, true);
        }
        for profile in due_syncs(&syncs, minutes).into_iter().cloned() {
            let Some(turn) = self.turn(RunKind::Sync, &profile.id, format!("sync:{}", profile.id), now).await else { continue };
            let (conn, hooks) = (self.conn.clone(), self.hooks.clone());
            tokio::spawn(async move {
                let _turn = turn;
                match crate::sync::run::run_and_record(&conn, &profile, "schedule", hooks.as_ref()).await {
                    Ok(run) => hooks.on_sync_finished(&run),
                    Err(e) => tracing::error!("falha ao registrar sincronismo {}: {e}", profile.name),
                }
            });
        }
        Ok(())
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
            let started = self.guard.lock().unwrap().try_start_now(&key);
            let turn = started.then(|| Turn { guard: self.guard.clone(), key });
            if turn.is_none() || runs::elsewhere(&self.conn, req.kind, &req.target_id, None).await? {
                requests::finish(&self.conn, &req.id, RequestStatus::Busy, None, "").await?;
                continue;
            }
            tracing::info!(kind = req.kind.as_str(), target = %req.target_id, by = %req.requested_by, "execução pedida");
            let (conn, hooks) = (self.conn.clone(), self.hooks.clone());
            tokio::spawn(async move {
                let _turn = turn;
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
        let (conn, cleaner) = (self.conn.clone(), self.memory_cleaner.clone());
        let turn = Turn { guard: self.guard.clone(), key: KEY.into() };
        tokio::spawn(async move {
            let _turn = turn;
            if let Err(e) = memory::run_and_record(&conn, &cfg, trigger, cleaner).await {
                tracing::error!("falha ao registrar limpeza de RAM: {e}");
            }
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
        let (conn, hooks, bridge) = (self.conn.clone(), self.hooks.clone(), self.network_hooks.clone());
        let turn = Turn { guard: self.guard.clone(), key };
        tokio::spawn(async move {
            let _turn = turn;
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
            let turn = Turn { guard: guard.clone(), key };
            let (conn, hooks, id) = (conn.clone(), hooks.clone(), id.to_string());
            tokio::spawn(async move {
                let _turn = turn;
                // Relê o perfil: pode ter sido desligado ou editado desde o aviso.
                match SyncRepo(&conn).get(&id).await {
                    Ok(p) if p.enabled && p.watch_enabled => match crate::sync::run::run_and_record(&conn, &p, "watch", hooks.as_ref()).await {
                        Ok(run) => hooks.on_sync_finished(&run),
                        Err(e) => tracing::error!("falha ao registrar sincronismo {}: {e}", p.name),
                    },
                    _ => {}
                }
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
        let due = due_tasks(&tasks, &[now]);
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

    #[test]
    fn tique_atrasado_recupera_o_minuto_e_relogio_que_volta_nao_repete() {
        let at = |h, m| Local.with_ymd_and_hms(2026, 12, 10, h, m, 0).unwrap();
        assert_eq!(minutes_to_check(None, at(3, 0)), [at(3, 0)], "ao subir, só o minuto atual");
        assert_eq!(minutes_to_check(Some(at(3, 0)), at(3, 0)), [at(3, 0)]);
        assert_eq!(minutes_to_check(Some(at(2, 59)), at(3, 1)), [at(3, 0), at(3, 1)], "o das 3h não se perde");
        assert!(minutes_to_check(Some(at(3, 1)), at(3, 0)).is_empty(), "relógio voltou: já conferido");
        assert_eq!(minutes_to_check(Some(at(2, 0)), at(8, 0)), [at(8, 0)], "máquina suspensa: não dispara tudo de uma vez");
        let tasks = vec![t("0 3 * * *", true)];
        assert_eq!(due_tasks(&tasks, &minutes_to_check(Some(at(2, 59)), at(3, 1))).len(), 1);
    }

    /// Uma linha estragada de um tipo parava todos os que vinham depois.
    #[tokio::test]
    async fn perfil_ilegivel_nao_cala_os_outros_tipos() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&DbConfig::Local { path: dir.path().join("k.db") }).await.unwrap();
        db.conn().execute("INSERT INTO backup_profiles (id, name, cron_expression, data) VALUES ('x', 'x', '* * * * *', '{estragado')", ()).await.unwrap();
        let (src, dst) = (dir.path().join("src"), dir.path().join("dst"));
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("a.txt"), b"oi").unwrap();
        let input: crate::sync::SyncInput = serde_json::from_value(serde_json::json!({
            "name": "S", "sourcePath": src.display().to_string(), "dest": {"engine": "local", "path": dst.display().to_string()}, "cronExpression": "* * * * *"
        })).unwrap();
        SyncRepo(db.conn()).create(input).await.unwrap();
        let mut s = Scheduler::new(db.conn().clone(), Role::Service, Arc::new(Quiet));
        assert!(s.tick().await.unwrap());
        for _ in 0..200 {
            if dst.join("a.txt").exists() {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        panic!("o sincronismo não rodou");
    }

    /// A janela disparou o backup das 3h e o serviço tomou o lease no mesmo
    /// minuto (ou com o backup ainda rodando): sem isto, dois dumps ao mesmo tempo.
    #[tokio::test]
    async fn execucao_do_outro_processo_vivo_nao_e_repetida() {
        let db = Db::open(&DbConfig::Memory).await.unwrap();
        let c = db.conn();
        let minute = Utc::now().timestamp_millis() - 5_000;
        let mut other = crate::testutil::live_process();
        let put = |id: &'static str, pid: u32, status: &'static str| {
            let c = c.clone();
            async move {
                let now = Utc::now().timestamp_millis();
                c.execute("DELETE FROM live_runs", ()).await.unwrap();
                c.execute(
                    "INSERT INTO live_runs (id, kind, target_id, name, status, started_at, ended_at, updated_at, pid) VALUES (?1, 'backup', 'b', 'B', ?2, ?3, NULLIF(?4, 0), ?3, ?5)",
                    libsql::params![id, status, now, if status == "running" { 0 } else { now }, pid as i64],
                )
                .await
                .unwrap();
            }
        };
        let blocked = || runs::elsewhere(c, RunKind::Backup, "b", Some(minute));
        put("1", other.id(), "running").await;
        assert!(blocked().await.unwrap(), "o outro ainda está rodando");
        assert!(!runs::elsewhere(c, RunKind::Task, "b", Some(minute)).await.unwrap(), "outro tipo não conta");
        put("2", other.id(), "success").await;
        assert!(blocked().await.unwrap(), "já terminou neste minuto");
        assert!(!runs::elsewhere(c, RunKind::Backup, "b", None).await.unwrap(), "pedido manual só olha o que está rodando");
        put("3", std::process::id(), "running").await;
        assert!(!blocked().await.unwrap(), "o deste processo é com o FireGuard");
        put("4", u32::MAX - 7, "running").await;
        assert!(!blocked().await.unwrap(), "processo morto no meio: roda de novo");
        other.kill().unwrap();
        other.wait().unwrap();
    }

    #[tokio::test]
    async fn panico_na_execucao_devolve_a_vez() {
        let guard: Arc<Mutex<FireGuard>> = Default::default();
        assert!(guard.lock().unwrap().try_start_now("k"));
        let turn = Turn { guard: guard.clone(), key: "k".into() };
        let r = tokio::spawn(async move {
            let _turn = turn;
            panic!("no meio");
        })
        .await;
        assert!(r.is_err() && !guard.lock().unwrap().is_running("k"));
    }
}
