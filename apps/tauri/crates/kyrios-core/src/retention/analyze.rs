//! Olha uma pasta e propõe uma política: nomes com data são conteúdo
//! datado, e o espaçamento entre as datas sugere a janela. A tela usa isso
//! para preencher o formulário — o usuário confirma em vez de configurar do zero.

use serde::Serialize;

use super::dates::{iso, parse_date_from_name, DAY_MS};
use super::plan::{group_files, FileEntry};
use super::policy::Policy;
use regex::Regex;

const EVIDENCE: usize = 50;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Evidence {
    pub rel: String,
    /// fileName, folderName ou metadata.
    pub source: &'static str,
    pub date: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderAnalysis {
    pub rel: String,
    pub is_root: bool,
    pub total_files: usize,
    pub total_bytes: u64,
    pub with_dates: usize,
    pub date_ish: f64,
    /// datedFolders, datedFiles, mixed, flat.
    pub pattern: &'static str,
    pub median_gap_days: Option<i64>,
    pub understood: Vec<Evidence>,
    pub ignored: Vec<String>,
    pub truncated: bool,
    pub suggested: Policy,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Analysis {
    pub total_files: usize,
    pub total_bytes: u64,
    pub folders: Vec<FolderAnalysis>,
    pub suggested: Policy,
}

/// Leitura das datas igual à da execução. `use_names` + `use_metadata` =
/// modo nomes (o mtime cobre quem não tem data, como na execução); só
/// `use_metadata` = modo metadata. Prévia que lê datas de um jeito e execução
/// de outro é prévia que mente.
pub struct Opts<'a> {
    pub use_names: bool,
    pub use_metadata: bool,
    pub pattern: Option<&'a Regex>,
}

fn describe(rel: &str, files: &[FileEntry], o: &Opts, now: i64) -> FolderAnalysis {
    let mut dates = Vec::new();
    let (mut with_dates, mut in_folders) = (0usize, 0usize);
    let (mut understood, mut ignored) = (Vec::new(), Vec::new());
    for f in files {
        let mut found = None;
        if o.use_names {
            let parts: Vec<&str> = f.rel.split('/').collect();
            found = parts.iter().enumerate().find_map(|(i, p)| parse_date_from_name(p, o.pattern, now).map(|d| (d, i < parts.len() - 1)));
        }
        let (date, source) = match (found, o.use_metadata && f.mtime_ms != 0) {
            (Some((d, true)), _) => (d, "folderName"),
            (Some((d, false)), _) => (d, "fileName"),
            (None, true) => (f.mtime_ms, "metadata"),
            (None, false) => {
                if ignored.len() < EVIDENCE {
                    ignored.push(f.rel.clone());
                }
                continue;
            }
        };
        with_dates += 1;
        in_folders += usize::from(source == "folderName");
        dates.push(date);
        if understood.len() < EVIDENCE {
            understood.push(Evidence { rel: f.rel.clone(), source, date: iso(date) });
        }
    }
    // Mediana do intervalo entre datas distintas: pasta diária ~1, mensal ~30.
    dates.sort_unstable();
    dates.dedup();
    let mut gaps: Vec<i64> = dates.windows(2).map(|w| w[1] - w[0]).collect();
    gaps.sort_unstable();
    let median_gap_days = gaps.get(gaps.len() / 2).map(|g| (*g as f64 / DAY_MS as f64).round() as i64);
    let date_ish = if files.is_empty() { 0.0 } else { with_dates as f64 / files.len() as f64 };
    let pattern = if date_ish >= 0.6 {
        if in_folders * 2 > with_dates { "datedFolders" } else { "datedFiles" }
    } else if date_ish > 0.1 {
        "mixed"
    } else {
        "flat"
    };
    FolderAnalysis {
        rel: rel.into(),
        is_root: rel.is_empty(),
        total_files: files.len(),
        total_bytes: files.iter().map(|f| f.size).sum(),
        with_dates,
        date_ish: (date_ish * 100.0).round() / 100.0,
        pattern,
        median_gap_days,
        truncated: understood.len() < with_dates || ignored.len() < files.len() - with_dates,
        understood,
        ignored,
        suggested: suggest(date_ish, median_gap_days, files.len()),
    }
}

/// Conservadora de propósito: conteúdo datado ganha idade + quantidade,
/// conteúdo sem data só um teto de espaço, e nada sem margem de segurança.
pub fn suggest(date_ish: f64, gap: Option<i64>, total: usize) -> Policy {
    let mut s = Policy::default();
    if total == 0 {
        return s;
    }
    s.enabled = true;
    if date_ish >= 0.6 {
        s.by_age = true;
        if let Some(g) = gap.filter(|g| *g > 0) {
            // ~4 rotações mais um fim de semana de folga.
            s.keep_days = (g * 4 + 2).max(7) as u32;
        }
        s.by_count = true;
        let g = gap.filter(|g| *g > 0).unwrap_or(1) as f64;
        s.keep_count = ((s.keep_days as f64 / g) * 1.5).round().max(5.0) as u32;
    } else {
        s.by_size = true;
        s.free_gb = 10.0;
    }
    s
}

/// A menos destrutiva que satisfaz cada subpasta.
fn merge(list: &[Policy]) -> Policy {
    match list {
        [] => Policy::default(),
        [one] => one.clone(),
        _ => {
            let mut out = Policy { min_keep: 0, ..Policy::default() };
            let (mut days, mut count, mut gb) = (0u32, 0u32, 0f64);
            for s in list {
                out.enabled |= s.enabled;
                if s.by_age { out.by_age = true; days = days.max(s.keep_days); }
                if s.by_count { out.by_count = true; count = count.max(s.keep_count); }
                if s.by_size { out.by_size = true; gb = gb.max(s.free_gb); }
                out.by_monthly |= s.by_monthly;
                out.min_keep = out.min_keep.max(s.min_keep);
            }
            if out.by_age { out.keep_days = days; }
            if out.by_count { out.keep_count = count; }
            out.free_gb = gb;
            out
        }
    }
}

pub fn analyze(files: &[FileEntry], o: &Opts, now: i64) -> Analysis {
    let folders: Vec<FolderAnalysis> = group_files(files, o.pattern, now).iter().map(|g| describe(&g.rel, &g.files, o, now)).collect();
    Analysis {
        total_files: files.len(),
        total_bytes: files.iter().map(|f| f.size).sum(),
        suggested: merge(&folders.iter().map(|f| f.suggested.clone()).collect::<Vec<_>>()),
        folders,
    }
}
