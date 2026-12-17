//! Linha do tempo de um intervalo de datas: o passado vem do histórico real,
//! o futuro é projetado do cron. O que de fato aconteceu vale mais do que o
//! que deveria ter acontecido (porta `calendarData.js`).

use std::collections::BTreeMap;

use chrono::{DateTime, Duration, Local, TimeZone, Timelike, Utc};
use libsql::{params, Connection};
use serde::Serialize;

use super::{collect_sources, ScheduleKind, ScheduleSource};
use crate::cron::CronSchedule;
use crate::Result;

/// Cron por minuto geraria 1440 ocorrências por dia; o teto mantém a resposta
/// pequena e a tela avisa quais itens foram cortados.
pub const MAX_OCCURRENCES_PER_SOURCE: usize = 500;
/// Mês com as semanas de borda cabe em 42 dias; o resto é folga.
pub const MAX_RANGE_DAYS: i64 = 62;
/// Teto de linhas lidas de cada histórico por consulta.
const MAX_PAST_PER_TABLE: i64 = 5000;
const MESSAGE_MAX_CHARS: usize = 300;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum OccurrenceState {
    Scheduled,
    Success,
    Partial,
    Failed,
    /// Sincronismo/retenção que achou a pasta ocupada e não tocou em nada.
    Busy,
}

impl OccurrenceState {
    fn from_status(s: &str) -> Self {
        match s {
            "success" => Self::Success,
            "partial" => Self::Partial,
            "busy" => Self::Busy,
            // `error`, `timeout` e qualquer coisa estranha: falhou.
            _ => Self::Failed,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Occurrence {
    pub at: DateTime<Utc>,
    /// Data LOCAL (`AAAA-MM-DD`): uma execução às 21:00 é daquele dia para o
    /// operador, diga o UTC o que disser.
    pub day: String,
    pub kind: ScheduleKind,
    pub id: String,
    pub name: String,
    pub state: OccurrenceState,
    /// Só nas projetadas.
    pub cron: Option<String>,
    pub enabled: bool,
    pub duration_ms: Option<u64>,
    pub message: Option<String>,
    pub history_id: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Totals {
    pub scheduled: u32,
    pub success: u32,
    pub partial: u32,
    pub failed: u32,
    pub sources: u32,
}

/// Item cujo futuro foi cortado no teto (cron muito frequente).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Truncated {
    pub kind: ScheduleKind,
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Calendar {
    pub from: DateTime<Utc>,
    pub to: DateTime<Utc>,
    pub days: BTreeMap<String, Vec<Occurrence>>,
    pub totals: Totals,
    /// Carga por hora local do dia (0..23), passado e futuro somados.
    pub hours: [u32; 24],
    pub truncated: Vec<Truncated>,
}

fn day_key(t: DateTime<Utc>) -> String {
    t.with_timezone(&Local).format("%Y-%m-%d").to_string()
}

fn start_of_day(t: DateTime<Local>) -> DateTime<Local> {
    let d = t.date_naive().and_hms_opt(0, 0, 0).expect("meia-noite");
    // Horário de verão pode pular a meia-noite; `earliest` cai no primeiro
    // instante válido do dia.
    Local.from_local_datetime(&d).earliest().unwrap_or(t)
}

fn end_of_day(t: DateTime<Local>) -> DateTime<Local> {
    let d = t.date_naive().and_hms_opt(23, 59, 59).expect("fim do dia");
    Local.from_local_datetime(&d).latest().unwrap_or(t)
}

/// Ocorrências projetadas entre `from` e `to` (inclusive), no máximo `cap`
/// por item. Devolve também os itens que bateram no teto.
pub fn future_occurrences(
    sources: &[ScheduleSource],
    from: DateTime<Local>,
    to: DateTime<Local>,
    include_disabled: bool,
    cap: usize,
) -> (Vec<Occurrence>, Vec<Truncated>) {
    let mut out = Vec::new();
    let mut truncated = Vec::new();
    for s in sources {
        if !s.enabled && !include_disabled {
            continue;
        }
        // Cron recusado não tem futuro: o agendador também não o executaria.
        let Ok(cron) = CronSchedule::parse(&s.cron) else { continue };
        // `next_after` é estrito; um minuto antes inclui o próprio `from`.
        let mut cursor = from - Duration::minutes(1);
        let mut found = 0;
        while let Some(t) = cron.next_after(cursor) {
            if t > to {
                break;
            }
            if found == cap {
                truncated.push(Truncated { kind: s.kind, id: s.id.clone(), name: s.name.clone() });
                break;
            }
            let at = t.with_timezone(&Utc);
            out.push(Occurrence {
                at,
                day: day_key(at),
                kind: s.kind,
                id: s.id.clone(),
                name: s.name.clone(),
                state: OccurrenceState::Scheduled,
                cron: Some(cron.source().to_string()),
                enabled: s.enabled,
                duration_ms: None,
                message: None,
                history_id: None,
            });
            found += 1;
            cursor = t;
        }
    }
    (out, truncated)
}

fn trim_message(s: String) -> Option<String> {
    let s = s.trim();
    (!s.is_empty()).then(|| s.chars().take(MESSAGE_MAX_CHARS).collect())
}

fn parse_ts(s: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(s).ok().map(|d| d.with_timezone(&Utc))
}

/// O que de fato rodou entre `from` e `to`, dos quatro históricos.
pub async fn past_occurrences(conn: &Connection, from: DateTime<Utc>, to: DateTime<Utc>) -> Result<Vec<Occurrence>> {
    // `started_at` é sempre gravado por `DateTime<Utc>::to_rfc3339`, então a
    // comparação de texto respeita a ordem do tempo; o filtro em Rust abaixo
    // descarta qualquer linha fora do formato.
    let (lo, hi) = (from.to_rfc3339(), to.to_rfc3339());
    let mut out = Vec::new();
    let mut push = |kind, history_id: String, id: String, name: String, started: String, status: String, duration_ms: Option<u64>, message: Option<String>| {
        let Some(at) = parse_ts(&started).filter(|t| *t >= from && *t <= to) else { return };
        out.push(Occurrence {
            at,
            day: day_key(at),
            kind,
            id,
            name,
            state: OccurrenceState::from_status(&status),
            cron: None,
            enabled: true,
            duration_ms,
            message,
            history_id: Some(history_id),
        });
    };

    let mut rows = conn
        .query(
            "SELECT id, task_id, task_name, started_at, status, duration_ms, message FROM history \
             WHERE started_at >= ?1 AND started_at <= ?2 ORDER BY started_at LIMIT ?3",
            params![lo.clone(), hi.clone(), MAX_PAST_PER_TABLE],
        )
        .await?;
    while let Some(r) = rows.next().await? {
        push(ScheduleKind::Task, r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, Some(r.get::<i64>(5)?.max(0) as u64), trim_message(r.get(6)?));
    }

    let mut rows = conn
        .query(
            "SELECT id, profile_id, profile_name, started_at, status, duration_ms FROM backup_history \
             WHERE started_at >= ?1 AND started_at <= ?2 ORDER BY started_at LIMIT ?3",
            params![lo.clone(), hi.clone(), MAX_PAST_PER_TABLE],
        )
        .await?;
    while let Some(r) = rows.next().await? {
        push(ScheduleKind::Backup, r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, Some(r.get::<i64>(5)?.max(0) as u64), None);
    }

    // Sincronismo e retenção guardam a execução inteira em `data`.
    for (kind, table) in [(ScheduleKind::Sync, "sync_history"), (ScheduleKind::Retention, "retention_history")] {
        let mut rows = conn
            .query(
                &format!("SELECT id, profile_id, profile_name, started_at, status, data FROM {table} WHERE started_at >= ?1 AND started_at <= ?2 ORDER BY started_at LIMIT ?3"),
                params![lo.clone(), hi.clone(), MAX_PAST_PER_TABLE],
            )
            .await?;
        while let Some(r) = rows.next().await? {
            let data: serde_json::Value = serde_json::from_str(&r.get::<String>(5)?).unwrap_or_default();
            let duration = data.get("durationMs").and_then(|v| v.as_u64());
            let message = data.get("error").and_then(|v| v.as_str()).map(String::from).and_then(trim_message);
            push(kind, r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, duration, message);
        }
    }
    Ok(out)
}

/// Monta o calendário de `from` a `to` (dias locais inteiros). Um intervalo
/// que atravessa `now` recebe os dois lados, partidos neste minuto.
pub fn assemble(
    sources: &[ScheduleSource],
    past: Vec<Occurrence>,
    from: DateTime<Local>,
    to: DateTime<Local>,
    now: DateTime<Local>,
    include_disabled: bool,
) -> Calendar {
    let future_from = if from > now { from } else {
        // O minuto corrente já está rodando (ou rodou): ele aparece pelo histórico.
        now.with_second(0).and_then(|t| t.with_nanosecond(0)).unwrap_or(now) + Duration::minutes(1)
    };
    let (future, truncated) = if to >= future_from {
        future_occurrences(sources, future_from, to, include_disabled, MAX_OCCURRENCES_PER_SOURCE)
    } else {
        (vec![], vec![])
    };

    let mut totals = Totals { sources: sources.iter().filter(|s| s.enabled || include_disabled).count() as u32, ..Default::default() };
    let mut hours = [0u32; 24];
    let mut all: Vec<Occurrence> = past.into_iter().chain(future).collect();
    all.sort_by(|a, b| a.at.cmp(&b.at).then_with(|| a.name.cmp(&b.name)));
    let mut days: BTreeMap<String, Vec<Occurrence>> = BTreeMap::new();
    for o in all {
        match o.state {
            OccurrenceState::Scheduled => totals.scheduled += 1,
            OccurrenceState::Success => totals.success += 1,
            OccurrenceState::Partial => totals.partial += 1,
            OccurrenceState::Failed => totals.failed += 1,
            OccurrenceState::Busy => {}
        }
        hours[o.at.with_timezone(&Local).hour() as usize] += 1;
        days.entry(o.day.clone()).or_default().push(o);
    }
    Calendar { from: from.with_timezone(&Utc), to: to.with_timezone(&Utc), days, totals, hours, truncated }
}

/// Normaliza o pedido da tela: dias locais inteiros, `to >= from`, no máximo
/// `MAX_RANGE_DAYS` dias.
pub fn normalize_range(from: DateTime<Utc>, to: DateTime<Utc>) -> (DateTime<Local>, DateTime<Local>) {
    let from = start_of_day(from.with_timezone(&Local));
    let to = end_of_day(to.with_timezone(&Local).max(from));
    let limit = end_of_day(from + Duration::days(MAX_RANGE_DAYS - 1));
    (from, to.min(limit))
}

pub async fn build(conn: &Connection, from: DateTime<Utc>, to: DateTime<Utc>, include_disabled: bool) -> Result<Calendar> {
    let (from, to) = normalize_range(from, to);
    let now = Local::now();
    let sources = collect_sources(conn).await?;
    let past = if from < now {
        past_occurrences(conn, from.with_timezone(&Utc), to.min(now).with_timezone(&Utc)).await?
    } else {
        vec![]
    };
    Ok(assemble(&sources, past, from, to, now, include_disabled))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{Db, DbConfig};
    use crate::model::{HistoryEntry, RunStatus, TaskInput};
    use crate::repo::{HistoryRepo, TaskRepo};

    fn local(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> DateTime<Local> {
        Local.with_ymd_and_hms(y, mo, d, h, mi, 0).unwrap()
    }

    fn src(kind: ScheduleKind, id: &str, cron: &str, enabled: bool) -> ScheduleSource {
        ScheduleSource { kind, id: id.into(), name: id.into(), cron: cron.into(), enabled }
    }

    #[test]
    fn projeta_o_futuro_e_respeita_o_teto() {
        let sources = vec![
            src(ScheduleKind::Backup, "b", "0 2 * * *", true),
            src(ScheduleKind::Task, "t", "* * * * *", true),
            src(ScheduleKind::Sync, "off", "0 3 * * *", false),
            src(ScheduleKind::Retention, "ruim", "61 * * * *", true),
        ];
        let (occ, cut) = future_occurrences(&sources, local(2026, 12, 1, 0, 0), local(2026, 12, 3, 23, 59), false, 100);
        assert_eq!(occ.iter().filter(|o| o.id == "b").count(), 3);
        assert_eq!(occ.iter().filter(|o| o.id == "t").count(), 100, "cron por minuto para no teto");
        assert!(occ.iter().all(|o| o.id != "off" && o.id != "ruim"));
        assert_eq!(cut.len(), 1);
        assert_eq!(cut[0].id, "t");
        // O próprio `from` conta quando casa.
        assert_eq!(occ.iter().find(|o| o.id == "t").unwrap().at, local(2026, 12, 1, 0, 0).with_timezone(&Utc));

        let (occ, _) = future_occurrences(&sources, local(2026, 12, 1, 0, 0), local(2026, 12, 1, 23, 59), true, 10);
        assert!(occ.iter().any(|o| o.id == "off" && !o.enabled));
    }

    #[test]
    fn passado_do_historico_futuro_do_cron() {
        let sources = vec![src(ScheduleKind::Task, "t", "0 2 * * *", true)];
        let now = local(2026, 12, 10, 12, 0);
        let ran = Occurrence {
            at: local(2026, 12, 10, 2, 0).with_timezone(&Utc),
            day: "2026-12-10".into(),
            kind: ScheduleKind::Task,
            id: "t".into(),
            name: "t".into(),
            state: OccurrenceState::Failed,
            cron: None,
            enabled: true,
            duration_ms: Some(5),
            message: None,
            history_id: Some("h".into()),
        };
        let (from, to) = (local(2026, 12, 9, 0, 0), local(2026, 12, 12, 23, 59));
        let cal = assemble(&sources, vec![ran], from, to, now, false);
        // Dia 10 só tem a execução real; o 02:00 projetado do dia 10 já passou.
        assert_eq!(cal.days["2026-12-10"].len(), 1);
        assert_eq!(cal.days["2026-12-10"][0].state, OccurrenceState::Failed);
        assert!(!cal.days.contains_key("2026-12-09"), "passado sem histórico fica vazio");
        assert_eq!(cal.days["2026-12-11"][0].state, OccurrenceState::Scheduled);
        assert_eq!((cal.totals.failed, cal.totals.scheduled), (1, 2));
        assert_eq!(cal.hours[2], 3);
    }

    #[test]
    fn intervalo_normalizado() {
        let (f, t) = normalize_range(local(2026, 1, 1, 15, 30).with_timezone(&Utc), local(2027, 1, 1, 0, 0).with_timezone(&Utc));
        assert_eq!(f, local(2026, 1, 1, 0, 0));
        assert_eq!(t.date_naive(), (f + Duration::days(MAX_RANGE_DAYS - 1)).date_naive());
        let (f2, t2) = normalize_range(local(2026, 1, 5, 0, 0).with_timezone(&Utc), local(2026, 1, 1, 0, 0).with_timezone(&Utc));
        assert_eq!(f2.date_naive(), t2.date_naive(), "fim antes do começo vira um dia só");
    }

    #[tokio::test]
    async fn le_os_historicos_no_intervalo() {
        let db = Db::open(&DbConfig::Memory).await.unwrap();
        let c = db.conn().clone();
        let task = TaskRepo(&c)
            .create(TaskInput {
                name: "Limpa".into(),
                cron_expression: "0 2 * * *".into(),
                script_path: "C:\\x.bat".into(),
                script_kind: None,
                arguments: vec![],
                working_directory: None,
                description: String::new(),
                enabled: true,
                timeout_secs: None,
            })
            .await
            .unwrap();
        let at = Utc::now() - Duration::hours(1);
        for (id, when, status) in [("h1", at, RunStatus::Timeout), ("h2", at - Duration::days(30), RunStatus::Success)] {
            HistoryRepo(&c)
                .insert(&HistoryEntry {
                    id: id.into(),
                    task_id: task.id.clone(),
                    task_name: task.name.clone(),
                    started_at: when,
                    duration_ms: 1200,
                    status,
                    exit_code: None,
                    message: "x".repeat(1000),
                    stdout: String::new(),
                    stderr: String::new(),
                })
                .await
                .unwrap();
        }
        c.execute(
            "INSERT INTO sync_history (id, profile_id, profile_name, started_at, status, data) VALUES ('s1','p','Docs',?1,'busy','{\"durationMs\":7}')",
            params![at.to_rfc3339()],
        )
        .await
        .unwrap();

        let past = past_occurrences(&c, at - Duration::hours(2), Utc::now()).await.unwrap();
        assert_eq!(past.len(), 2);
        let t = past.iter().find(|o| o.kind == ScheduleKind::Task).unwrap();
        assert_eq!((t.state, t.history_id.as_deref()), (OccurrenceState::Failed, Some("h1")));
        assert_eq!(t.message.as_ref().unwrap().chars().count(), MESSAGE_MAX_CHARS);
        let s = past.iter().find(|o| o.kind == ScheduleKind::Sync).unwrap();
        assert_eq!((s.state, s.duration_ms), (OccurrenceState::Busy, Some(7)));

        let cal = build(&c, at - Duration::days(1), Utc::now() + Duration::days(2), false).await.unwrap();
        assert_eq!(cal.totals.sources, 1);
        assert!(cal.totals.scheduled >= 2);
    }
}
