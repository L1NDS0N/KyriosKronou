//! Relatórios (só leitura): resumo do painel e histórico com filtros.

use chrono::{DateTime, Local, NaiveDate, Utc};
use serde::Serialize;
use serde_json::json;

use kyrios_core::backup::repo::{BackupRepo, BACKUP_HISTORY_KEEP};
use kyrios_core::repo::{self, HistoryRepo};
use kyrios_core::retention::repo::RetentionRepo;
use kyrios_core::sync::SyncRepo;

use crate::resources::{items, Kind};
use crate::{csv, emit_export, exit, fmt_ms, fmt_time, CliError, CliResult, Ctx, HistKind, HistoryArgs, Out};

fn local_midnight(d: NaiveDate) -> DateTime<Utc> {
    d.and_hms_opt(0, 0, 0).and_then(|t| t.and_local_timezone(Local).earliest()).map(|t| t.with_timezone(&Utc)).unwrap_or_else(Utc::now)
}

pub async fn summary(ctx: &Ctx, o: &mut Out<'_>) -> CliResult {
    for screen in ["history", "backups", "sync", "retention"] {
        ctx.need(o, screen, "view")?;
    }
    let conn = &ctx.conn;
    let stats = repo::dashboard_stats(conn, local_midnight(Local::now().date_naive())).await?;
    let count = |v: &[crate::resources::Item]| (v.len(), v.iter().filter(|i| i.enabled).count());
    let backups = count(&items(conn, Kind::Backup).await?);
    let syncs = count(&items(conn, Kind::Sync).await?);
    let retention = count(&items(conn, Kind::Retention).await?);
    let bstats = BackupRepo(conn).stats(None).await?;
    let running = kyrios_core::runs::active(conn).await?;
    let sched = crate::live::scheduler_state(conn).await?;
    if o.json {
        return o.value(json!({
            "dashboard": stats,
            "backups": { "profiles": backups.0, "enabled": backups.1, "history": bstats },
            "syncs": { "profiles": syncs.0, "enabled": syncs.1 },
            "retention": { "profiles": retention.0, "enabled": retention.1 },
            "running": running.len(),
            "scheduler": sched,
        }));
    }
    let s = |n: usize| n.to_string();
    let title = o.t("summary.title", &[&o.t("app.title", &[])]);
    let lines = [
        title,
        o.t("summary.tasks", &[&stats.total_tasks.to_string(), &stats.active_tasks.to_string()]),
        o.t("summary.today", &[&stats.success_today.to_string(), &stats.errors_today.to_string()]),
        o.t("summary.backups", &[&s(backups.0), &s(backups.1), &bstats.total.to_string(), &bstats.failed.to_string(), &human_bytes(bstats.total_size)]),
        o.t("summary.syncs", &[&s(syncs.0), &s(syncs.1)]),
        o.t("summary.retention", &[&s(retention.0), &s(retention.1)]),
        o.t("summary.running", &[&s(running.len())]),
        crate::live::scheduler_line(o, &sched),
    ];
    for l in lines {
        o.line(&l)?;
    }
    Ok(())
}

pub(crate) fn human_bytes(b: u64) -> String {
    const U: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = b as f64;
    let mut i = 0;
    while v >= 1024.0 && i < U.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 { format!("{b} B") } else { format!("{v:.1} {}", U[i]) }
}

/// Uma execução de qualquer tipo, no formato comum do relatório.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryRow {
    pub kind: &'static str,
    pub run_id: String,
    pub target_id: String,
    pub target_name: String,
    pub started_at: DateTime<Utc>,
    pub duration_ms: u64,
    pub status: String,
    pub detail: String,
}

/// AAAA-MM-DD (hora local) ou RFC 3339. `end` = fim do dia (o `--until` é inclusivo).
fn parse_when(o: &Out<'_>, s: &str, end: bool) -> CliResult<DateTime<Utc>> {
    if let Ok(t) = DateTime::parse_from_rfc3339(s) {
        return Ok(t.with_timezone(&Utc));
    }
    match NaiveDate::parse_from_str(s, "%Y-%m-%d") {
        Ok(d) => Ok(local_midnight(if end { d.succ_opt().unwrap_or(d) } else { d })),
        Err(_) => Err(CliError::new(exit::USAGE, "cli.invalidDate", o.t("err.invalidDate", &[s]))),
    }
}

/// Tipos pedidos (sem `--kind`, os que a conta vê). Pedir um que ela não vê
/// é recusado; omiti-lo calado pareceria "sem execuções".
fn visible(ctx: &Ctx, o: &Out<'_>, kinds: &[HistKind]) -> CliResult<Vec<HistKind>> {
    let screen = |k: HistKind| match k {
        HistKind::Tasks => "history",
        HistKind::Backups => "backups",
        HistKind::Syncs => "sync",
        HistKind::Retention => "retention",
    };
    if kinds.is_empty() {
        let all: Vec<HistKind> = [HistKind::Tasks, HistKind::Backups, HistKind::Syncs, HistKind::Retention].into_iter().filter(|k| ctx.can(screen(*k), "view")).collect();
        if all.is_empty() {
            ctx.need(o, "history", "view")?;
        }
        return Ok(all);
    }
    for k in kinds {
        ctx.need(o, screen(*k), "view")?;
    }
    Ok(kinds.to_vec())
}

async fn collect(ctx: &Ctx, kinds: &[HistKind]) -> CliResult<Vec<HistoryRow>> {
    let conn = &ctx.conn;
    let want = |k| kinds.contains(&k);
    let mut rows = vec![];
    if want(HistKind::Tasks) {
        for h in HistoryRepo(conn).recent(kyrios_core::scheduler::HISTORY_KEEP, None).await? {
            rows.push(HistoryRow { kind: "task", run_id: h.id, target_id: h.task_id, target_name: h.task_name, started_at: h.started_at, duration_ms: h.duration_ms, status: h.status.as_str().into(), detail: h.message });
        }
    }
    if want(HistKind::Backups) {
        for r in BackupRepo(conn).history(BACKUP_HISTORY_KEEP).await? {
            let failed: Vec<String> = r.results.iter().filter(|d| !d.success).map(|d| format!("{}: {}", d.database, d.message)).collect();
            let detail = if failed.is_empty() { format!("{} db, {}", r.results.len(), human_bytes(r.total_size)) } else { failed.join("; ") };
            rows.push(HistoryRow { kind: "backup", run_id: r.id, target_id: r.profile_id, target_name: r.profile_name, started_at: r.started_at, duration_ms: r.duration_ms, status: r.status.as_str().into(), detail });
        }
    }
    if want(HistKind::Syncs) {
        for r in SyncRepo(conn).history(kyrios_core::sync::repo::HISTORY_KEEP).await? {
            let mut detail = format!("copied={} deleted={} failed={} → {}", r.copied, r.deleted, r.failed.len(), r.dest);
            if let Some(e) = &r.error {
                detail = format!("{e}; {detail}");
            }
            rows.push(HistoryRow { kind: "sync", run_id: r.id, target_id: r.profile_id, target_name: r.profile_name, started_at: r.started_at, duration_ms: r.duration_ms, status: r.status, detail });
        }
    }
    if want(HistKind::Retention) {
        for r in RetentionRepo(conn).history(kyrios_core::retention::repo::HISTORY_KEEP).await? {
            let mut detail = format!("deleted={} freed={} {}", r.deleted, human_bytes(r.freed), r.folder_path);
            if let Some(e) = &r.error {
                detail = format!("{e}; {detail}");
            }
            rows.push(HistoryRow { kind: "retention", run_id: r.id, target_id: r.profile_id, target_name: r.profile_name, started_at: r.started_at, duration_ms: r.duration_ms, status: r.status, detail });
        }
    }
    rows.sort_by_key(|r| std::cmp::Reverse(r.started_at));
    Ok(rows)
}

pub(crate) fn filter(rows: Vec<HistoryRow>, since: Option<DateTime<Utc>>, until: Option<DateTime<Utc>>, status: Option<&str>, target: Option<&str>, limit: usize) -> Vec<HistoryRow> {
    let target = target.map(str::to_lowercase);
    rows.into_iter()
        .filter(|r| since.is_none_or(|s| r.started_at >= s))
        .filter(|r| until.is_none_or(|u| r.started_at < u))
        .filter(|r| status.is_none_or(|s| r.status.eq_ignore_ascii_case(s)))
        .filter(|r| target.as_deref().is_none_or(|t| r.target_id == t || r.target_name.to_lowercase() == t))
        .take(limit)
        .collect()
}

pub async fn history(ctx: &Ctx, o: &mut Out<'_>, a: HistoryArgs) -> CliResult {
    let since = a.since.as_deref().map(|s| parse_when(o, s, false)).transpose()?;
    let until = a.until.as_deref().map(|s| parse_when(o, s, true)).transpose()?;
    let rows = filter(collect(ctx, &visible(ctx, o, &a.kinds)?).await?, since, until, a.status.as_deref(), a.target.as_deref(), a.limit);
    if a.export.csv {
        let cells: Vec<Vec<String>> = rows
            .iter()
            .map(|r| vec![r.kind.into(), r.run_id.clone(), r.target_id.clone(), r.target_name.clone(), r.started_at.to_rfc3339(), r.duration_ms.to_string(), r.status.clone(), r.detail.clone()])
            .collect();
        return emit_export(ctx, o, &a.export, csv(&["kind", "runId", "targetId", "targetName", "startedAt", "durationMs", "status", "detail"], &cells));
    }
    if o.json {
        let v = serde_json::to_value(&rows).map_err(|e| CliError::new(exit::ERROR, "error.json", e.to_string()))?;
        return match &a.export.output {
            Some(_) => emit_export(ctx, o, &a.export, serde_json::to_string_pretty(&v).unwrap_or_default() + "\n"),
            None => o.value(v),
        };
    }
    let cells: Vec<Vec<String>> = rows
        .iter()
        .map(|r| {
            let detail: String = r.detail.chars().take(80).collect();
            vec![fmt_time(r.started_at), o.t(&format!("kind.{}", r.kind), &[]), r.target_name.clone(), r.status.clone(), fmt_ms(r.duration_ms as i64), detail]
        })
        .collect();
    o.table(&["col.started", "col.kind", "col.target", "col.status", "col.duration", "col.detail"], &cells)
}
