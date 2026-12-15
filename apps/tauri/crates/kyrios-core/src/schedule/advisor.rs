//! Aviso de agenda que colide e sugestão de horário livre (porta
//! `scheduleAdvisor.js`).
//!
//! Dois trabalhos pesados no mesmo minuto são um problema real: backup e
//! tarefa batendo no mesmo banco às 02:00 transformam uma noite rápida numa
//! lenta. A comparação é por horário real de disparo, não pelo texto:
//! `0 2 * * *` e `*/30 2 * * *` colidem, `0 2 * * 1` e `0 2 * * 2` não.

use std::collections::BTreeSet;

use chrono::{DateTime, Duration, Local, Timelike, Utc};
use serde::{Deserialize, Serialize};

use super::{ScheduleKind, ScheduleSource};
use crate::cron::CronSchedule;
use crate::Result;

/// Uma semana cobre agendas semanais.
pub const HORIZON_HOURS: i64 = 24 * 7;
/// Quantas colisões a tela lista; a contagem total vem à parte.
const MAX_CONFLICTS_LISTED: usize = 20;

/// Minutos de disparo (época em minutos) dentro do horizonte. Sem teto de
/// amostras: o Electron parava em 400 e um cron por minuto "esquecia" a
/// colisão das 02:00 se a janela começasse às 18:00. Uma semana de minutos
/// (10 080) é pouco para o `next_after` compilado.
pub fn fire_times(cron: &CronSchedule, from: DateTime<Local>, horizon: Duration) -> BTreeSet<i64> {
    let end = from + horizon;
    let mut out = BTreeSet::new();
    let mut cursor = from - Duration::minutes(1);
    while let Some(t) = cron.next_after(cursor) {
        if t >= end {
            break;
        }
        out.insert(t.timestamp() / 60);
        cursor = t;
    }
    out
}

/// Item que ainda não foi salvo (ex.: as linhas anteriores da criação em lote).
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingSchedule {
    pub name: String,
    pub cron: String,
}

/// Quem já está sendo editado não colide consigo mesmo.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Exclude {
    pub kind: ScheduleKind,
    pub id: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Conflict {
    pub kind: ScheduleKind,
    /// Vazio para item ainda não salvo.
    pub id: String,
    pub name: String,
    pub cron: String,
    /// Primeiro minuto em comum.
    pub at: DateTime<Utc>,
    /// Minutos em comum dentro do horizonte.
    pub shared_count: u32,
    pub pending: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Suggestion {
    pub expression: String,
    pub minute: u32,
    pub moved_by: u32,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Advice {
    pub conflicts: Vec<Conflict>,
    pub total_conflicts: u32,
    pub suggestion: Option<Suggestion>,
    /// Quantos itens agendados foram comparados (a tela só diz "sem
    /// colisão" se havia com o que comparar).
    pub total_scheduled: u32,
}

struct Other {
    kind: ScheduleKind,
    id: String,
    name: String,
    cron: String,
    pending: bool,
    times: BTreeSet<i64>,
}

/// Compara `expression` com os itens habilitados e os pendentes.
pub fn advise(
    expression: &str,
    sources: &[ScheduleSource],
    pending: &[PendingSchedule],
    exclude: Option<&Exclude>,
    from: DateTime<Local>,
) -> Result<Advice> {
    let mine = CronSchedule::parse(expression)?;
    let from = from.with_second(0).and_then(|t| t.with_nanosecond(0)).unwrap_or(from);
    let horizon = Duration::hours(HORIZON_HOURS);

    let saved = sources
        .iter()
        .filter(|s| s.enabled && !exclude.is_some_and(|e| e.kind == s.kind && e.id == s.id))
        .map(|s| (s.kind, s.id.clone(), s.name.clone(), s.cron.clone(), false));
    let unsaved = pending.iter().map(|p| (ScheduleKind::Task, String::new(), p.name.clone(), p.cron.clone(), true));
    let others: Vec<Other> = saved
        .chain(unsaved)
        .filter_map(|(kind, id, name, cron, pending)| {
            let c = CronSchedule::parse(&cron).ok()?;
            Some(Other { kind, id, name, cron: c.source().to_string(), pending, times: fire_times(&c, from, horizon) })
        })
        .collect();

    let my_times = fire_times(&mine, from, horizon);
    let mut conflicts: Vec<Conflict> = others
        .iter()
        .filter_map(|o| {
            let mut shared = my_times.intersection(&o.times);
            let first = *shared.next()?;
            Some(Conflict {
                kind: o.kind,
                id: o.id.clone(),
                name: o.name.clone(),
                cron: o.cron.clone(),
                at: DateTime::from_timestamp(first * 60, 0).unwrap_or_default(),
                shared_count: 1 + shared.count() as u32,
                pending: o.pending,
            })
        })
        .collect();
    // A colisão mais próxima primeiro: é com ela que o operador se importa.
    conflicts.sort_by(|a, b| a.at.cmp(&b.at).then_with(|| a.name.cmp(&b.name)));
    let total_conflicts = conflicts.len() as u32;

    let suggestion = if conflicts.is_empty() {
        None
    } else {
        let busy: BTreeSet<i64> = others.iter().flat_map(|o| o.times.iter().copied()).collect();
        suggest_free_slot(&mine, &busy, from, horizon)
    };
    conflicts.truncate(MAX_CONFLICTS_LISTED);
    Ok(Advice { conflicts, total_conflicts, suggestion, total_scheduled: others.len() as u32 })
}

/// Minuto próximo que não colide com nada.
///
/// Só o campo MINUTO muda: o operador escolheu "todo dia às 2h" por um
/// motivo, e mexer na hora ou no dia mudaria em silêncio o que ele pediu.
/// Sem um minuto literal único (`*/5`, `0,30`) não há mudança pequena e
/// honesta a oferecer: `None`.
pub fn suggest_free_slot(mine: &CronSchedule, busy: &BTreeSet<i64>, from: DateTime<Local>, horizon: Duration) -> Option<Suggestion> {
    let parts: Vec<&str> = mine.source().split(' ').collect();
    let current: u32 = parts[0].parse().ok().filter(|m| *m < 60)?;
    // Em ordem de distância, para a sugestão ficar perto do que foi pedido.
    let mut order = Vec::with_capacity(59);
    for delta in 1..60 {
        for m in [(current + delta) % 60, (current + 60 - delta) % 60] {
            if !order.contains(&m) {
                order.push(m);
            }
        }
    }
    for minute in order {
        let expression = std::iter::once(minute.to_string()).chain(parts[1..].iter().map(|s| s.to_string())).collect::<Vec<_>>().join(" ");
        let candidate = CronSchedule::parse(&expression).ok()?;
        if fire_times(&candidate, from, horizon).is_disjoint(busy) {
            let diff = minute.abs_diff(current);
            return Some(Suggestion { expression, minute, moved_by: diff.min(60 - diff) });
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn src(kind: ScheduleKind, id: &str, cron: &str) -> ScheduleSource {
        ScheduleSource { kind, id: id.into(), name: format!("n-{id}"), cron: cron.into(), enabled: true }
    }
    fn from() -> DateTime<Local> {
        Local.with_ymd_and_hms(2026, 12, 14, 18, 0, 0).unwrap()
    }

    #[test]
    fn compara_horarios_reais_e_nao_o_texto() {
        let sources = vec![
            src(ScheduleKind::Backup, "b", "*/30 2 * * *"),
            src(ScheduleKind::Task, "segunda", "0 2 * * 1"),
            src(ScheduleKind::Sync, "s", "0 3 * * *"),
        ];
        // 2026-12-14 é segunda; a semana à frente tem terça a segunda seguinte.
        let a = advise("0 2 * * 2", &sources, &[], None, from()).unwrap();
        let names: Vec<_> = a.conflicts.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, vec!["n-b"], "terça às 02:00 colide com */30 2, não com a de segunda");
        assert_eq!(a.conflicts[0].shared_count, 1);
        assert_eq!(a.total_scheduled, 3);
    }

    #[test]
    fn cron_por_minuto_ve_colisao_longe_do_inicio() {
        // Bug do Electron: 400 amostras = só até 00:40; o 02:00 sumia.
        let a = advise("0 2 * * *", &[src(ScheduleKind::Task, "t", "* * * * *")], &[], None, from()).unwrap();
        assert_eq!(a.conflicts.len(), 1);
        assert_eq!(a.conflicts[0].shared_count, 7);
        assert_eq!(a.suggestion, None, "tudo ocupado: nenhum minuto livre");
    }

    #[test]
    fn ignora_o_proprio_item_e_desabilitados() {
        let mut off = src(ScheduleKind::Task, "off", "0 2 * * *");
        off.enabled = false;
        let sources = vec![src(ScheduleKind::Backup, "x", "0 2 * * *"), src(ScheduleKind::Task, "x", "0 2 * * *"), off];
        let a = advise("0 2 * * *", &sources, &[], Some(&Exclude { kind: ScheduleKind::Backup, id: "x".into() }), from()).unwrap();
        assert_eq!(a.conflicts.len(), 1, "mesmo id em outro tipo ainda conta");
        assert_eq!(a.conflicts[0].kind, ScheduleKind::Task);
    }

    #[test]
    fn sugere_o_minuto_livre_mais_proximo() {
        let sources = vec![src(ScheduleKind::Backup, "b", "0 2 * * *"), src(ScheduleKind::Task, "t", "1 2 * * *")];
        let a = advise("0 2 * * *", &sources, &[], None, from()).unwrap();
        assert_eq!(a.suggestion, Some(Suggestion { expression: "59 2 * * *".into(), minute: 59, moved_by: 1 }));
        // Sem minuto literal, nada a sugerir.
        assert_eq!(advise("*/30 2 * * *", &sources, &[], None, from()).unwrap().suggestion, None);
    }

    #[test]
    fn pendentes_do_lote_tambem_colidem() {
        let p = [PendingSchedule { name: "linha 1".into(), cron: "*/15 3 * * *".into() }];
        let a = advise("45 3 * * *", &[], &p, None, from()).unwrap();
        assert!(a.conflicts[0].pending);
        assert!(advise("61 * * * *", &[], &p, None, from()).is_err());
    }
}
