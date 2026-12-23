//! Acompanhamento e execução: lease, execuções ao vivo, `watch`, logs com
//! `--follow` e o "executar agora" por pedido ao dono do lease.

use std::io::{Read, Seek, SeekFrom};
use std::time::{Duration, Instant};

use chrono::{Local, TimeZone, Utc};
use libsql::Connection;
use serde::Serialize;
use serde_json::{json, Value};

use kyrios_core::lease::{self, Lease, Owner, Role};
use kyrios_core::logs::{self, ExportFormat, LogEntry, LogKind};
use kyrios_core::requests::{self, RequestStatus, RunRequest};
use kyrios_core::runs::{self, LiveStatus, RunKind, RunSummary};

use crate::resources::{resolve, Kind};
use crate::{audit, emit_export, exit, fmt_ms, fmt_time, CliError, CliResult, Ctx, LogKindArg, LogsArgs, Out, WatchArgs};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SchedState {
    pub owner: Option<Owner>,
    /// O dono bate dentro do prazo e o processo existe.
    pub alive: bool,
    pub heartbeat_age_ms: Option<i64>,
    pub pending_requests: usize,
}

pub async fn scheduler_state(conn: &Connection) -> CliResult<SchedState> {
    // O papel só importa para tomar o lease, o que este `Lease` nunca faz:
    // a CLI só lê o dono.
    let owner = Lease::new(conn, Role::Gui).owner().await?;
    let now = Utc::now().timestamp_millis();
    let age = owner.as_ref().map(|o| now - o.ts);
    let alive = owner.as_ref().is_some_and(|o| now - o.ts <= lease::STALE_MS && lease::is_pid_alive(o.pid));
    let pending = requests::list(conn, 200).await?.into_iter().filter(|r| r.status == RequestStatus::Pending && now - r.requested_at <= requests::TTL_MS).count();
    Ok(SchedState { owner, alive, heartbeat_age_ms: age, pending_requests: pending })
}

fn screen(k: RunKind) -> &'static str {
    match k {
        RunKind::Task => "tasks",
        RunKind::Backup => "backups",
        RunKind::Sync => "sync",
        RunKind::Retention => "retention",
        RunKind::Memory => "memory",
    }
}

/// Execução de um tipo que a conta não vê fica fora das listas.
fn sees(ctx: &Ctx, k: RunKind) -> bool {
    ctx.can(screen(k), "view")
}

fn role_label(o: &Out<'_>, r: Role) -> String {
    o.t(if r == Role::Service { "role.service" } else { "role.gui" }, &[])
}

pub fn scheduler_line(o: &Out<'_>, s: &SchedState) -> String {
    match (&s.owner, s.alive) {
        (Some(ow), true) => o.t("scheduler.owner", &[&role_label(o, ow.role), &ow.pid.to_string(), &ow.host, &fmt_ms(s.heartbeat_age_ms.unwrap_or(0))]),
        (Some(ow), false) => o.t("scheduler.stale", &[&role_label(o, ow.role), &ow.pid.to_string(), &fmt_ms(s.heartbeat_age_ms.unwrap_or(0))]),
        (None, _) => o.t("scheduler.none", &[]),
    }
}

pub async fn scheduler(ctx: &Ctx, o: &mut Out<'_>) -> CliResult {
    let s = scheduler_state(&ctx.conn).await?;
    if o.json {
        return o.value(serde_json::to_value(&s).unwrap_or(Value::Null));
    }
    let l = scheduler_line(o, &s);
    o.line(&l)?;
    let p = o.t("scheduler.pending", &[&s.pending_requests.to_string()]);
    o.line(&p)
}

pub async fn requests(ctx: &Ctx, o: &mut Out<'_>, limit: u32) -> CliResult {
    ctx.need(o, "runs", "view")?;
    let list: Vec<RunRequest> = requests::list(&ctx.conn, limit).await?.into_iter().filter(|r| sees(ctx, r.kind)).collect();
    if o.json {
        return o.value(serde_json::to_value(&list).unwrap_or(Value::Null));
    }
    let rows: Vec<Vec<String>> = list
        .iter()
        .map(|r| {
            let status = match &r.run_status {
                Some(s) => format!("{} ({s})", r.status.as_str()),
                None => r.status.as_str().to_string(),
            };
            vec![ms_time(r.requested_at), o.t(&format!("kind.{}", r.kind.as_str()), &[]), r.target_id.clone(), status, r.requested_by.clone(), r.id.clone()]
        })
        .collect();
    o.table(&["col.requested", "col.kind", "col.target", "col.status", "col.by", "col.id"], &rows)
}

fn ms_time(ms: i64) -> String {
    Utc.timestamp_millis_opt(ms).single().map(fmt_time).unwrap_or_default()
}

/// `runs.step.script|C:\x.ps1` → `C:\x.ps1`: o rótulo é um código do i18n da
/// janela; o detalhe depois do `|` é o que interessa no terminal.
fn step_text(label: &str) -> String {
    label.split_once('|').map(|(_, d)| d.to_string()).unwrap_or_else(|| label.to_string())
}

fn runs_table(o: &mut Out<'_>, list: &[RunSummary]) -> CliResult {
    let rows: Vec<Vec<String>> = list
        .iter()
        .map(|r| {
            vec![ms_time(r.started_at), o.t(&format!("kind.{}", r.kind.as_str()), &[]), r.name.clone(), r.status.as_str().into(), format!("{}%", r.percent), fmt_ms(r.elapsed_ms), step_text(&r.current_step_label), r.run_id.clone()]
        })
        .collect();
    o.table(&["col.started", "col.kind", "col.target", "col.status", "col.progress", "col.duration", "col.step", "col.id"], &rows)
}

pub async fn runs(ctx: &Ctx, o: &mut Out<'_>) -> CliResult {
    ctx.need(o, "runs", "view")?;
    let list: Vec<RunSummary> = runs::recent(&ctx.conn).await?.into_iter().filter(|r| sees(ctx, r.kind)).collect();
    if o.json {
        return o.value(serde_json::to_value(&list).unwrap_or(Value::Null));
    }
    runs_table(o, &list)
}

fn print_line(o: &mut Out<'_>, l: &runs::RunLine) -> CliResult {
    if o.json {
        return o.event(json!({ "seq": l.seq, "at": l.at, "stream": l.stream, "text": l.text }));
    }
    let prefix = if l.stream == kyrios_core::executor::Stream::Stderr { "! " } else { "" };
    o.line(&format!("{prefix}{}", l.text))
}

pub async fn watch(ctx: &Ctx, o: &mut Out<'_>, a: WatchArgs) -> CliResult {
    ctx.need(o, "runs", "view")?;
    let mut left = a.iterations;
    let mut tick = || match &mut left {
        Some(0) => false,
        Some(n) => {
            *n -= 1;
            true
        }
        None => true,
    };
    match a.run_id {
        None => {
            // Painel no terminal, por consulta, como a barra da janela e o painel web.
            while tick() {
                let list: Vec<RunSummary> = runs::active(&ctx.conn).await?.into_iter().filter(|r| sees(ctx, r.kind)).collect();
                if o.json {
                    o.event(json!({ "at": Utc::now(), "runs": list }))?;
                } else {
                    let at = o.t("watch.at", &[&Local::now().format("%H:%M:%S").to_string()]);
                    o.line(&at)?;
                    if list.is_empty() {
                        let idle = o.t("watch.idle", &[]);
                        o.line(&idle)?;
                    } else {
                        runs_table(o, &list)?;
                    }
                }
                ctx.pause().await?;
            }
            Ok(())
        }
        Some(id) => {
            let mut seq = 0;
            while tick() {
                let Some(d) = runs::detail(&ctx.conn, &id, seq).await? else {
                    return Err(CliError::new(exit::NOT_FOUND, "cli.runNotFound", o.t("err.runNotFound", &[&id])));
                };
                ctx.need(o, screen(d.summary.kind), "view")?;
                for l in &d.lines {
                    print_line(o, l)?;
                }
                seq = d.last_seq;
                if d.summary.status != LiveStatus::Running {
                    // Linhas cortadas em MAX_LINES_PER_READ: lê o resto antes de sair.
                    if d.lines.len() as i64 == runs::MAX_LINES_PER_READ {
                        continue;
                    }
                    return finished_summary(o, &d.summary);
                }
                ctx.pause().await?;
            }
            Ok(())
        }
    }
}

fn finished_summary(o: &mut Out<'_>, s: &RunSummary) -> CliResult {
    if o.json {
        return o.event(json!({ "summary": s }));
    }
    let msg = if s.message.is_empty() { String::new() } else { format!(" — {}", s.message) };
    let l = o.t("run.finished", &[s.status.as_str(), &msg]);
    o.line(&l)
}

// ---- Logs ---------------------------------------------------------------------

fn kind_of(k: LogKindArg) -> LogKind {
    match k {
        LogKindArg::App => LogKind::App,
        LogKindArg::Errors => LogKind::Errors,
        LogKindArg::Audit => LogKind::Audit,
    }
}

fn accepts(k: LogKind, e: &LogEntry) -> bool {
    match k {
        LogKind::App => !e.is_audit(),
        LogKind::Errors => e.is_error() && !e.is_audit(),
        LogKind::Audit => e.is_audit(),
    }
}

fn log_text(e: &LogEntry) -> String {
    let fields = e.fields.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(" ");
    format!("{} {:5} {} {} {} {}", fmt_time(e.ts), e.level, e.source, e.target, e.message, fields).trim_end().to_string()
}

fn print_log(o: &mut Out<'_>, e: &LogEntry) -> CliResult {
    if o.json {
        return o.event(serde_json::to_value(e).unwrap_or(Value::Null));
    }
    o.line(&log_text(e))
}

pub async fn logs(ctx: &Ctx, o: &mut Out<'_>, a: LogsArgs) -> CliResult {
    ctx.need(o, "logs", "view")?;
    let kind = kind_of(a.kind);
    let today = Local::now().date_naive();
    let days = a.days.clamp(1, logs::KEEP_DAYS as u32);
    let entries = logs::read(&ctx.log_dir, kind, days, a.limit, today);
    if !a.follow {
        if a.export.csv || (o.json && a.export.output.is_some()) {
            let fmt = if a.export.csv { ExportFormat::Csv } else { ExportFormat::Json };
            let body = logs::render(&entries, fmt)?;
            return emit_export(ctx, o, &a.export, body + "\n");
        }
        if o.json {
            return o.value(serde_json::to_value(&entries).unwrap_or(Value::Null));
        }
        for e in &entries {
            o.line(&log_text(e))?;
        }
        return Ok(());
    }
    // --follow: as recentes em ordem cronológica e depois o fim do arquivo do
    // dia, como `tail -f` (troca de arquivo na virada do dia).
    for e in entries.iter().rev() {
        print_log(o, e)?;
    }
    let mut day = today;
    let mut offset = std::fs::metadata(logs::file_for(&ctx.log_dir, day)).map(|m| m.len()).unwrap_or(0);
    let mut left = a.iterations;
    loop {
        if let Some(n) = &mut left {
            if *n == 0 {
                return Ok(());
            }
            *n -= 1;
        }
        ctx.pause().await?;
        let now = Local::now().date_naive();
        if now != day {
            day = now;
            offset = 0;
        }
        let (chunk, next) = read_complete_lines(&logs::file_for(&ctx.log_dir, day), offset);
        offset = next;
        for e in chunk.lines().filter_map(|l| serde_json::from_str::<LogEntry>(l).ok()).filter(|e| accepts(kind, e)) {
            print_log(o, &e)?;
        }
    }
}

/// Lê de `offset` até a última quebra de linha: linha pela metade (o outro
/// processo no meio da escrita) fica para a próxima leitura. Arquivo menor que
/// o offset (recriado) recomeça do início.
fn read_complete_lines(path: &std::path::Path, offset: u64) -> (String, u64) {
    let Ok(mut f) = std::fs::File::open(path) else { return (String::new(), offset) };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    let start = if len < offset { 0 } else { offset };
    if f.seek(SeekFrom::Start(start)).is_err() {
        return (String::new(), offset);
    }
    let mut buf = vec![];
    if f.read_to_end(&mut buf).is_err() {
        return (String::new(), offset);
    }
    let Some(end) = buf.iter().rposition(|&b| b == b'\n') else { return (String::new(), start) };
    buf.truncate(end + 1);
    (String::from_utf8_lossy(&buf).into_owned(), start + end as u64 + 1)
}

// ---- Executar agora --------------------------------------------------------------

/// A CLI nunca executa nem toma o lease: grava um pedido que o dono do lease
/// consome (`kyrios_core::requests`). Sem dono vivo, recusa em vez de rodar
/// por fora — uma execução da CLI disputaria pasta, trava e histórico com um
/// serviço que subisse no meio.
pub async fn run_now(kind: Kind, ctx: &Ctx, o: &mut Out<'_>, target: &str, wait: bool, follow: bool, timeout: Duration) -> CliResult {
    if follow {
        // A saída da execução é leitura, não vem junto com o direito de rodar.
        ctx.need(o, "runs", "view")?;
        ctx.need(o, kind.screen(), "view")?;
    }
    let item = resolve(&ctx.conn, kind, target, o.lang).await?;
    let action = format!("cli.{}.run", kind.audit_name());
    let detail = json!({ "id": item.id, "name": item.name });
    let sched = scheduler_state(&ctx.conn).await?;
    if !sched.alive {
        audit(ctx, &action, json!({ "target": detail, "error": "cli.noScheduler" }), "denied");
        return Err(CliError::new(exit::REFUSED, "cli.noScheduler", o.t("err.noScheduler", &[])));
    }
    if runs::for_target(&ctx.conn, &item.id).await?.is_some() {
        audit(ctx, &action, json!({ "target": detail, "error": "cli.busy" }), "denied");
        return Err(CliError::new(exit::REFUSED, "cli.busy", o.t("err.busy", &[&item.name])));
    }
    let req = requests::request(&ctx.conn, kind.run_kind(), &item.id, &format!("cli:{}", ctx.user)).await;
    let req = match req {
        Ok(r) => {
            audit(ctx, &action, json!({ "id": item.id, "name": item.name, "request": r.id }), "success");
            r
        }
        Err(e) => {
            audit(ctx, &action, json!({ "target": detail, "error": e.code() }), "failure");
            return Err(e.into());
        }
    };
    if !wait {
        if o.json {
            return o.value(serde_json::to_value(&req).unwrap_or(Value::Null));
        }
        let owner = sched.owner.as_ref().map(|ow| format!("{} pid {}", role_label(o, ow.role), ow.pid)).unwrap_or_default();
        let l = o.t("run.queued", &[&req.id, &owner]);
        return o.line(&l);
    }
    if !o.json {
        let l = o.t("run.waiting", &[]);
        o.line(&l)?;
    }
    let deadline = Instant::now() + timeout;
    let mut followed: Option<(String, i64)> = None;
    let done = loop {
        let r = requests::get(&ctx.conn, &req.id).await?.unwrap_or_else(|| req.clone());
        if follow && !o.json {
            stream_live(ctx, o, &item.id, req.requested_at, &mut followed).await?;
        }
        if r.status.is_final() {
            if follow && !o.json {
                stream_live(ctx, o, &item.id, req.requested_at, &mut followed).await?;
            }
            break r;
        }
        if Instant::now() >= deadline {
            return Err(CliError::new(exit::TIMEOUT, "cli.waitTimeout", o.t("err.waitTimeout", &[&req.id])).with_data(&r));
        }
        ctx.pause().await?;
    };
    finish_request(o, &item.name, done)
}

/// Saída e código de saída de um pedido terminado.
fn finish_request(o: &mut Out<'_>, name: &str, r: RunRequest) -> CliResult {
    let err = match r.status {
        RequestStatus::Done if r.run_status.as_deref() == Some("success") => None,
        RequestStatus::Done => Some(CliError::new(exit::RUN_FAILED, "cli.runFailed", o.t("err.runFailed", &[r.run_status.as_deref().unwrap_or("?")]))),
        RequestStatus::Busy => Some(CliError::new(exit::REFUSED, "cli.busy", o.t("err.busy", &[name]))),
        RequestStatus::Missing => Some(CliError::new(exit::NOT_FOUND, "cli.missing", o.t("err.missing", &[]))),
        _ => Some(CliError::new(exit::REFUSED, "cli.expired", o.t("err.expired", &[]))),
    };
    match err {
        Some(e) => Err(e.with_data(&r)),
        None if o.json => o.value(serde_json::to_value(&r).unwrap_or(Value::Null)),
        None => {
            let msg = r.message.as_deref().filter(|m| !m.is_empty()).map(|m| format!(" — {m}")).unwrap_or_default();
            let l = o.t("run.finished", &[r.run_status.as_deref().unwrap_or(""), &msg]);
            o.line(&l)
        }
    }
}

/// Saída ao vivo da execução que o pedido gerou: a mais recente do alvo
/// começada depois do pedido.
async fn stream_live(ctx: &Ctx, o: &mut Out<'_>, target_id: &str, since_ms: i64, followed: &mut Option<(String, i64)>) -> CliResult {
    if followed.is_none() {
        *followed = runs::recent(&ctx.conn).await?.into_iter().filter(|r| r.target_id == target_id && r.started_at >= since_ms - 2000).max_by_key(|r| r.started_at).map(|r| (r.run_id, 0));
    }
    let Some((id, seq)) = followed.as_mut() else { return Ok(()) };
    loop {
        let Some(d) = runs::detail(&ctx.conn, id, *seq).await? else { return Ok(()) };
        for l in &d.lines {
            print_line(o, l)?;
        }
        *seq = d.last_seq;
        if (d.lines.len() as i64) < runs::MAX_LINES_PER_READ {
            return Ok(());
        }
    }
}
