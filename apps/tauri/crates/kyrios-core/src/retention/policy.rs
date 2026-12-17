//! Política de retenção e sua compilação.
//!
//! Dois tipos de regra, e a diferença é o ponto: regras de **exclusão**
//! (idade, quantidade, espaço) dizem o que é descartável; regras de
//! **guarda** (semanal, quinzenal, mensal) protegem uma cópia por período, e
//! uma cópia protegida sobrevive a qualquer regra de exclusão. No Electron as
//! duas já competiram, e "idade 180 dias + mensal 24 meses" apagou o
//! histórico inteiro.

use regex::Regex;
use serde::{Deserialize, Serialize};

use super::dates::{compile_pattern, PatternError};

pub const DEFAULT_EXTENSIONS: [&str; 2] = [".7z", ".zip"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum DateSource {
    Names,
    /// Data de modificação: o relógio que a retenção sempre usou.
    #[default]
    Metadata,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Policy {
    pub enabled: bool,
    pub date_source: DateSource,
    pub date_pattern: String,
    /// `None` = padrão (`.7z`, `.zip`); lista vazia = todos os formatos.
    pub extensions: Option<Vec<String>>,
    pub by_age: bool,
    pub keep_days: u32,
    pub by_count: bool,
    pub keep_count: u32,
    pub by_size: bool,
    pub free_gb: f64,
    pub by_weekly: bool,
    pub weekly_keep_weeks: u32,
    pub by_biweekly: bool,
    pub biweekly_keep_periods: u32,
    pub by_monthly: bool,
    pub monthly_keep_months: u32,
    pub min_keep: u32,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            enabled: false,
            date_source: DateSource::Metadata,
            date_pattern: String::new(),
            extensions: None,
            by_age: false,
            keep_days: 30,
            by_count: false,
            keep_count: 10,
            by_size: false,
            free_gb: 0.0,
            by_weekly: false,
            weekly_keep_weeks: 8,
            by_biweekly: false,
            biweekly_keep_periods: 12,
            by_monthly: false,
            monthly_keep_months: 12,
            min_keep: 3,
        }
    }
}

/// Lista de formatos normalizada (`.zip` minúsculo, sem repetição). `*`,
/// `all` ou `todos` = todos os formatos.
pub fn normalize_extensions(list: Option<&[String]>) -> Vec<String> {
    let Some(list) = list else {
        return DEFAULT_EXTENSIONS.iter().map(|s| s.to_string()).collect();
    };
    let mut out: Vec<String> = Vec::new();
    for item in list.iter().flat_map(|s| s.split([',', ' ', ';', '|', '\t', '\n'])) {
        let mut ext = item.trim().to_lowercase();
        if ext.is_empty() {
            continue;
        }
        if matches!(ext.as_str(), "*" | "all" | "todos") {
            return vec![];
        }
        if !ext.starts_with('.') {
            ext.insert(0, '.');
        }
        if !out.contains(&ext) {
            out.push(ext);
        }
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Period {
    Weekly,
    Biweekly,
    Monthly,
}

impl Period {
    pub fn as_str(self) -> &'static str {
        match self {
            Period::Weekly => "weekly",
            Period::Biweekly => "biweekly",
            Period::Monthly => "monthly",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Rule {
    Age { days: u32 },
    Count { keep: u32 },
    Size { free_bytes: f64 },
    Keep { period: Period, periods: u32 },
}

impl Rule {
    pub fn is_delete(&self) -> bool {
        !matches!(self, Rule::Keep { .. })
    }
}

#[derive(Debug, Clone)]
pub struct Compiled {
    pub rules: Vec<Rule>,
    pub min_keep: usize,
    pub date_source: DateSource,
    pub extensions: Vec<String>,
    pub pattern: Option<Regex>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PolicyError {
    Pattern(PatternError),
    /// Ativa e sem nenhum critério: recusada para um erro de digitação nunca
    /// esvaziar uma pasta.
    NoCriteria,
    Field(&'static str),
}

impl PolicyError {
    /// Chave de i18n.
    pub fn code(&self) -> String {
        match self {
            PolicyError::Pattern(p) => format!("retention.pattern.{}", p.code()),
            PolicyError::NoCriteria => "retention.noCriteria".into(),
            PolicyError::Field(f) => format!("retention.field|{f}"),
        }
    }
}

pub fn compile(p: &Policy) -> Result<Compiled, PolicyError> {
    for (name, v) in [("keepDays", p.keep_days), ("keepCount", p.keep_count), ("weeklyKeepWeeks", p.weekly_keep_weeks), ("biweeklyKeepPeriods", p.biweekly_keep_periods), ("monthlyKeepMonths", p.monthly_keep_months)] {
        if v < 1 {
            return Err(PolicyError::Field(name));
        }
    }
    if !p.free_gb.is_finite() || p.free_gb < 0.0 {
        return Err(PolicyError::Field("freeGb"));
    }
    // Validado sempre (um padrão quebrado não pode esperar o dia em que a
    // fonte vira "nomes"), mas só usado quando a data vem do nome.
    let pattern = compile_pattern(&p.date_pattern).map_err(PolicyError::Pattern)?;
    let base = Compiled {
        rules: vec![],
        min_keep: 0,
        date_source: p.date_source,
        extensions: normalize_extensions(p.extensions.as_deref()),
        pattern: if p.date_source == DateSource::Names { pattern } else { None },
    };
    if !p.enabled {
        return Ok(base);
    }
    let mut rules = Vec::new();
    if p.by_age {
        rules.push(Rule::Age { days: p.keep_days });
    }
    if p.by_count {
        rules.push(Rule::Count { keep: p.keep_count });
    }
    if p.by_size && p.free_gb > 0.0 {
        rules.push(Rule::Size { free_bytes: p.free_gb * 1024.0 * 1024.0 * 1024.0 });
    }
    for (on, period, n) in [(p.by_weekly, Period::Weekly, p.weekly_keep_weeks), (p.by_biweekly, Period::Biweekly, p.biweekly_keep_periods), (p.by_monthly, Period::Monthly, p.monthly_keep_months)] {
        if on {
            rules.push(Rule::Keep { period, periods: n });
        }
    }
    if rules.is_empty() {
        return Err(PolicyError::NoCriteria);
    }
    Ok(Compiled { rules, min_keep: p.min_keep as usize, ..base })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extensoes() {
        assert_eq!(normalize_extensions(None), vec![".7z", ".zip"]);
        assert_eq!(normalize_extensions(Some(&["ZIP, 7z;.bak".into(), "zip".into()])), vec![".zip", ".7z", ".bak"]);
        assert!(normalize_extensions(Some(&["*".into()])).is_empty());
        assert!(normalize_extensions(Some(&[])).is_empty(), "lista esvaziada = todos os formatos");
    }

    #[test]
    fn compilacao() {
        assert!(compile(&Policy::default()).unwrap().rules.is_empty(), "desligada não tem regra");
        assert_eq!(compile(&Policy { enabled: true, ..Default::default() }).unwrap_err(), PolicyError::NoCriteria);
        let c = compile(&Policy { enabled: true, by_age: true, by_monthly: true, monthly_keep_months: 24, min_keep: 0, ..Default::default() }).unwrap();
        assert_eq!(c.rules, vec![Rule::Age { days: 30 }, Rule::Keep { period: Period::Monthly, periods: 24 }]);
        assert_eq!(compile(&Policy { enabled: true, by_age: true, keep_days: 0, ..Default::default() }).unwrap_err(), PolicyError::Field("keepDays"));
        let bad = Policy { enabled: true, by_age: true, date_pattern: "(".into(), ..Default::default() };
        assert_eq!(compile(&bad).unwrap_err().code(), "retention.pattern.invalid");
        // Padrão válido só é aplicado com data vinda do nome.
        let p = Policy { enabled: true, by_age: true, date_pattern: r"(\d{4})(\d\d)(\d\d)".into(), ..Default::default() };
        assert!(compile(&p).unwrap().pattern.is_none());
        assert!(compile(&Policy { date_source: DateSource::Names, ..p }).unwrap().pattern.is_some());
    }

    #[test]
    fn json_do_electron_em_camelcase_com_padroes() {
        let p: Policy = serde_json::from_str(r#"{"enabled":true,"byAge":true}"#).unwrap();
        assert_eq!((p.keep_days, p.min_keep, p.extensions.clone()), (30, 3, None));
    }
}
