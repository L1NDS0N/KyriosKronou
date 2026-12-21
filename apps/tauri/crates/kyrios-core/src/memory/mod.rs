//! Limpeza de memória RAM (issue #7).
//!
//! Configuração única em `app_meta` (`memory_cleanup`), histórico em
//! `memory_history`. Quem executa é sempre o **serviço** dono do lease
//! (`scheduler.rs`): limpar as listas standby/modificada exige
//! `SeProfileSingleProcessPrivilege`, que a conta do usuário não tem. A
//! janela e o painel web só configuram e pedem "limpar agora", por uma linha
//! em `app_meta` que o serviço consome no tique seguinte.

pub mod sys;
pub mod trigger;

use std::sync::Arc;
use std::time::Instant;

use chrono::{DateTime, SecondsFormat, Utc};
use libsql::{params, Connection};
use serde::{Deserialize, Serialize};

use crate::cron::CronSchedule;
use crate::lease::{Lease, Role, STALE_MS};
use crate::runs::{self, LiveStatus, RunKind};
use crate::{Error, Result};
use sys::{CleanOptions, CleanReport, Cleaner, MemSnapshot};

const CONFIG_KEY: &str = "memory_cleanup";
const REQUEST_KEY: &str = "memory_cleanup_request";
pub const HISTORY_KEEP: u32 = 1000;
/// Pedido manual que o serviço não pegou em 10 min (serviço parado) é
/// descartado: limpar horas depois, quando o serviço voltar, surpreenderia.
pub const REQUEST_TTL_MS: i64 = 10 * 60_000;
/// Id do alvo nas execuções ao vivo (há uma configuração só).
pub const TARGET_ID: &str = "memory";
const MAX_EXCLUDED: usize = 200;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TriggerMode {
    #[default]
    Schedule,
    Usage,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MemoryConfig {
    /// Liga os gatilhos automáticos. "Limpar agora" funciona desligado.
    pub enabled: bool,
    pub trigger: TriggerMode,
    pub cron_expression: String,
    /// Uso (%) a partir do qual conta como acima do limite.
    pub threshold_percent: u8,
    /// Rearma só quando o uso cai abaixo de `limite − histerese`.
    pub hysteresis_percent: u8,
    /// Tempo seguido acima do limite antes de limpar (amostra a cada tique, 15 s).
    pub sustain_secs: u32,
    /// Intervalo mínimo entre limpezas no modo por consumo.
    pub cooldown_minutes: u32,
    pub empty_working_sets: bool,
    pub flush_modified: bool,
    pub purge_standby: bool,
    pub combine_pages: bool,
    pub excluded_processes: Vec<String>,
}

impl Default for MemoryConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            trigger: TriggerMode::Schedule,
            cron_expression: "0 3 * * *".into(),
            threshold_percent: 85,
            hysteresis_percent: 5,
            sustain_secs: 60,
            cooldown_minutes: 30,
            empty_working_sets: true,
            flush_modified: true,
            purge_standby: true,
            combine_pages: false,
            excluded_processes: vec![],
        }
    }
}

/// Menor distância entre duas limpezas agendadas. Decisão do usuário: descartar
/// a lista standby obriga o Windows a reler do disco o que estava em cache, e
/// um cron a cada minuto deixaria a máquina lenta sem ganho.
pub const MIN_SCHEDULE_GAP_MINUTES: i64 = 15;

fn invalid(code: &str) -> Error {
    Error::Memory(code.into())
}

impl MemoryConfig {
    /// Confere e normaliza (lista de exclusão sem vazios nem repetidos).
    pub fn validated(mut self) -> Result<Self> {
        if !(50..=99).contains(&self.threshold_percent) {
            return Err(invalid("memory.invalidThreshold"));
        }
        if !(1..=30).contains(&self.hysteresis_percent) {
            return Err(invalid("memory.invalidHysteresis"));
        }
        if self.sustain_secs > 3600 {
            return Err(invalid("memory.invalidSustain"));
        }
        if !(1..=1440).contains(&self.cooldown_minutes) {
            return Err(invalid("memory.invalidCooldown"));
        }
        if !(self.empty_working_sets || self.flush_modified || self.purge_standby || self.combine_pages) {
            return Err(invalid("memory.noAction"));
        }
        self.cron_expression = self.cron_expression.trim().to_string();
        if self.trigger == TriggerMode::Schedule || !self.cron_expression.is_empty() {
            let cron = CronSchedule::parse(&self.cron_expression)?;
            if trigger::shortest_gap_minutes(&cron).is_some_and(|gap| gap < MIN_SCHEDULE_GAP_MINUTES) {
                return Err(invalid("memory.scheduleTooFrequent"));
            }
        }
        let mut seen = std::collections::HashSet::new();
        let mut list = Vec::new();
        for raw in &self.excluded_processes {
            let name = raw.trim();
            let key = sys::normalize_process_name(name);
            if key.is_empty() {
                continue;
            }
            if name.chars().count() > 260 {
                return Err(invalid("memory.invalidProcess"));
            }
            if seen.insert(key) {
                list.push(name.to_string());
            }
        }
        if list.len() > MAX_EXCLUDED {
            return Err(invalid("memory.tooManyProcesses"));
        }
        self.excluded_processes = list;
        Ok(self)
    }

    pub fn clean_options(&self) -> CleanOptions {
        CleanOptions {
            empty_working_sets: self.empty_working_sets,
            flush_modified: self.flush_modified,
            purge_standby: self.purge_standby,
            combine_pages: self.combine_pages,
            excluded: self.excluded_processes.clone(),
        }
    }
}

pub async fn load(conn: &Connection) -> Result<MemoryConfig> {
    let mut rows = conn.query("SELECT value FROM app_meta WHERE key = ?1", params![CONFIG_KEY]).await?;
    Ok(match rows.next().await? {
        // JSON estragado não derruba o agendador: volta ao padrão (desligado).
        Some(r) => serde_json::from_str(&r.get::<String>(0)?).unwrap_or_default(),
        None => MemoryConfig::default(),
    })
}

pub async fn save(conn: &Connection, cfg: MemoryConfig) -> Result<MemoryConfig> {
    let cfg = cfg.validated()?;
    conn.execute(
        "INSERT INTO app_meta (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![CONFIG_KEY, serde_json::to_string(&cfg)?],
    )
    .await?;
    Ok(cfg)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryRun {
    pub id: String,
    pub started_at: DateTime<Utc>,
    /// schedule, usage ou manual.
    pub trigger: String,
    pub duration_ms: u64,
    /// success, partial (algum passo falhou) ou error.
    pub status: String,
    pub before: Option<MemSnapshot>,
    pub after: Option<MemSnapshot>,
    /// Disponível depois − antes, em bytes (pode ser negativo: outro processo
    /// alocou no meio).
    pub freed: i64,
    pub report: CleanReport,
}

fn ts(d: &DateTime<Utc>) -> String {
    // Mesmo formato sempre: a ordenação por texto vale como ordenação por data.
    d.to_rfc3339_opts(SecondsFormat::Millis, true)
}

pub async fn history(conn: &Connection, limit: u32) -> Result<Vec<MemoryRun>> {
    let mut rows = conn.query("SELECT data FROM memory_history ORDER BY started_at DESC LIMIT ?1", params![limit.min(HISTORY_KEEP) as i64]).await?;
    let mut out = Vec::new();
    while let Some(r) = rows.next().await? {
        if let Ok(run) = serde_json::from_str(&r.get::<String>(0)?) {
            out.push(run);
        }
    }
    Ok(out)
}

/// Início da última limpeza, em ms (para o intervalo mínimo).
pub async fn last_run_ms(conn: &Connection) -> Result<Option<i64>> {
    let mut rows = conn.query("SELECT started_at FROM memory_history ORDER BY started_at DESC LIMIT 1", ()).await?;
    Ok(match rows.next().await? {
        Some(r) => DateTime::parse_from_rfc3339(&r.get::<String>(0)?).ok().map(|d| d.timestamp_millis()),
        None => None,
    })
}

async fn record(conn: &Connection, run: &MemoryRun) -> Result<()> {
    conn.execute(
        "INSERT INTO memory_history (id, started_at, trigger, status, data) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![run.id.clone(), ts(&run.started_at), run.trigger.clone(), run.status.clone(), serde_json::to_string(run)?],
    )
    .await?;
    conn.execute(
        "DELETE FROM memory_history WHERE id NOT IN (SELECT id FROM memory_history ORDER BY started_at DESC LIMIT ?1)",
        params![HISTORY_KEEP as i64],
    )
    .await?;
    Ok(())
}

fn status_of(r: &CleanReport) -> &'static str {
    if r.errors.is_empty() {
        "success"
    } else if r.steps_ok > 0 {
        "partial"
    } else {
        "error"
    }
}

/// Limpa e grava. A leitura antes/depois e a limpeza rodam fora do runtime
/// (`EmptyWorkingSet` em centenas de processos bloqueia).
pub async fn run_and_record(conn: &Connection, cfg: &MemoryConfig, trigger: &str, cleaner: Arc<dyn Cleaner>) -> Result<MemoryRun> {
    let _work = crate::scheduler::WorkGuard::new();
    let started_at = Utc::now();
    let clock = Instant::now();
    let live = runs::start(conn, RunKind::Memory, TARGET_ID, "RAM").await;
    live.expect_steps(1);
    live.step(&format!("runs.step.memory|{trigger}"));
    let opts = cfg.clean_options();
    let outcome = tokio::task::spawn_blocking(move || {
        let before = cleaner.snapshot();
        let report = cleaner.clean(&opts);
        let after = cleaner.snapshot();
        (before, report, after)
    })
    .await;
    let (before, mut report, after) = match outcome {
        Ok(x) => x,
        Err(_) => (Err(invalid("memory.readFailed")), CleanReport { errors: vec!["memory.cleanPanicked".into()], ..Default::default() }, Err(invalid("memory.readFailed"))),
    };
    if before.is_err() || after.is_err() {
        report.errors.push("memory.readFailed".into());
    }
    let (before, after) = (before.ok(), after.ok());
    let freed = match (before, after) {
        (Some(b), Some(a)) => a.available as i64 - b.available as i64,
        _ => 0,
    };
    let run = MemoryRun {
        id: uuid::Uuid::new_v4().to_string(),
        started_at,
        trigger: trigger.to_string(),
        duration_ms: clock.elapsed().as_millis() as u64,
        status: status_of(&report).into(),
        before,
        after,
        freed,
        report,
    };
    if let (Some(b), Some(a)) = (before, after) {
        live.output(crate::executor::Stream::Stdout, &format!("{} → {} MB ({}% → {}%)", b.available >> 20, a.available >> 20, b.load_percent, a.load_percent));
    }
    live.output(crate::executor::Stream::Stdout, &format!("trimmed={} excluded={} inaccessible={}", run.report.trimmed, run.report.excluded, run.report.inaccessible));
    for e in &run.report.errors {
        live.output(crate::executor::Stream::Stderr, e);
    }
    let status = match run.status.as_str() {
        "success" => LiveStatus::Success,
        "partial" => LiveStatus::Partial,
        _ => LiveStatus::Failed,
    };
    // `finish` antes de qualquer `?` (ver retenção).
    live.finish(status, run.report.errors.first().map(String::as_str).unwrap_or("")).await;
    record(conn, &run).await?;
    tracing::info!(target: "audit", trigger, status = run.status.as_str(), freed = run.freed, "limpeza de RAM");
    Ok(run)
}

// ---- Pedido manual -------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunRequest {
    pub id: String,
    pub requested_at: i64,
    /// Quem pediu (`window` ou `web:<login>`), para o log.
    pub by: String,
}

/// Pede uma limpeza ao serviço. Um pedido pendente é substituído (dois
/// cliques = uma limpeza).
pub async fn request_run(conn: &Connection, by: &str) -> Result<RunRequest> {
    let req = RunRequest { id: uuid::Uuid::new_v4().to_string(), requested_at: Utc::now().timestamp_millis(), by: by.to_string() };
    conn.execute(
        "INSERT INTO app_meta (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![REQUEST_KEY, serde_json::to_string(&req)?],
    )
    .await?;
    tracing::info!(target: "audit", by, "limpeza de RAM pedida ao serviço");
    Ok(req)
}

async fn read_request(conn: &Connection) -> Result<Option<RunRequest>> {
    let mut rows = conn.query("SELECT value FROM app_meta WHERE key = ?1", params![REQUEST_KEY]).await?;
    Ok(match rows.next().await? {
        Some(r) => serde_json::from_str(&r.get::<String>(0)?).ok(),
        None => None,
    })
}

/// Consome o pedido (lê e apaga numa transação: GUI e serviço nunca pegam o
/// mesmo pedido). Vencido = apagado e ignorado.
pub async fn take_request(conn: &Connection, now_ms: i64) -> Result<Option<RunRequest>> {
    let tx = crate::db::transaction(conn).await?;
    let mut rows = tx.query("SELECT value FROM app_meta WHERE key = ?1", params![REQUEST_KEY]).await?;
    let raw = match rows.next().await? {
        Some(r) => Some(r.get::<String>(0)?),
        None => None,
    };
    drop(rows);
    let Some(raw) = raw else { return Ok(None) };
    tx.execute("DELETE FROM app_meta WHERE key = ?1", params![REQUEST_KEY]).await?;
    tx.commit().await?;
    Ok(serde_json::from_str::<RunRequest>(&raw).ok().filter(|r| now_ms - r.requested_at <= REQUEST_TTL_MS))
}

// ---- Estado para a tela ----------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryStatus {
    /// Leitura agora, feita por quem pergunta (não exige privilégio).
    pub current: Option<MemSnapshot>,
    /// O serviço está vivo e é dono do lease: só ele limpa.
    pub service_active: bool,
    /// "Limpar agora" ainda não consumido pelo serviço.
    pub pending: Option<RunRequest>,
    pub last_run: Option<MemoryRun>,
}

pub fn service_owns(owner: Option<&crate::lease::Owner>, now_ms: i64) -> bool {
    owner.is_some_and(|o| o.role == Role::Service && now_ms - o.ts <= STALE_MS)
}

pub async fn status(conn: &Connection) -> Result<MemoryStatus> {
    let now = Utc::now().timestamp_millis();
    let owner = Lease::new(conn, Role::Gui).owner().await?;
    let pending = read_request(conn).await?.filter(|r| now - r.requested_at <= REQUEST_TTL_MS);
    let current = tokio::task::spawn_blocking(sys::snapshot).await.ok().and_then(|r| r.ok());
    Ok(MemoryStatus { current, service_active: service_owns(owner.as_ref(), now), pending, last_run: history(conn, 1).await?.into_iter().next() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{Db, DbConfig};
    use std::sync::Mutex;

    /// Sistema falso: memória disponível sobe a cada leitura.
    struct Fake {
        reads: Mutex<u64>,
        report: CleanReport,
        seen: Mutex<Option<CleanOptions>>,
    }
    impl Cleaner for Fake {
        fn snapshot(&self) -> Result<MemSnapshot> {
            let mut r = self.reads.lock().unwrap();
            *r += 1;
            Ok(MemSnapshot::from_bytes(8 << 30, (*r) << 30))
        }
        fn clean(&self, opts: &CleanOptions) -> CleanReport {
            *self.seen.lock().unwrap() = Some(opts.clone());
            self.report.clone()
        }
    }
    fn fake(report: CleanReport) -> Arc<Fake> {
        Arc::new(Fake { reads: Mutex::new(0), report, seen: Mutex::new(None) })
    }

    #[test]
    fn validacao_recusa_limites_absurdos_e_normaliza_a_lista() {
        let base = MemoryConfig::default();
        assert!(MemoryConfig { threshold_percent: 100, ..base.clone() }.validated().is_err());
        assert!(MemoryConfig { threshold_percent: 49, ..base.clone() }.validated().is_err());
        assert!(MemoryConfig { hysteresis_percent: 0, ..base.clone() }.validated().is_err());
        assert!(MemoryConfig { cooldown_minutes: 0, ..base.clone() }.validated().is_err());
        assert!(MemoryConfig { cron_expression: "lixo".into(), ..base.clone() }.validated().is_err());
        // Agendada: no mínimo 15 min entre duas limpezas, inclusive na virada da hora.
        for cron in ["* * * * *", "*/5 * * * *", "0,10 * * * *", "50,55 * * * *", "0,14 3 * * *"] {
            let err = MemoryConfig { cron_expression: cron.into(), ..base.clone() }.validated().unwrap_err();
            assert_eq!(err.to_string(), "memory.scheduleTooFrequent", "{cron}");
        }
        for cron in ["*/15 * * * *", "0,15,30,45 * * * *", "0 3 * * *", "0,15 3 * * *"] {
            assert!(MemoryConfig { cron_expression: cron.into(), ..base.clone() }.validated().is_ok(), "{cron}");
        }
        // Por consumo, cron vazio é aceito.
        assert!(MemoryConfig { trigger: TriggerMode::Usage, cron_expression: " ".into(), ..base.clone() }.validated().is_ok());
        let none = MemoryConfig { empty_working_sets: false, flush_modified: false, purge_standby: false, combine_pages: false, ..base.clone() };
        assert_eq!(none.validated().unwrap_err().to_string(), "memory.noAction");
        let c = MemoryConfig { excluded_processes: vec![" chrome.exe ".into(), "Chrome".into(), "".into(), "sql.exe".into()], ..base }.validated().unwrap();
        assert_eq!(c.excluded_processes, vec!["chrome.exe".to_string(), "sql.exe".into()]);
    }

    #[tokio::test]
    async fn configuracao_grava_e_le_e_json_estragado_volta_ao_padrao() {
        let db = Db::open(&DbConfig::Memory).await.unwrap();
        assert_eq!(load(db.conn()).await.unwrap(), MemoryConfig::default());
        let c = MemoryConfig { enabled: true, trigger: TriggerMode::Usage, threshold_percent: 90, ..Default::default() };
        save(db.conn(), c.clone()).await.unwrap();
        assert_eq!(load(db.conn()).await.unwrap(), c);
        assert!(save(db.conn(), MemoryConfig { threshold_percent: 5, ..c }).await.is_err());
        db.conn().execute("UPDATE app_meta SET value = '{x' WHERE key = 'memory_cleanup'", ()).await.unwrap();
        assert!(!load(db.conn()).await.unwrap().enabled);
    }

    #[tokio::test]
    async fn execucao_registra_antes_depois_gatilho_e_vai_para_o_ao_vivo() {
        let db = Db::open(&DbConfig::Memory).await.unwrap();
        let cfg = MemoryConfig { excluded_processes: vec!["sqlservr".into()], ..Default::default() };
        let f = fake(CleanReport { trimmed: 40, excluded: 1, steps_ok: 3, ..Default::default() });
        let run = run_and_record(db.conn(), &cfg, "usage", f.clone()).await.unwrap();
        assert_eq!(run.status, "success");
        assert_eq!(run.trigger, "usage");
        assert_eq!(run.before.unwrap().available, 1 << 30);
        assert_eq!(run.after.unwrap().available, 2 << 30);
        assert_eq!(run.freed, 1 << 30);
        assert_eq!(f.seen.lock().unwrap().as_ref().unwrap().excluded, vec!["sqlservr".to_string()]);
        let h = history(db.conn(), 10).await.unwrap();
        assert_eq!(h, vec![run.clone()]);
        assert_eq!(last_run_ms(db.conn()).await.unwrap(), Some(run.started_at.timestamp_millis()));
        let live = crate::runs::recent(db.conn()).await.unwrap();
        assert_eq!(live[0].kind, RunKind::Memory);
        assert_eq!(live[0].status, LiveStatus::Success);
    }

    #[tokio::test]
    async fn erro_parcial_e_total() {
        let db = Db::open(&DbConfig::Memory).await.unwrap();
        let cfg = MemoryConfig::default();
        let partial = CleanReport { trimmed: 3, steps_ok: 1, errors: vec!["memory.needsService".into()], ..Default::default() };
        assert_eq!(run_and_record(db.conn(), &cfg, "manual", fake(partial)).await.unwrap().status, "partial");
        let total = CleanReport { errors: vec!["memory.unsupported".into()], ..Default::default() };
        let r = run_and_record(db.conn(), &cfg, "schedule", fake(total)).await.unwrap();
        assert_eq!(r.status, "error");
        assert_eq!(history(db.conn(), 10).await.unwrap()[0].id, r.id, "mais recente primeiro");
    }

    #[tokio::test]
    async fn pedido_manual_e_consumido_uma_vez_e_vence() {
        let db = Db::open(&DbConfig::Memory).await.unwrap();
        let now = Utc::now().timestamp_millis();
        let req = request_run(db.conn(), "window").await.unwrap();
        assert_eq!(status(db.conn()).await.unwrap().pending, Some(req.clone()));
        assert_eq!(take_request(db.conn(), now).await.unwrap(), Some(req));
        assert_eq!(take_request(db.conn(), now).await.unwrap(), None);
        request_run(db.conn(), "web:ana").await.unwrap();
        assert_eq!(take_request(db.conn(), now + REQUEST_TTL_MS + 60_000).await.unwrap(), None, "vencido é descartado");
        assert_eq!(read_request(db.conn()).await.unwrap(), None);
    }

    #[test]
    fn so_o_servico_vivo_conta_como_executor() {
        use crate::lease::Owner;
        let o = |role, ts| Owner { pid: 1, role, host: String::new(), ts };
        assert!(service_owns(Some(&o(Role::Service, 1000)), 1000 + STALE_MS));
        assert!(!service_owns(Some(&o(Role::Service, 0)), STALE_MS + 1));
        assert!(!service_owns(Some(&o(Role::Gui, 1000)), 1000));
        assert!(!service_owns(None, 0));
    }
}
