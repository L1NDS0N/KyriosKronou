//! Decide o que apagar. Puro: o relógio entra por `now_ms`, então todo o
//! comportamento é testável com datas fixas.
//!
//! A pasta é dividida em arquivos-"acervo" (ver `group_files`) e as regras de
//! idade, quantidade e período valem DENTRO de cada um: uma subpasta diária
//! nunca é julgada pela rotação da vizinha mensal (bug real do Electron). A
//! regra de espaço é global: é o orçamento da pasta inteira.
//!
//! Ordem de decisão por snapshot:
//!   1. protegido (MinKeep ou escolhido por regra de guarda) → fica, sempre;
//!   2. condenado por regra de exclusão → apagado;
//!   3. só regras de guarda, nenhuma de exclusão: a política significa
//!      "manter SÓ as cópias periódicas", e o resto é apagado.

use std::collections::{HashMap, HashSet};

use regex::Regex;
use serde::Serialize;

use super::dates::{calendar_day, iso, parse_date_from_name, Day, DAY_MS};
use super::policy::{Compiled, DateSource, Period, Rule};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileEntry {
    /// Relativo à pasta da política, com `/`.
    pub rel: String,
    pub size: u64,
    pub mtime_ms: i64,
}

/// Extensão minúscula do último componente; "" sem extensão.
pub fn extension_of(rel: &str) -> String {
    let base = rel.rsplit('/').next().unwrap_or("");
    match base.rfind('.') {
        Some(i) if i > 0 => base[i..].to_lowercase(),
        _ => String::new(),
    }
}

/// Fora do filtro de formatos, o arquivo é invisível para a retenção: um
/// `.sql` ao lado dos `.zip` não é da conta dela.
pub fn filter_by_extension(files: Vec<FileEntry>, exts: &[String]) -> Vec<FileEntry> {
    if exts.is_empty() {
        return files;
    }
    files.into_iter().filter(|f| exts.contains(&extension_of(&f.rel))).collect()
}

pub struct Group {
    pub rel: String,
    pub files: Vec<FileEntry>,
}

/// Uma subpasta é acervo PRÓPRIO quando o nome dela não tem data e um
/// componente abaixo dela tem (`diario/2026-09-20/db.7z`): ela gira sozinha.
/// Subpasta cujo nome É a data (`2026-09-22/dump.sql`) é snapshot da raiz.
/// Raiz primeiro, depois as subpastas em ordem alfabética.
pub fn group_files(files: &[FileEntry], pattern: Option<&Regex>, now: i64) -> Vec<Group> {
    let mut root = Vec::new();
    let mut subs: Vec<Group> = Vec::new();
    for f in files {
        let parts: Vec<&str> = f.rel.split('/').collect();
        let inner = parts.iter().skip(1).any(|p| parse_date_from_name(p, pattern, now).is_some());
        if parts.len() < 2 || parse_date_from_name(parts[0], pattern, now).is_some() || !inner {
            root.push(f.clone());
            continue;
        }
        match subs.iter_mut().find(|g| g.rel == parts[0]) {
            Some(g) => g.files.push(f.clone()),
            None => subs.push(Group { rel: parts[0].into(), files: vec![f.clone()] }),
        }
    }
    subs.sort_by_key(|g| g.rel.to_lowercase());
    let mut out = Vec::new();
    if !root.is_empty() {
        out.push(Group { rel: String::new(), files: root });
    }
    out.extend(subs);
    out
}

struct Unit {
    label: String,
    files: Vec<FileEntry>,
    size: u64,
    newest_mtime: i64,
    /// 0 = sem data.
    time: i64,
    day: Option<Day>,
}

/// Snapshots de um acervo: a subpasta datada ou o próprio arquivo. As regras
/// decidem sobre snapshots inteiros — pasta datada nunca fica pela metade.
fn snapshots(g: &Group, source: DateSource, pattern: Option<&Regex>, now: i64) -> Vec<Unit> {
    let mut units: Vec<Unit> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    for f in &g.files {
        let parts: Vec<&str> = f.rel.split('/').collect();
        // Dentro de um sub-acervo o rótulo é o componente ABAIXO da subpasta.
        let rest = if g.rel.is_empty() { &parts[..] } else { &parts[1..] };
        let (key, label) = if rest.len() > 1 { (rest[0].to_string(), rest[0].to_string()) } else { (format!("\0file:{}", f.rel), f.rel.clone()) };
        let i = *index.entry(key).or_insert_with(|| {
            units.push(Unit { label, files: vec![], size: 0, newest_mtime: 0, time: 0, day: None });
            units.len() - 1
        });
        let u = &mut units[i];
        u.files.push(f.clone());
        u.size += f.size;
        u.newest_mtime = u.newest_mtime.max(f.mtime_ms);
    }
    for u in &mut units {
        // Modo nomes usa a data do nome e cai no mtime quando não há: arquivo
        // sem data não fica imune à retenção.
        let name = if source == DateSource::Names { parse_date_from_name(&u.label, pattern, now) } else { None };
        u.time = name.unwrap_or(u.newest_mtime);
        u.day = (u.time != 0).then(|| calendar_day(u.time));
    }
    // Mais novo primeiro; o mtime desempata snapshots do mesmo dia.
    units.sort_by(|a, b| b.time.cmp(&a.time).then(b.newest_mtime.cmp(&a.newest_mtime)));
    units
}

fn bucket(p: Period, d: &Day) -> i64 {
    match p {
        // Semana começando na segunda; o dia 0 (1970-01-01) foi quinta.
        Period::Weekly => (d.num + 3).div_euclid(7),
        // Quinzena brasileira: 1–15 e 16–fim.
        Period::Biweekly => (d.y as i64 * 12 + d.m as i64) * 2 + i64::from(d.d > 15),
        Period::Monthly => d.y as i64 * 12 + d.m as i64,
    }
}

fn period_label(p: Period, d: &Day) -> String {
    match p {
        Period::Weekly => {
            let thursday = calendar_day((d.num + 3).div_euclid(7) * 7 * DAY_MS);
            let jan1 = chrono::NaiveDate::from_ymd_opt(thursday.y, 1, 1).unwrap().and_hms_opt(0, 0, 0).unwrap().and_utc().timestamp_millis();
            let week = (thursday.num * DAY_MS - jan1).div_euclid(DAY_MS) / 7 + 1;
            format!("{}-W{week:02}", thursday.y)
        }
        Period::Biweekly => format!("{}-{:02}-Q{}", d.y, d.m + 1, if d.d > 15 { 2 } else { 1 }),
        Period::Monthly => format!("{}-{:02}", d.y, d.m + 1),
    }
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Verdict {
    pub rel: String,
    pub folder: String,
    /// age, count, size, notPeriodic (apagado) ou minKeep, weekly, biweekly,
    /// monthly (resgatado de uma regra de exclusão).
    pub reason: String,
    pub detail: String,
    pub date: Option<String>,
    pub size: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderPlan {
    pub rel: String,
    pub is_root: bool,
    pub files: usize,
    pub total_snapshots: usize,
    pub delete: Vec<Verdict>,
    pub kept: Vec<Verdict>,
    pub delete_bytes: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Plan {
    pub delete: Vec<Verdict>,
    /// Só os RESGATADOS: protegidos que uma regra de exclusão queria apagar.
    /// A prévia mostra para o usuário ver as regras de guarda funcionando.
    pub kept: Vec<Verdict>,
    pub folders: Vec<FolderPlan>,
    pub rules: Vec<Rule>,
    pub min_keep: usize,
    pub date_source: DateSource,
    pub extensions: Vec<String>,
    pub total_files: usize,
    pub total_snapshots: usize,
    pub delete_bytes: u64,
}

type Id = (usize, usize);

pub fn plan_deletion(files: Vec<FileEntry>, c: &Compiled, now: i64) -> Plan {
    let scoped = filter_by_extension(files, &c.extensions);
    let mut plan = Plan {
        delete: vec![], kept: vec![], folders: vec![], rules: c.rules.clone(), min_keep: c.min_keep,
        date_source: c.date_source, extensions: c.extensions.clone(), total_files: scoped.len(), total_snapshots: 0, delete_bytes: 0,
    };
    if c.rules.is_empty() || scoped.is_empty() {
        return plan;
    }
    let pattern = c.pattern.as_ref();
    let groups = group_files(&scoped, pattern, now);
    let units: Vec<Vec<Unit>> = groups.iter().map(|g| snapshots(g, c.date_source, pattern, now)).collect();

    let mut protected: HashMap<Id, (String, String)> = HashMap::new();
    let mut doomed: HashMap<Id, (String, String)> = HashMap::new();
    let mut rescued: HashSet<Id> = HashSet::new();
    let today = calendar_day(now);

    for (gi, us) in units.iter().enumerate() {
        for ui in 0..us.len().min(c.min_keep) {
            protected.insert((gi, ui), ("minKeep".into(), c.min_keep.to_string()));
        }
        // Guarda: em cada um dos últimos N períodos (o atual incluído), o
        // snapshot mais novo DESTE acervo é protegido.
        for rule in &c.rules {
            let Rule::Keep { period, periods } = *rule else { continue };
            let current = bucket(period, &today);
            let mut taken = HashSet::new();
            for (ui, u) in us.iter().enumerate() {
                let Some(day) = u.day else { continue };
                let b = bucket(period, &day);
                if b > current || current - b >= periods as i64 || !taken.insert(b) {
                    continue;
                }
                protected.entry((gi, ui)).or_insert_with(|| (period.as_str().into(), period_label(period, &day)));
            }
        }
    }

    // Protegido que uma regra de exclusão queria = "resgatado"; senão vale o
    // primeiro motivo que o condenou.
    fn condemn(id: Id, reason: &str, detail: String, protected: &HashMap<Id, (String, String)>, doomed: &mut HashMap<Id, (String, String)>, rescued: &mut HashSet<Id>) {
        if protected.contains_key(&id) {
            rescued.insert(id);
        } else {
            doomed.entry(id).or_insert((reason.into(), detail));
        }
    }
    let has_delete = c.rules.iter().any(Rule::is_delete);
    for rule in &c.rules {
        match *rule {
            Rule::Age { days } => {
                let cutoff = now - days as i64 * DAY_MS;
                for (gi, us) in units.iter().enumerate() {
                    for (ui, u) in us.iter().enumerate() {
                        if u.time != 0 && u.time < cutoff {
                            condemn((gi, ui), "age", format!("{}d", (now - u.time).div_euclid(DAY_MS)), &protected, &mut doomed, &mut rescued);
                        }
                    }
                }
            }
            // Por acervo: "manter os 5 últimos" = 5 em CADA subpasta.
            Rule::Count { keep } => {
                for (gi, us) in units.iter().enumerate() {
                    for ui in (keep as usize)..us.len() {
                        condemn((gi, ui), "count", format!(">{keep}"), &protected, &mut doomed, &mut rescued);
                    }
                }
            }
            _ => {}
        }
    }
    // Espaço por último: só libera o que as outras regras não liberaram.
    if let Some(Rule::Size { free_bytes }) = c.rules.iter().find(|r| matches!(r, Rule::Size { .. })).copied() {
        let all: Vec<Id> = units.iter().enumerate().flat_map(|(gi, us)| (0..us.len()).map(move |ui| (gi, ui))).collect();
        let u = |id: &Id| &units[id.0][id.1];
        let mut remaining: f64 = all.iter().filter(|id| !doomed.contains_key(id)).map(|id| u(id).size as f64).sum();
        let detail = format!("{}GB", (free_bytes / (1024.0 * 1024.0 * 1024.0)).round());
        let mut oldest = all.clone();
        oldest.sort_by(|a, b| u(a).time.cmp(&u(b).time).then(u(a).newest_mtime.cmp(&u(b).newest_mtime)));
        for id in oldest {
            if remaining <= free_bytes {
                break;
            }
            if doomed.contains_key(&id) {
                continue;
            }
            if protected.contains_key(&id) {
                rescued.insert(id);
                continue;
            }
            doomed.insert(id, ("size".into(), detail.clone()));
            remaining -= u(&id).size as f64;
        }
    }
    if !has_delete {
        for (gi, us) in units.iter().enumerate() {
            for ui in 0..us.len() {
                condemn((gi, ui), "notPeriodic", String::new(), &protected, &mut doomed, &mut rescued);
            }
        }
    }

    for (gi, g) in groups.iter().enumerate() {
        let (mut del, mut kept) = (Vec::new(), Vec::new());
        for (ui, u) in units[gi].iter().enumerate() {
            let verdict = |(reason, detail): &(String, String), f: &FileEntry| Verdict {
                rel: f.rel.clone(), folder: g.rel.clone(), reason: reason.clone(), detail: detail.clone(),
                date: (u.time != 0).then(|| iso(u.time)), size: f.size,
            };
            if let Some(why) = doomed.get(&(gi, ui)) {
                del.extend(u.files.iter().map(|f| verdict(why, f)));
            } else if rescued.contains(&(gi, ui)) {
                if let Some(why) = protected.get(&(gi, ui)) {
                    kept.extend(u.files.iter().map(|f| verdict(why, f)));
                }
            }
        }
        // Mais antigo primeiro: a prévia lê como linha do tempo.
        del.reverse();
        kept.reverse();
        let delete_bytes = del.iter().map(|v| v.size).sum();
        plan.delete.extend(del.iter().cloned());
        plan.kept.extend(kept.iter().cloned());
        plan.folders.push(FolderPlan { rel: g.rel.clone(), is_root: g.rel.is_empty(), files: g.files.len(), total_snapshots: units[gi].len(), delete: del, kept, delete_bytes });
    }
    plan.total_snapshots = units.iter().map(Vec::len).sum();
    plan.delete_bytes = plan.delete.iter().map(|v| v.size).sum();
    plan
}
