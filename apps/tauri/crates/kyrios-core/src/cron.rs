//! Expressões cron de 5 campos (minuto hora dia-do-mês mês dia-da-semana).
//!
//! Reescrita do `cronParser.js`, corrigindo o que o original fazia errado:
//! - `a/n` e `a-b/n` ignoravam a base (`5/10` disparava em 0, 10, 20...);
//! - dia-do-mês e dia-da-semana restritos ao mesmo tempo combinam com **OU**,
//!   como no cron do Unix (`0 0 1 * 1` = dia 1 *ou* segunda), e não com E;
//! - a validação aceitava `3-1` dentro de listas e passos `*/0` em casos limite.
//!
//! A expressão é compilada uma vez num conjunto de bits por campo; checar um
//! minuto vira cinco testes de bit, e achar a próxima execução não precisa de
//! reparsear a cada iteração.

use chrono::{DateTime, Datelike, Duration, Local, TimeZone, Timelike};
use serde::Serialize;

use crate::{Error, Result};

const MONTHS: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];
const DAYS: [&str; 7] = ["sun", "mon", "tue", "wed", "thu", "fri", "sat"];

#[derive(Clone, Copy)]
struct FieldSpec {
    min: u32,
    max: u32,
    names: &'static [&'static str],
    /// Valor do primeiro nome (jan = 1, sun = 0).
    name_base: u32,
}

const MINUTE: FieldSpec = FieldSpec { min: 0, max: 59, names: &[], name_base: 0 };
const HOUR: FieldSpec = FieldSpec { min: 0, max: 23, names: &[], name_base: 0 };
const DOM: FieldSpec = FieldSpec { min: 1, max: 31, names: &[], name_base: 0 };
const MONTH: FieldSpec = FieldSpec { min: 1, max: 12, names: &MONTHS, name_base: 1 };
// 0 e 7 são domingo; o 7 é dobrado para 0 depois do parse.
const DOW: FieldSpec = FieldSpec { min: 0, max: 7, names: &DAYS, name_base: 0 };

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CronSchedule {
    source: String,
    minutes: u64,
    hours: u64,
    dom: u64,
    months: u64,
    dow: u64,
    dom_any: bool,
    dow_any: bool,
}

impl CronSchedule {
    pub fn parse(expression: &str) -> Result<Self> {
        let parts: Vec<&str> = expression.split_whitespace().collect();
        if parts.len() != 5 {
            return Err(Error::InvalidCron(format!("esperados 5 campos, vieram {}", parts.len())));
        }
        let mut dow = parse_field(parts[4], DOW)?;
        if dow & (1 << 7) != 0 {
            dow = (dow & !(1 << 7)) | 1;
        }
        Ok(Self {
            source: parts.join(" "),
            minutes: parse_field(parts[0], MINUTE)?,
            hours: parse_field(parts[1], HOUR)?,
            dom: parse_field(parts[2], DOM)?,
            months: parse_field(parts[3], MONTH)?,
            dow,
            dom_any: parts[2] == "*",
            dow_any: parts[4] == "*",
        })
    }

    pub fn is_valid(expression: &str) -> bool {
        Self::parse(expression).is_ok()
    }

    pub fn source(&self) -> &str {
        &self.source
    }

    /// O minuto de `t` casa com a expressão? Segundos são ignorados.
    pub fn matches<Tz: TimeZone>(&self, t: &DateTime<Tz>) -> bool {
        let bit = |set: u64, v: u32| set & (1u64 << v) != 0;
        if !bit(self.minutes, t.minute()) || !bit(self.hours, t.hour()) || !bit(self.months, t.month()) {
            return false;
        }
        let dom_ok = bit(self.dom, t.day());
        let dow_ok = bit(self.dow, t.weekday().num_days_from_sunday());
        match (self.dom_any, self.dow_any) {
            (true, true) => true,
            (true, false) => dow_ok,
            (false, true) => dom_ok,
            // Regra do cron clássico: os dois restritos combinam com OU.
            (false, false) => dom_ok || dow_ok,
        }
    }

    /// Próximo minuto estritamente depois de `after` que casa. Procura até
    /// 5 anos à frente (cobre `29 2` em ano bissexto); `None` se não houver.
    pub fn next_after(&self, after: DateTime<Local>) -> Option<DateTime<Local>> {
        let mut t = after.with_second(0)?.with_nanosecond(0)? + Duration::minutes(1);
        let limit = after + Duration::days(366 * 5);
        while t <= limit {
            if self.months & (1u64 << t.month()) == 0 {
                // Pula direto para o dia 1 do próximo mês, 00:00.
                let (y, m) = if t.month() == 12 { (t.year() + 1, 1) } else { (t.year(), t.month() + 1) };
                t = Local.with_ymd_and_hms(y, m, 1, 0, 0, 0).earliest()?;
                continue;
            }
            if !self.day_matches(&t) {
                t = (t + Duration::days(1)).with_hour(0)?.with_minute(0)?;
                continue;
            }
            if self.hours & (1u64 << t.hour()) == 0 {
                t = (t + Duration::hours(1)).with_minute(0)?;
                continue;
            }
            if self.matches(&t) {
                return Some(t);
            }
            t += Duration::minutes(1);
        }
        None
    }

    pub fn next_n(&self, after: DateTime<Local>, n: usize) -> Vec<DateTime<Local>> {
        let mut out = Vec::with_capacity(n);
        let mut cursor = after;
        while out.len() < n {
            match self.next_after(cursor) {
                Some(t) => {
                    out.push(t);
                    cursor = t;
                }
                None => break,
            }
        }
        out
    }

    fn day_matches<Tz: TimeZone>(&self, t: &DateTime<Tz>) -> bool {
        let dom_ok = self.dom & (1u64 << t.day()) != 0;
        let dow_ok = self.dow & (1u64 << t.weekday().num_days_from_sunday()) != 0;
        match (self.dom_any, self.dow_any) {
            (true, true) => true,
            (true, false) => dow_ok,
            (false, true) => dom_ok,
            (false, false) => dom_ok || dow_ok,
        }
    }

    /// Descrição estruturada; o texto final é montado pela UI via i18n.
    pub fn describe(&self) -> CronDescription {
        let p: Vec<&str> = self.source.split(' ').collect();
        let (min, hour, dom, month, dow) = (p[0], p[1], p[2], p[3], p[4]);
        let rest_any = dom == "*" && month == "*" && dow == "*";
        if let Some(n) = min.strip_prefix("*/").and_then(|s| s.parse().ok()) {
            if hour == "*" && rest_any {
                return CronDescription::EveryNMinutes { n };
            }
        }
        if min == "*" && hour == "*" && rest_any {
            return CronDescription::EveryMinute;
        }
        if let (Ok(m), Some(n)) = (min.parse::<u32>(), hour.strip_prefix("*/").and_then(|s| s.parse().ok())) {
            if rest_any {
                return CronDescription::EveryNHours { n, minute: m };
            }
        }
        if let (Ok(m), Ok(h)) = (min.parse::<u32>(), hour.parse::<u32>()) {
            if rest_any {
                return CronDescription::DailyAt { hour: h, minute: m };
            }
            if dom == "*" && month == "*" {
                let days = (0..7).filter(|d| self.dow & (1 << d) != 0).collect();
                return CronDescription::WeeklyAt { hour: h, minute: m, days };
            }
            if month == "*" && dow == "*" {
                if let Ok(d) = dom.parse() {
                    return CronDescription::MonthlyAt { hour: h, minute: m, day: d };
                }
            }
        }
        CronDescription::Custom { expression: self.source.clone() }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum CronDescription {
    EveryMinute,
    EveryNMinutes { n: u32 },
    EveryNHours { n: u32, minute: u32 },
    DailyAt { hour: u32, minute: u32 },
    /// `days`: 0 = domingo.
    WeeklyAt { hour: u32, minute: u32, days: Vec<u32> },
    MonthlyAt { hour: u32, minute: u32, day: u32 },
    Custom { expression: String },
}

fn parse_field(field: &str, spec: FieldSpec) -> Result<u64> {
    let mut set = 0u64;
    for item in field.split(',') {
        if item.is_empty() {
            return Err(Error::InvalidCron(format!("item vazio em '{field}'")));
        }
        let (range, step) = match item.split_once('/') {
            Some((r, s)) => {
                let step: u32 = s.parse().map_err(|_| Error::InvalidCron(format!("passo inválido '{s}'")))?;
                if step == 0 {
                    return Err(Error::InvalidCron("passo 0".into()));
                }
                (r, step)
            }
            None => (item, 1),
        };
        let (start, end) = if range == "*" {
            (spec.min, spec.max)
        } else if let Some((a, b)) = range.split_once('-') {
            let (a, b) = (value(a, spec)?, value(b, spec)?);
            if a > b {
                return Err(Error::InvalidCron(format!("intervalo invertido '{range}'")));
            }
            (a, b)
        } else {
            let v = value(range, spec)?;
            // `5/10` = de 5 até o fim, de 10 em 10 (o JS ignorava o 5).
            (v, if item.contains('/') { spec.max } else { v })
        };
        let mut v = start;
        while v <= end {
            set |= 1u64 << v;
            v += step;
        }
    }
    Ok(set)
}

fn value(token: &str, spec: FieldSpec) -> Result<u32> {
    let lower = token.to_ascii_lowercase();
    if let Some(i) = spec.names.iter().position(|n| *n == lower) {
        return Ok(i as u32 + spec.name_base);
    }
    let v: u32 = token.parse().map_err(|_| Error::InvalidCron(format!("valor inválido '{token}'")))?;
    if v < spec.min || v > spec.max {
        return Err(Error::InvalidCron(format!("'{v}' fora de {}..{}", spec.min, spec.max)));
    }
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> DateTime<Local> {
        Local.with_ymd_and_hms(y, mo, d, h, mi, 0).unwrap()
    }

    #[test]
    fn valida_o_basico() {
        for ok in ["* * * * *", "*/5 * * * *", "0 9 * * 1-5", "30 2 1 jan,jul *", "0 0 * * sun", "0 0 * * 7", "5/10 * * * *", "0-30/15 * * * *"] {
            assert!(CronSchedule::is_valid(ok), "{ok}");
        }
        for bad in ["", "* * * *", "60 * * * *", "* 24 * * *", "* * 0 * *", "*/0 * * * *", "5-1 * * * *", "1,,2 * * * *", "x * * * *"] {
            assert!(!CronSchedule::is_valid(bad), "{bad}");
        }
    }

    #[test]
    fn passo_com_base_respeita_a_base() {
        // Bug do cronParser.js: `5/10` virava `*/10`.
        let c = CronSchedule::parse("5/10 * * * *").unwrap();
        assert!(c.matches(&at(2026, 1, 1, 0, 5)));
        assert!(c.matches(&at(2026, 1, 1, 0, 55)));
        assert!(!c.matches(&at(2026, 1, 1, 0, 10)));
    }

    #[test]
    fn dia_do_mes_e_da_semana_combinam_com_ou() {
        // 2026-12-07 é segunda, 2026-12-01 é terça.
        let c = CronSchedule::parse("0 0 1 * 1").unwrap();
        assert!(c.matches(&at(2026, 12, 1, 0, 0)));
        assert!(c.matches(&at(2026, 12, 7, 0, 0)));
        assert!(!c.matches(&at(2026, 12, 8, 0, 0)));
    }

    #[test]
    fn domingo_e_0_ou_7() {
        let c = CronSchedule::parse("0 0 * * 7").unwrap();
        assert!(c.matches(&at(2026, 12, 6, 0, 0))); // domingo
    }

    #[test]
    fn proxima_execucao() {
        let c = CronSchedule::parse("30 9 * * 1-5").unwrap();
        // sexta 2026-12-11 10:00 -> segunda 14 09:30
        assert_eq!(c.next_after(at(2026, 12, 11, 10, 0)), Some(at(2026, 12, 14, 9, 30)));
        let c = CronSchedule::parse("0 0 29 2 *").unwrap();
        assert_eq!(c.next_after(at(2026, 3, 1, 0, 0)), Some(at(2028, 2, 29, 0, 0)));
        assert_eq!(CronSchedule::parse("*/15 * * * *").unwrap().next_n(at(2026, 1, 1, 0, 0), 3).len(), 3);
    }

    #[test]
    fn descreve() {
        assert_eq!(CronSchedule::parse("*/5 * * * *").unwrap().describe(), CronDescription::EveryNMinutes { n: 5 });
        assert_eq!(CronSchedule::parse("0 3 * * *").unwrap().describe(), CronDescription::DailyAt { hour: 3, minute: 0 });
        assert_eq!(
            CronSchedule::parse("15 8 * * mon-fri").unwrap().describe(),
            CronDescription::WeeklyAt { hour: 8, minute: 15, days: vec![1, 2, 3, 4, 5] }
        );
    }
}
