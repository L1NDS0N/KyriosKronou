//! Datas em nomes de arquivo e pasta. Porta de `sync/retention.js`, com os
//! mesmos padrões e a mesma ordem (a ordem é parte do comportamento).

use std::sync::LazyLock;

use chrono::{DateTime, Datelike, NaiveDate, Utc};
use regex::{Regex, RegexBuilder};
use serde::Serialize;

pub const DAY_MS: i64 = 86_400_000;

#[derive(Clone, Copy)]
enum Order {
    Ymd,
    Dmy,
}

/// Do mais específico para o menos. A guarda `(?:[^0-9]|$)` impede que
/// "20260922" case dentro de "202511182152": depois de oito dígitos ainda vem
/// dígito, então só o padrão com hora vence. Barras são lidas como DD/MM
/// (03/04/2026 = 3 de abril), como os hifens; servidor com data americana
/// precisa de padrão próprio — adivinhar errado apagaria os backups errados.
/// `[0-9]` e não `\d`: no `regex` do Rust `\d` é Unicode e aceitaria dígitos
/// de outras escritas.
static PATTERNS: LazyLock<Vec<(Regex, Order)>> = LazyLock::new(|| {
    use Order::*;
    let b = r"(?:^|[^0-9])";
    let e = r"(?:[^0-9]|$)";
    [
        (format!(r"{b}([0-9]{{4}})([0-9]{{2}})([0-9]{{2}})[0-9]{{2}}[0-9]{{2}}[0-9]{{2}}{e}"), Ymd), // 20251118215230
        (format!(r"{b}([0-9]{{4}})([0-9]{{2}})([0-9]{{2}})[0-9]{{2}}[0-9]{{2}}{e}"), Ymd),          // 202511182152
        (format!(r"{b}([0-9]{{4}})([0-9]{{2}})([0-9]{{2}}){e}"), Ymd),                              // 20260922
        (format!(r"{b}([0-9]{{4}})[-_. ]([0-9]{{2}})[-_. ]([0-9]{{2}})[-_. :]+[0-9]{{2}}[-_.:][0-9]{{2}}{e}"), Ymd), // 2026-09-22-21-52
        (format!(r"{b}([0-9]{{2}})[-_.]([0-9]{{2}})[-_.]([0-9]{{4}})[-_. :]+[0-9]{{2}}[-_.:][0-9]{{2}}{e}"), Dmy),   // 22-09-2026-21-52
        (format!(r"{b}([0-9]{{4}})-([0-9]{{2}})-([0-9]{{2}}){e}"), Ymd),   // 2026-09-22
        (format!(r"{b}([0-9]{{2}})-([0-9]{{2}})-([0-9]{{4}}){e}"), Dmy),   // 22-09-2026
        (format!(r"{b}([0-9]{{2}})\.([0-9]{{2}})\.([0-9]{{4}}){e}"), Dmy), // 22.09.2026
        (format!(r"{b}([0-9]{{2}})_([0-9]{{2}})_([0-9]{{4}}){e}"), Dmy),   // 22_09_2026
        (format!(r"{b}([0-9]{{2}})/([0-9]{{2}})/([0-9]{{4}}){e}"), Dmy),   // 22/09/2026
    ]
    .into_iter()
    .map(|(re, o)| (Regex::new(&re).expect("padrão embutido"), o))
    .collect()
});

/// Por que um padrão do usuário foi recusado. O código vira chave de i18n.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum PatternError {
    TooLong,
    Invalid,
    NoCapture,
}

impl PatternError {
    pub fn code(self) -> &'static str {
        match self {
            PatternError::TooLong => "tooLong",
            PatternError::Invalid => "invalid",
            PatternError::NoCapture => "noCapture",
        }
    }
}

const Y: [&str; 3] = ["year", "y", "ano"];
const M: [&str; 3] = ["month", "m", "mes"];
const D: [&str; 3] = ["day", "d", "dia"];

/// Padrão de data escrito pelo usuário. Vazio = só os embutidos.
///
/// O Electron tinha quatro heurísticas contra regex que trava (`(.+)+`,
/// lookaround...), porque o motor do JS faz backtracking. O `regex` do Rust é
/// de tempo linear e não aceita lookaround nem retrovisor (vira `Invalid`),
/// então o travamento não existe aqui; fica só um teto de tamanho.
pub fn compile_pattern(text: &str) -> Result<Option<Regex>, PatternError> {
    let t = text.trim();
    if t.is_empty() {
        return Ok(None);
    }
    if t.chars().count() > 200 {
        return Err(PatternError::TooLong);
    }
    let re = RegexBuilder::new(t).size_limit(1 << 20).build().map_err(|_| PatternError::Invalid)?;
    let names: Vec<&str> = re.capture_names().flatten().collect();
    let named = [Y, M, D].iter().all(|set| set.iter().any(|n| names.contains(n)));
    // Sem ano, mês e dia não há data a extrair; aceitar faria a pessoa achar
    // que o padrão funciona enquanto tudo cai no mtime.
    if !named && re.captures_len() < 4 {
        return Err(PatternError::NoCapture);
    }
    Ok(Some(re))
}

/// Data só vale se o calendário concordar (30/02 não), não for anterior a
/// 1970 nem posterior a amanhã (20260922 pode ser número de versão).
pub fn plausible(y: i32, m: u32, d: u32, now_ms: i64) -> Option<i64> {
    let date = NaiveDate::from_ymd_opt(y, m, d)?;
    let ms = date.and_hms_opt(0, 0, 0)?.and_utc().timestamp_millis();
    (y >= 1970 && ms <= now_ms + DAY_MS).then_some(ms)
}

fn from_custom(re: &Regex, name: &str, now_ms: i64) -> Option<i64> {
    let c = re.captures(name)?;
    let pick = |set: [&str; 3], pos: usize| set.iter().find_map(|n| c.name(n)).or_else(|| c.get(pos)).map(|m| m.as_str());
    let (y, m, d) = (pick(Y, 1)?, pick(M, 2)?, pick(D, 3)?);
    plausible(y.parse().ok()?, m.parse().ok()?, d.parse().ok()?, now_ms)
}

/// Primeira data plausível do nome (ms UTC, meia-noite), ou `None`. O padrão
/// do usuário é tentado antes dos embutidos.
pub fn parse_date_from_name(name: &str, custom: Option<&Regex>, now_ms: i64) -> Option<i64> {
    if let Some(ms) = custom.and_then(|re| from_custom(re, name, now_ms)) {
        return Some(ms);
    }
    PATTERNS.iter().find_map(|(re, order)| {
        let c = re.captures(name)?;
        let n = |i: usize| c.get(i).and_then(|m| m.as_str().parse::<u32>().ok());
        let (y, m, d) = match order {
            Order::Ymd => (n(1)?, n(2)?, n(3)?),
            Order::Dmy => (n(3)?, n(2)?, n(1)?),
        };
        plausible(y as i32, m, d, now_ms)
    })
}

/// Dia de calendário em UTC, sempre. Misturar UTC (data do nome) com hora
/// local ("hoje") fez as regras de idade agirem do lado errado da meia-noite
/// em fuso atrás de UTC — bug real do Electron.
#[derive(Debug, Clone, Copy)]
pub struct Day {
    pub y: i32,
    /// Mês 0..11, como no JS: os rótulos e baldes foram escritos assim.
    pub m: u32,
    pub d: u32,
    pub num: i64,
}

pub fn calendar_day(ms: i64) -> Day {
    let t = DateTime::<Utc>::from_timestamp_millis(ms).unwrap_or_default();
    Day { y: t.year(), m: t.month0(), d: t.day(), num: ms.div_euclid(DAY_MS) }
}

pub fn iso(ms: i64) -> String {
    DateTime::<Utc>::from_timestamp_millis(ms).unwrap_or_default().format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_789_473_600_000; // 2026-09-15 12:00 UTC

    fn ymd(name: &str) -> Option<String> {
        parse_date_from_name(name, None, NOW).map(|ms| iso(ms)[..10].to_string())
    }

    #[test]
    fn padroes_embutidos() {
        assert_eq!(ymd("ERP_20251118215230.sql.zip").as_deref(), Some("2025-11-18"));
        assert_eq!(ymd("erp-202511182152.7z").as_deref(), Some("2025-11-18"));
        assert_eq!(ymd("backup-20260101.zip").as_deref(), Some("2026-01-01"));
        assert_eq!(ymd("db_2026_09_02_21_52.zip").as_deref(), Some("2026-09-02"));
        assert_eq!(ymd("db 2026.09.02 21.52.zip").as_deref(), Some("2026-09-02"));
        assert_eq!(ymd("log_02-09-2026-21-52.zip").as_deref(), Some("2026-09-02"));
        assert_eq!(ymd("2026-09-02").as_deref(), Some("2026-09-02"));
        assert_eq!(ymd("02.09.2026.zip").as_deref(), Some("2026-09-02"));
        assert_eq!(ymd("02_09_2026.zip").as_deref(), Some("2026-09-02"));
        assert_eq!(ymd("03/04/2026").as_deref(), Some("2026-04-03"), "barra é DD/MM");
    }

    #[test]
    fn recusa_o_que_nao_e_data() {
        assert_eq!(ymd("backup-20260230.zip"), None, "30 de fevereiro");
        assert_eq!(ymd("app-20991231.zip"), None, "futuro = número de versão");
        assert_eq!(ymd("v19691231.zip"), None);
        assert_eq!(ymd("build-123456789.zip"), None);
        assert_eq!(ymd("relatorio.zip"), None);
    }

    #[test]
    fn padrao_do_usuario() {
        let re = compile_pattern(r"(?<dia>\d\d)(?<mes>\d\d)(?<ano>\d{4})").unwrap().unwrap();
        assert_eq!(parse_date_from_name("bk02092026.zip", Some(&re), NOW).map(|m| iso(m)[..10].to_string()).as_deref(), Some("2026-09-02"));
        // Posicional: ano, mês, dia.
        let re = compile_pattern(r"x(\d{4})(\d\d)(\d\d)").unwrap().unwrap();
        assert!(parse_date_from_name("x20260902", Some(&re), NOW).is_some());
        // Tem precedência: sem ele, 20260902 seria lido pelo embutido.
        let re = compile_pattern(r"(\d{4})(\d\d)(\d\d)$").unwrap().unwrap();
        assert_eq!(parse_date_from_name("20260101-20260902", Some(&re), NOW).map(|m| iso(m)[..10].to_string()).as_deref(), Some("2026-09-02"));

        assert!(matches!(compile_pattern("   "), Ok(None)));
        assert_eq!(compile_pattern("(").unwrap_err(), PatternError::Invalid);
        assert_eq!(compile_pattern(r"(?=\d)(\d)(\d)(\d)").unwrap_err(), PatternError::Invalid, "lookaround não existe no regex do Rust");
        assert_eq!(compile_pattern(r"(\d{4})-(\d\d)").unwrap_err(), PatternError::NoCapture);
        assert_eq!(compile_pattern(&"a".repeat(201)).unwrap_err(), PatternError::TooLong);
        // O clássico de ReDoS compila e roda em tempo linear.
        let re = compile_pattern(r"((a+)+)(b)(c)").unwrap().unwrap();
        assert!(parse_date_from_name(&"a".repeat(5000), Some(&re), NOW).is_none());
    }
}
