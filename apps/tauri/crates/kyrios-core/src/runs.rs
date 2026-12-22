//! Execuções em andamento: passos, progresso e saída ao vivo.
//!
//! Porta `runRegistry.js`, com uma diferença de desenho: lá o registro era um
//! mapa em memória do processo que executava, e a janela só via o que ela
//! mesma rodava. Aqui quem executa costuma ser o SERVIÇO (outro processo, outra
//! sessão do Windows) e entre os dois só existe o banco. Então o registro mora
//! no banco (`live_runs` + `live_run_lines`, WAL) e qualquer processo lê o
//! mesmo estado: a janela aberta mostra também o backup que o serviço está
//! fazendo.
//!
//! Custo de escrita controlado: a saída acumula em memória e vai ao banco em
//! lote a cada `FLUSH_MS` (um script tagarela não vira uma transação por
//! linha), com no máximo `MAX_LINES_PER_RUN` linhas guardadas por execução.
//! Falha ao gravar aqui nunca derruba a execução: o registro é só vitrine.
//!
//! Processo que morre no meio deixa a linha `running` para trás; o heartbeat
//! (`updated_at`) resolve sem depender de PID — vale também para réplica Turso
//! em outra máquina: sem batida há `STALE_MS`, a execução aparece abandonada.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use libsql::{params, Connection};
use serde::{Deserialize, Serialize};

use crate::executor::Stream;
use crate::Result;

/// Linhas guardadas por execução: o fim é o que importa enquanto se acompanha.
pub const MAX_LINES_PER_RUN: i64 = 2000;
/// Corte por linha: uma linha de 10 MB sem `\n` não vai inteira ao banco.
pub const MAX_LINE_CHARS: usize = 2000;
/// Linhas por leitura do visualizador.
pub const MAX_LINES_PER_READ: i64 = 500;
/// Execuções terminadas ficam um pouco, para a tela mostrar o estado final.
pub const KEEP_FINISHED_MS: i64 = 10 * 60 * 1000;
/// Sem batida há este tempo = processo morreu (ou perdeu a execução).
pub const STALE_MS: i64 = 60_000;
const HEARTBEAT_MS: i64 = 5_000;
const FLUSH_MS: u64 = 500;
/// Linhas pendentes em memória se o banco estiver lento: guarda o fim.
const MAX_PENDING: usize = MAX_LINES_PER_RUN as usize;
const MAX_DETAIL_CHARS: usize = 300;
const MAX_MESSAGE_CHARS: usize = 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RunKind {
    Task,
    Backup,
    Sync,
    Retention,
    Memory,
}

impl RunKind {
    pub fn as_str(self) -> &'static str {
        match self {
            RunKind::Task => "task",
            RunKind::Backup => "backup",
            RunKind::Sync => "sync",
            RunKind::Retention => "retention",
            RunKind::Memory => "memory",
        }
    }
    pub fn parse(s: &str) -> Self {
        match s {
            "backup" => RunKind::Backup,
            "sync" => RunKind::Sync,
            "retention" => RunKind::Retention,
            "memory" => RunKind::Memory,
            _ => RunKind::Task,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LiveStatus {
    Running,
    Success,
    Partial,
    Failed,
    /// O processo parou de bater sem terminar a execução.
    Abandoned,
}

impl LiveStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            LiveStatus::Running => "running",
            LiveStatus::Success => "success",
            LiveStatus::Partial => "partial",
            LiveStatus::Failed => "failed",
            LiveStatus::Abandoned => "abandoned",
        }
    }
    fn parse(s: &str) -> Self {
        match s {
            "running" => LiveStatus::Running,
            "success" => LiveStatus::Success,
            "partial" => LiveStatus::Partial,
            "abandoned" => LiveStatus::Abandoned,
            _ => LiveStatus::Failed,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StepState {
    Running,
    Done,
    Failed,
    Skipped,
}

/// `label` é chave de i18n com parâmetros (`runs.step.database|vendas`): o
/// núcleo não sabe o idioma da janela.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunStep {
    pub label: String,
    pub state: StepState,
    pub started_at: i64,
    pub ended_at: Option<i64>,
    #[serde(default)]
    pub detail: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunSummary {
    pub run_id: String,
    pub kind: RunKind,
    pub target_id: String,
    pub name: String,
    pub status: LiveStatus,
    pub percent: u8,
    pub started_at: i64,
    pub ended_at: Option<i64>,
    pub elapsed_ms: i64,
    pub current_step_label: String,
    pub step_count: usize,
    pub message: String,
    /// Executada por este processo (a janela) ou por outro (o serviço).
    pub this_process: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunLine {
    pub seq: i64,
    pub at: i64,
    pub stream: Stream,
    pub text: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunDetail {
    #[serde(flatten)]
    pub summary: RunSummary,
    pub steps: Vec<RunStep>,
    pub lines: Vec<RunLine>,
    pub last_seq: i64,
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn cut(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

#[derive(Default)]
struct State {
    steps: Vec<RunStep>,
    /// Quantos passos se espera (backup: bancos × envios). Sem isso, o
    /// percentual só anda por `set_percent`.
    expected_steps: usize,
    percent: Option<u8>,
    pending: Vec<RunLine>,
    seq: i64,
    dirty: bool,
}

impl State {
    fn percent(&self) -> u8 {
        if let Some(p) = self.percent {
            return p;
        }
        let total = self.expected_steps.max(self.steps.len());
        if total == 0 {
            return 0;
        }
        let done = self.steps.iter().filter(|s| s.state == StepState::Done).count() as f64;
        // O passo em curso conta meio: a barra anda quando o trabalho começa.
        let running = if self.steps.iter().any(|s| s.state == StepState::Running) { 0.5 } else { 0.0 };
        (((done + running) / total as f64) * 100.0).round().min(99.0) as u8
    }
}

struct Inner {
    conn: Connection,
    id: String,
    state: Mutex<State>,
    /// Escritas no banco uma de cada vez (o laço e o `finish`).
    write: tokio::sync::Mutex<()>,
}

/// Uma execução sendo registrada. `None` por dentro quando o registro falhou
/// ao começar: aí tudo vira no-op e a execução segue normal.
pub struct LiveRun {
    inner: Option<Arc<Inner>>,
    flusher: Option<tokio::task::JoinHandle<()>>,
    /// Pede ao laço que pare depois do lote em curso (nunca `abort`: ver `finish`).
    stop: Arc<tokio::sync::Notify>,
}

/// Começa a registrar. Nunca falha: problema no banco só vai para o log.
pub async fn start(conn: &Connection, kind: RunKind, target_id: &str, name: &str) -> LiveRun {
    let id = uuid::Uuid::new_v4().to_string();
    let now = now_ms();
    let res = async {
        sweep(conn, now).await?;
        conn.execute(
            "INSERT INTO live_runs (id, kind, target_id, name, status, percent, started_at, updated_at, pid, steps, message, line_seq)
             VALUES (?1, ?2, ?3, ?4, 'running', 0, ?5, ?5, ?6, '[]', '', 0)",
            params![id.clone(), kind.as_str(), target_id, cut(name, 200), now, std::process::id() as i64],
        )
        .await?;
        Ok::<_, crate::Error>(())
    }
    .await;
    if let Err(e) = res {
        tracing::warn!("registro de execução indisponível: {e}");
        return LiveRun::disabled();
    }
    let inner = Arc::new(Inner { conn: conn.clone(), id, state: Mutex::new(State::default()), write: tokio::sync::Mutex::new(()) });
    let weak = Arc::downgrade(&inner);
    let stop = Arc::new(tokio::sync::Notify::new());
    let stopped = stop.clone();
    // Weak: o laço termina sozinho se o LiveRun for descartado sem `finish`
    // (panic no meio). A linha fica `running` e o heartbeat a declara abandonada.
    let flusher = tokio::spawn(async move {
        let mut last_beat = now_ms();
        loop {
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_millis(FLUSH_MS)) => {}
                _ = stopped.notified() => break,
            }
            let Some(inner) = weak.upgrade() else { break };
            let beat = now_ms() - last_beat >= HEARTBEAT_MS;
            if beat || inner.state.lock().unwrap().dirty {
                flush(&inner, None).await;
                last_beat = now_ms();
            }
        }
    });
    LiveRun { inner: Some(inner), flusher: Some(flusher), stop }
}

impl LiveRun {
    /// Um registro que não grava nada (testes, chamadas sem banco).
    pub fn disabled() -> Self {
        LiveRun { inner: None, flusher: None, stop: Arc::new(tokio::sync::Notify::new()) }
    }

    pub fn id(&self) -> Option<&str> {
        self.inner.as_ref().map(|i| i.id.as_str())
    }

    fn with(&self, f: impl FnOnce(&mut State)) {
        if let Some(i) = &self.inner {
            let mut st = i.state.lock().unwrap();
            f(&mut st);
            st.dirty = true;
        }
    }

    pub fn expect_steps(&self, n: usize) {
        self.with(|st| st.expected_steps = n);
    }

    /// Avança para um passo novo, concluindo o anterior.
    pub fn step(&self, label: &str) {
        let now = now_ms();
        self.with(|st| {
            for s in st.steps.iter_mut().filter(|s| s.state == StepState::Running) {
                s.state = StepState::Done;
                s.ended_at = Some(now);
            }
            st.steps.push(RunStep { label: cut(label, MAX_DETAIL_CHARS), state: StepState::Running, started_at: now, ended_at: None, detail: String::new() });
        });
    }

    /// Progresso de trabalho de tamanho conhecido (arquivos, bytes).
    pub fn set_percent(&self, percent: u8, detail: &str) {
        self.with(|st| {
            st.percent = Some(percent.min(100));
            if let Some(s) = st.steps.last_mut() {
                s.detail = cut(detail, MAX_DETAIL_CHARS);
            }
        });
    }

    pub fn fail_step(&self, detail: &str) {
        let now = now_ms();
        self.with(|st| {
            if let Some(s) = st.steps.iter_mut().rev().find(|s| s.state == StepState::Running) {
                s.state = StepState::Failed;
                s.ended_at = Some(now);
                s.detail = cut(detail, MAX_DETAIL_CHARS);
            }
        });
    }

    pub fn output(&self, stream: Stream, text: &str) {
        let now = now_ms();
        self.with(|st| {
            for raw in text.split('\n') {
                let line = raw.trim_end_matches('\r');
                if line.trim().is_empty() {
                    continue;
                }
                st.seq += 1;
                let seq = st.seq;
                st.pending.push(RunLine { seq, at: now, stream, text: cut(line, MAX_LINE_CHARS) });
            }
            if st.pending.len() > MAX_PENDING {
                let drop = st.pending.len() - MAX_PENDING;
                st.pending.drain(..drop);
            }
        });
    }

    /// Termina: para o laço de gravação, espera o lote que ele estiver
    /// gravando e grava o estado final. `abort` no laço podia cortá-lo no meio
    /// de um lote (com réplica Turso as escritas são assíncronas de verdade) e
    /// as últimas linhas — quase sempre o erro — sumiam.
    pub async fn finish(mut self, status: LiveStatus, message: &str) {
        self.stop.notify_one();
        if let Some(f) = self.flusher.take() {
            let _ = f.await;
        }
        let Some(inner) = self.inner.take() else { return };
        let now = now_ms();
        {
            let mut st = inner.state.lock().unwrap();
            for s in st.steps.iter_mut().filter(|s| s.state == StepState::Running) {
                s.state = if status == LiveStatus::Failed { StepState::Skipped } else { StepState::Done };
                s.ended_at = Some(now);
            }
            if status != LiveStatus::Failed {
                st.percent = Some(100);
            }
        }
        flush(&inner, Some((status, cut(message, MAX_MESSAGE_CHARS), now))).await;
    }
}

impl Drop for LiveRun {
    fn drop(&mut self) {
        self.stop.notify_one();
    }
}

async fn flush(inner: &Inner, end: Option<(LiveStatus, String, i64)>) {
    let _w = inner.write.lock().await;
    // Cópia, não `take`: as linhas só saem da fila depois de gravadas. Lote
    // que falha (banco ocupado) ou é interrompido volta no próximo; o
    // `INSERT OR IGNORE` por (run_id, seq) absorve o que já tinha entrado.
    let (steps, percent, lines, seq) = {
        let mut st = inner.state.lock().unwrap();
        st.dirty = false;
        (serde_json::to_string(&st.steps).unwrap_or_else(|_| "[]".into()), st.percent(), st.pending.clone(), st.seq)
    };
    // Sem transação: são comandos atômicos sozinhos na conexão compartilhada
    // (transação só por `db::transaction`, em conexão própria). As linhas vão
    // num INSERT de várias linhas.
    let res = async {
        let conn = &inner.conn;
        for chunk in lines.chunks(200) {
            let marks = (0..chunk.len()).map(|i| format!("(?1, ?{}, ?{}, ?{}, ?{})", i * 4 + 2, i * 4 + 3, i * 4 + 4, i * 4 + 5)).collect::<Vec<_>>().join(", ");
            let mut values: Vec<libsql::Value> = vec![inner.id.clone().into()];
            for l in chunk {
                values.extend([l.seq.into(), l.at.into(), stream_str(l.stream).into(), l.text.clone().into()]);
            }
            conn.execute(&format!("INSERT OR IGNORE INTO live_run_lines (run_id, seq, at, stream, text) VALUES {marks}"), values).await?;
        }
        if !lines.is_empty() {
            conn.execute("DELETE FROM live_run_lines WHERE run_id = ?1 AND seq <= ?2", params![inner.id.clone(), seq - MAX_LINES_PER_RUN]).await?;
        }
        let now = now_ms();
        // Linhas antes do estado: quem lê `line_seq` já encontra as linhas.
        match &end {
            Some((status, message, ended)) => {
                conn.execute(
                    "UPDATE live_runs SET status = ?2, percent = ?3, steps = ?4, line_seq = ?5, updated_at = ?6, ended_at = ?7, message = ?8 WHERE id = ?1",
                    params![inner.id.clone(), status.as_str(), percent as i64, steps, seq, now, *ended, message.clone()],
                )
                .await?;
            }
            None => {
                conn.execute(
                    "UPDATE live_runs SET percent = ?2, steps = ?3, line_seq = ?4, updated_at = ?5 WHERE id = ?1",
                    params![inner.id.clone(), percent as i64, steps, seq, now],
                )
                .await?;
            }
        }
        Ok::<_, crate::Error>(())
    }
    .await;
    let mut st = inner.state.lock().unwrap();
    match res {
        Ok(()) => {
            if let Some(last) = lines.last() {
                st.pending.retain(|l| l.seq > last.seq);
            }
        }
        Err(e) => {
            st.dirty = true;
            tracing::debug!("registro de execução não gravou: {e}");
        }
    }
}

fn stream_str(s: Stream) -> &'static str {
    match s {
        Stream::Stdout => "stdout",
        Stream::Stderr => "stderr",
    }
}

/// Apaga terminadas há mais de `KEEP_FINISHED_MS` e abandonadas há um dia.
async fn sweep(conn: &Connection, now: i64) -> Result<()> {
    let old = "SELECT id FROM live_runs WHERE (status <> 'running' AND ended_at < ?1) OR (status = 'running' AND updated_at < ?2)";
    conn.execute(&format!("DELETE FROM live_run_lines WHERE run_id IN ({old})"), params![now - KEEP_FINISHED_MS, now - 86_400_000]).await?;
    conn.execute(&format!("DELETE FROM live_runs WHERE id IN ({old})"), params![now - KEEP_FINISHED_MS, now - 86_400_000]).await?;
    Ok(())
}

const COLS: &str = "id, kind, target_id, name, status, percent, started_at, ended_at, updated_at, pid, steps, message, line_seq";

struct Row {
    summary: RunSummary,
    steps: Vec<RunStep>,
    last_seq: i64,
}

fn read_row(row: &libsql::Row, now: i64) -> Result<Row> {
    let mut status = LiveStatus::parse(&row.get::<String>(4)?);
    let updated: i64 = row.get(8)?;
    let mut ended: Option<i64> = row.get(7)?;
    if status == LiveStatus::Running && now - updated > STALE_MS {
        status = LiveStatus::Abandoned;
        ended = Some(updated);
    }
    let steps: Vec<RunStep> = serde_json::from_str(&row.get::<String>(10)?).unwrap_or_default();
    let started: i64 = row.get(6)?;
    let current = steps.iter().rev().find(|s| s.state == StepState::Running).or(steps.last());
    let summary = RunSummary {
        run_id: row.get(0)?,
        kind: RunKind::parse(&row.get::<String>(1)?),
        target_id: row.get(2)?,
        name: row.get(3)?,
        status,
        percent: row.get::<i64>(5)?.clamp(0, 100) as u8,
        started_at: started,
        ended_at: ended,
        elapsed_ms: ended.unwrap_or(now) - started,
        current_step_label: current.map(|s| s.label.clone()).unwrap_or_default(),
        step_count: steps.len(),
        message: row.get(11)?,
        this_process: row.get::<i64>(9)? == std::process::id() as i64,
    };
    Ok(Row { summary, steps, last_seq: row.get(12)? })
}

async fn query(conn: &Connection, where_: &str, p: impl libsql::params::IntoParams) -> Result<Vec<Row>> {
    let now = now_ms();
    let mut rows = conn.query(&format!("SELECT {COLS} FROM live_runs {where_} ORDER BY started_at DESC LIMIT 100"), p).await?;
    let mut out = vec![];
    while let Some(r) = rows.next().await? {
        out.push(read_row(&r, now)?);
    }
    Ok(out)
}

/// Tudo o que está rodando agora, mais recente primeiro.
pub async fn active(conn: &Connection) -> Result<Vec<RunSummary>> {
    Ok(query(conn, "WHERE status = 'running'", ()).await?.into_iter().map(|r| r.summary).filter(|s| s.status == LiveStatus::Running).collect())
}

/// Rodando e terminadas há pouco (`KEEP_FINISHED_MS`).
pub async fn recent(conn: &Connection) -> Result<Vec<RunSummary>> {
    let since = now_ms() - KEEP_FINISHED_MS;
    Ok(query(conn, "WHERE status = 'running' OR ended_at >= ?1", params![since]).await?.into_iter().map(|r| r.summary).collect())
}

/// Execução em curso desta tarefa ou perfil, se houver.
pub async fn for_target(conn: &Connection, target_id: &str) -> Result<Option<RunSummary>> {
    Ok(query(conn, "WHERE status = 'running' AND target_id = ?1", params![target_id]).await?.into_iter().map(|r| r.summary).find(|s| s.status == LiveStatus::Running))
}

/// O alvo está rodando em OUTRO processo vivo, ou foi executado por ele a
/// partir de `since_ms`? O `FireGuard` do agendador só enxerga o próprio
/// processo; janela e serviço trocam de lease com execuções em curso.
/// Execução de processo que morreu não conta: ela não terminou.
pub async fn elsewhere(conn: &Connection, kind: RunKind, target_id: &str, since_ms: Option<i64>) -> Result<bool> {
    let now = now_ms();
    let mut rows = conn
        .query(
            "SELECT status, pid, updated_at FROM live_runs WHERE kind = ?1 AND target_id = ?2 AND pid <> ?3 AND (status = 'running' OR started_at >= ?4)",
            params![kind.as_str(), target_id, std::process::id() as i64, since_ms.unwrap_or(i64::MAX)],
        )
        .await?;
    while let Some(r) = rows.next().await? {
        let running = r.get::<String>(0)? == "running";
        if !running || (now - r.get::<i64>(2)? <= STALE_MS && crate::lease::is_pid_alive(r.get::<i64>(1)? as u32)) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Detalhe de uma execução, com as linhas depois de `since_seq`.
pub async fn detail(conn: &Connection, run_id: &str, since_seq: i64) -> Result<Option<RunDetail>> {
    let Some(row) = query(conn, "WHERE id = ?1", params![run_id]).await?.into_iter().next() else {
        return Ok(None);
    };
    // Quem chega atrasado começa pelo fim guardado, não por linhas já apagadas.
    let mut rows = conn
        .query(
            "SELECT seq, at, stream, text FROM live_run_lines WHERE run_id = ?1 AND seq > ?2 ORDER BY seq LIMIT ?3",
            params![run_id, since_seq.max(0), MAX_LINES_PER_READ],
        )
        .await?;
    let mut lines = vec![];
    while let Some(r) = rows.next().await? {
        let stream = if r.get::<String>(2)? == "stderr" { Stream::Stderr } else { Stream::Stdout };
        lines.push(RunLine { seq: r.get(0)?, at: r.get(1)?, stream, text: r.get(3)? });
    }
    // Com o lote cortado em MAX_LINES_PER_READ, `last_seq` é a última linha
    // entregue: a próxima leitura continua dali.
    let last_seq = if lines.len() as i64 == MAX_LINES_PER_READ { lines.last().map(|l| l.seq).unwrap_or(row.last_seq) } else { row.last_seq.max(since_seq) };
    Ok(Some(RunDetail { summary: row.summary, steps: row.steps, lines, last_seq }))
}

/// Repassa ao observador de fora (janela, serviço) e registra no `LiveRun`.
pub struct Tap<'a, O: ?Sized> {
    pub inner: &'a O,
    pub live: &'a LiveRun,
}

impl<O: crate::executor::RunObserver + ?Sized> crate::executor::RunObserver for Tap<'_, O> {
    fn output(&self, task: &crate::model::Task, stream: Stream, line: &str) {
        self.live.output(stream, line);
        self.inner.output(task, stream, line);
    }
}

impl<O: crate::backup::BackupObserver + ?Sized> crate::backup::BackupObserver for Tap<'_, O> {
    fn step(&self, p: &crate::backup::BackupProfile, database: &str) {
        // O runner chama `step` para o dump ("vendas") e para cada envio
        // ("vendas → ftp://…").
        let label = match database {
            d if d.contains(" → ") => format!("runs.step.upload|{d}"),
            crate::backup::ALL_DATABASES => "runs.step.allDatabases".to_string(),
            d => format!("runs.step.database|{d}"),
        };
        self.live.step(&label);
        self.inner.step(p, database);
    }
}

impl<O: crate::sync::run::SyncObserver + ?Sized> crate::sync::run::SyncObserver for Tap<'_, O> {
    fn progress(&self, p: &crate::sync::SyncProfile, done: usize, total: usize, rel: &str) {
        let pct = (done * 100).checked_div(total).map_or(0, |v| v.min(99) as u8);
        self.live.set_percent(pct, rel);
        self.inner.progress(p, done, total, rel);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{Db, DbConfig};

    async fn db() -> (tempfile::TempDir, Db) {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&DbConfig::Local { path: dir.path().join("k.db") }).await.unwrap();
        (dir, db)
    }

    #[tokio::test]
    async fn outro_processo_ve_passos_progresso_e_saida() {
        let (dir, db) = db().await;
        let run = start(db.conn(), RunKind::Backup, "p1", "ERP").await;
        run.expect_steps(2);
        run.step("runs.step.database|vendas");
        run.output(Stream::Stdout, "linha 1\r\n\nlinha 2");
        // Outra conexão ao mesmo arquivo = o que o outro processo enxerga.
        let other = Db::open(&DbConfig::Local { path: dir.path().join("k.db") }).await.unwrap();
        tokio::time::sleep(Duration::from_millis(FLUSH_MS * 3)).await;
        let act = active(other.conn()).await.unwrap();
        assert_eq!(act.len(), 1);
        assert_eq!(act[0].percent, 25, "meio passo de dois");
        assert_eq!(act[0].current_step_label, "runs.step.database|vendas");
        let id = run.id().unwrap().to_string();
        let d = detail(other.conn(), &id, 0).await.unwrap().unwrap();
        assert_eq!(d.lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>(), ["linha 1", "linha 2"]);
        assert_eq!(d.last_seq, 2);
        assert!(detail(other.conn(), &id, 2).await.unwrap().unwrap().lines.is_empty(), "só o que é novo");
        assert!(for_target(other.conn(), "p1").await.unwrap().is_some());

        run.finish(LiveStatus::Success, "ok").await;
        assert!(active(other.conn()).await.unwrap().is_empty());
        let r = recent(other.conn()).await.unwrap();
        assert_eq!((r[0].status, r[0].percent, r[0].message.as_str()), (LiveStatus::Success, 100, "ok"));
        let d = detail(other.conn(), &id, 0).await.unwrap().unwrap();
        assert!(d.steps.iter().all(|s| s.state == StepState::Done));
    }

    #[tokio::test]
    async fn saida_tagarela_fica_limitada_ao_fim() {
        let (_dir, db) = db().await;
        let run = start(db.conn(), RunKind::Task, "t", "Tagarela").await;
        let big = "x".repeat(MAX_LINE_CHARS * 3);
        for i in 0..(MAX_LINES_PER_RUN + 500) {
            run.output(Stream::Stderr, &format!("{i} {big}"));
        }
        let id = run.id().unwrap().to_string();
        run.finish(LiveStatus::Failed, "boom").await;
        let mut rows = db.conn().query("SELECT COUNT(*), MIN(seq), MAX(LENGTH(text)) FROM live_run_lines WHERE run_id = ?1", params![id.clone()]).await.unwrap();
        let r = rows.next().await.unwrap().unwrap();
        assert_eq!(r.get::<i64>(0).unwrap(), MAX_LINES_PER_RUN);
        assert_eq!(r.get::<i64>(1).unwrap(), 501, "guardou o fim");
        assert_eq!(r.get::<i64>(2).unwrap(), MAX_LINE_CHARS as i64);
        let d = detail(db.conn(), &id, 0).await.unwrap().unwrap();
        assert_eq!(d.lines.len() as i64, MAX_LINES_PER_READ, "leitura em lotes");
        assert_eq!(d.status_for_test(), LiveStatus::Failed);
        let next = detail(db.conn(), &id, d.last_seq).await.unwrap().unwrap();
        assert_eq!(next.lines[0].seq, d.last_seq + 1, "o lote seguinte continua de onde parou");
    }

    /// Antes, o lote tirado da fila se perdia quando a gravação falhava (ou
    /// era abortada no meio): as últimas linhas, quase sempre o erro, sumiam.
    #[tokio::test]
    async fn lote_que_falha_volta_no_fim() {
        let (_dir, db) = db().await;
        let run = start(db.conn(), RunKind::Task, "t", "Ocupada").await;
        let id = run.id().unwrap().to_string();
        db.conn().execute("ALTER TABLE live_run_lines RENAME TO fora", ()).await.unwrap();
        run.output(Stream::Stdout, "1");
        run.output(Stream::Stderr, "erro final");
        tokio::time::sleep(Duration::from_millis(FLUSH_MS * 3)).await; // o laço tenta e falha
        db.conn().execute("ALTER TABLE fora RENAME TO live_run_lines", ()).await.unwrap();
        run.finish(LiveStatus::Failed, "boom").await;
        let d = detail(db.conn(), &id, 0).await.unwrap().unwrap();
        assert_eq!(d.lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>(), ["1", "erro final"]);
    }

    #[tokio::test]
    async fn sem_batida_vira_abandonada() {
        let (_dir, db) = db().await;
        let run = start(db.conn(), RunKind::Sync, "s", "Cópia").await;
        let id = run.id().unwrap().to_string();
        drop(run); // processo "morreu" sem finish
        db.conn().execute("UPDATE live_runs SET updated_at = updated_at - ?1", params![STALE_MS + 1]).await.unwrap();
        assert!(active(db.conn()).await.unwrap().is_empty());
        let d = detail(db.conn(), &id, 0).await.unwrap().unwrap();
        assert_eq!(d.summary.status, LiveStatus::Abandoned);
    }

    #[tokio::test]
    async fn terminadas_antigas_sao_varridas() {
        let (_dir, db) = db().await;
        let run = start(db.conn(), RunKind::Retention, "r", "Velha").await;
        let id = run.id().unwrap().to_string();
        run.output(Stream::Stdout, "a");
        run.finish(LiveStatus::Success, "").await;
        db.conn().execute("UPDATE live_runs SET ended_at = ended_at - ?1", params![KEEP_FINISHED_MS + 1]).await.unwrap();
        let _novo = start(db.conn(), RunKind::Task, "t", "Nova").await;
        assert!(detail(db.conn(), &id, 0).await.unwrap().is_none());
        let mut rows = db.conn().query("SELECT COUNT(*) FROM live_run_lines WHERE run_id = ?1", params![id]).await.unwrap();
        assert_eq!(rows.next().await.unwrap().unwrap().get::<i64>(0).unwrap(), 0);
    }

    impl RunDetail {
        fn status_for_test(&self) -> LiveStatus {
            self.summary.status
        }
    }
}
