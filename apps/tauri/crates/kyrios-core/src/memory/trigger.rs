//! Decisão de disparo da limpeza de RAM. Pura (sem relógio nem sistema), para
//! testar histerese, tempo sustentado e intervalo mínimo sem esperar minutos.

use chrono::{DateTime, Local};

use super::{MemoryConfig, TriggerMode};
use crate::cron::CronSchedule;

/// Modo por tempo: vence no minuto que o cron casa. O agendador ainda passa
/// pelo `FireGuard` (um disparo por minuto, sem sobrepor).
pub fn schedule_due(cfg: &MemoryConfig, minute: &DateTime<Local>) -> bool {
    cfg.enabled && cfg.trigger == TriggerMode::Schedule && CronSchedule::parse(&cfg.cron_expression).map(|c| c.matches(minute)).unwrap_or(false)
}

/// Menor distância, em minutos, entre dois disparos do cron (None: dispara uma
/// vez ou nunca). Varre um ano bissexto inteiro em UTC, minuto a minuto, para
/// pegar dia 29/02, viradas de hora, dia e ano; sem horário de verão no meio.
pub fn shortest_gap_minutes(cron: &CronSchedule) -> Option<i64> {
    use chrono::{Duration, TimeZone, Utc};
    let start = Utc.with_ymd_and_hms(2027, 12, 31, 0, 0, 0).unwrap();
    let end = Utc.with_ymd_and_hms(2029, 1, 2, 0, 0, 0).unwrap();
    let (mut t, mut last, mut best): (_, Option<i64>, Option<i64>) = (start, None, None);
    while t < end {
        if cron.matches(&t) {
            let m = t.timestamp() / 60;
            if let Some(prev) = last {
                best = Some(best.map_or(m - prev, |b: i64| b.min(m - prev)));
            }
            last = Some(m);
        }
        t += Duration::minutes(1);
    }
    best
}

/// Agendada só dispara se a última limpeza (de qualquer origem) começou há pelo
/// menos o intervalo mínimo. A validação já recusa cron mais frequente; isto
/// segura uma configuração gravada antes da regra e um "Limpar agora" recente.
pub fn schedule_gap_ok(last_ms: Option<i64>, now_ms: i64) -> bool {
    last_ms.is_none_or(|last| now_ms - last >= super::MIN_SCHEDULE_GAP_MINUTES * 60_000)
}

/// Estado do modo por consumo, vivo no agendador dono do lease. Recomeça
/// armado quando o lease troca de processo: o pior caso é uma limpeza a mais,
/// e o intervalo mínimo (lido do histórico) continua valendo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsageTrigger {
    /// Desde quando (ms) o uso está no limite ou acima, sem interrupção.
    above_since: Option<i64>,
    /// Desarma ao disparar; só rearma quando o uso cai abaixo do limite menos
    /// a histerese. Sem isso, uma limpeza que não baixa o uso dispararia a
    /// cada intervalo mínimo, para sempre.
    armed: bool,
}

impl Default for UsageTrigger {
    fn default() -> Self {
        Self { above_since: None, armed: true }
    }
}

impl UsageTrigger {
    pub fn armed(&self) -> bool {
        self.armed
    }

    /// Uma amostra de uso (`load_percent`, 0–100) em `now_ms`. `last_run_ms`
    /// é a última limpeza de qualquer gatilho (manual e por tempo contam: a
    /// memória acabou de ser limpa). Devolve `true` se deve limpar agora.
    pub fn observe(&mut self, cfg: &MemoryConfig, now_ms: i64, load_percent: u8, last_run_ms: Option<i64>) -> bool {
        if !cfg.enabled || cfg.trigger != TriggerMode::Usage {
            *self = Self::default();
            return false;
        }
        let threshold = cfg.threshold_percent;
        let rearm = threshold.saturating_sub(cfg.hysteresis_percent);
        if load_percent < threshold {
            // Abaixo do limite interrompe a contagem; rearma só abaixo da faixa.
            self.above_since = None;
            if load_percent < rearm {
                self.armed = true;
            }
            return false;
        }
        if !self.armed {
            return false;
        }
        let since = *self.above_since.get_or_insert(now_ms);
        if now_ms - since < i64::from(cfg.sustain_secs) * 1000 {
            return false;
        }
        if let Some(last) = last_run_ms {
            if now_ms - last < i64::from(cfg.cooldown_minutes) * 60_000 {
                // Continua armado e acima: dispara quando o intervalo vencer.
                return false;
            }
        }
        self.armed = false;
        self.above_since = None;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn cfg() -> MemoryConfig {
        MemoryConfig { enabled: true, trigger: TriggerMode::Usage, threshold_percent: 85, hysteresis_percent: 5, sustain_secs: 60, cooldown_minutes: 30, ..MemoryConfig::default() }
    }
    const S: i64 = 1000;
    const MIN: i64 = 60 * S;

    #[test]
    fn so_dispara_depois_do_tempo_sustentado() {
        let (c, mut t) = (cfg(), UsageTrigger::default());
        assert!(!t.observe(&c, 0, 90, None));
        assert!(!t.observe(&c, 45 * S, 92, None), "45 s acima ainda não basta");
        assert!(t.observe(&c, 60 * S, 88, None));
    }

    #[test]
    fn queda_abaixo_do_limite_zera_a_contagem() {
        let (c, mut t) = (cfg(), UsageTrigger::default());
        assert!(!t.observe(&c, 0, 90, None));
        assert!(!t.observe(&c, 30 * S, 84, None));
        assert!(!t.observe(&c, 45 * S, 90, None));
        assert!(!t.observe(&c, 90 * S, 90, None), "recomeçou em 45 s");
        assert!(t.observe(&c, 105 * S, 90, None));
    }

    #[test]
    fn histerese_nao_rearma_dentro_da_faixa() {
        let (c, mut t) = (cfg(), UsageTrigger::default());
        t.observe(&c, 0, 90, None);
        assert!(t.observe(&c, 60 * S, 90, None));
        // A limpeza não baixou o uso: não dispara de novo, nem depois do intervalo.
        assert!(!t.observe(&c, 120 * MIN, 90, Some(60 * S)));
        assert!(!t.observe(&c, 121 * MIN, 82, Some(60 * S)), "82 ≥ 85 − 5: ainda na faixa");
        assert!(!t.observe(&c, 122 * MIN, 90, Some(60 * S)));
        assert!(!t.observe(&c, 200 * MIN, 90, Some(60 * S)));
        assert!(!t.armed());
        // Abaixo de 80: rearma, e volta a contar o tempo sustentado.
        assert!(!t.observe(&c, 201 * MIN, 79, Some(60 * S)));
        assert!(t.armed());
        assert!(!t.observe(&c, 202 * MIN, 90, Some(60 * S)));
        assert!(t.observe(&c, 203 * MIN, 90, Some(60 * S)));
    }

    #[test]
    fn intervalo_minimo_adia_e_dispara_quando_vence() {
        let (c, mut t) = (cfg(), UsageTrigger::default());
        // Limpeza manual há 10 min.
        let last = Some(0);
        assert!(!t.observe(&c, 10 * MIN, 95, last));
        assert!(!t.observe(&c, 11 * MIN, 95, last), "sustentado, mas dentro dos 30 min");
        assert!(!t.observe(&c, 29 * MIN, 95, last));
        assert!(t.observe(&c, 30 * MIN, 95, last));
    }

    #[test]
    fn sustentado_zero_dispara_na_primeira_amostra() {
        let mut c = cfg();
        c.sustain_secs = 0;
        assert!(UsageTrigger::default().observe(&c, 0, 85, None), "no limite conta como acima");
    }

    #[test]
    fn desligado_ou_modo_tempo_nunca_dispara_por_consumo_e_reinicia_o_estado() {
        let mut c = cfg();
        let mut t = UsageTrigger::default();
        t.observe(&c, 0, 99, None);
        c.trigger = TriggerMode::Schedule;
        assert!(!t.observe(&c, 10 * MIN, 99, None));
        assert_eq!(t, UsageTrigger::default());
        c.trigger = TriggerMode::Usage;
        c.enabled = false;
        assert!(!t.observe(&c, 20 * MIN, 99, None));
    }

    #[test]
    fn agendada_respeita_quinze_minutos_desde_a_ultima() {
        assert!(schedule_gap_ok(None, 0));
        assert!(!schedule_gap_ok(Some(0), 14 * MIN + 59_000));
        assert!(schedule_gap_ok(Some(0), 15 * MIN));
    }

    #[test]
    fn menor_distancia_do_cron() {
        let gap = |e: &str| shortest_gap_minutes(&CronSchedule::parse(e).unwrap());
        assert_eq!(gap("*/30 * * * *"), Some(30));
        assert_eq!(gap("50,55 * * * *"), Some(5));
        assert_eq!(gap("0 23 * * *"), Some(1440));
        // 29/02 só em ano bissexto: cai uma vez no ano varrido, sem par.
        assert_eq!(gap("0 3 29 2 *"), None);
    }

    #[test]
    fn por_tempo_segue_o_cron_e_so_ligado() {
        let mut c = MemoryConfig { enabled: true, trigger: TriggerMode::Schedule, cron_expression: "*/30 * * * *".into(), ..MemoryConfig::default() };
        let at = |h, m| Local.with_ymd_and_hms(2026, 12, 17, h, m, 0).unwrap();
        assert!(schedule_due(&c, &at(3, 30)));
        assert!(!schedule_due(&c, &at(3, 31)));
        c.trigger = TriggerMode::Usage;
        assert!(!schedule_due(&c, &at(3, 30)));
        c.trigger = TriggerMode::Schedule;
        c.enabled = false;
        assert!(!schedule_due(&c, &at(3, 30)));
        c.enabled = true;
        c.cron_expression = "lixo".into();
        assert!(!schedule_due(&c, &at(3, 30)));
    }
}
