//! Log em disco compartilhado por GUI e serviço.
//!
//! Tarefas e backups rodam no processo que tem o lease — muitas vezes o
//! serviço. Log só em memória ou no console deixava a GUI cega para eles (era
//! o mesmo problema do Electron), então os dois processos gravam no MESMO
//! arquivo diário, uma linha JSON por evento. Cada linha sai numa única
//! escrita em modo append: dois processos não intercalam pedaços de linha.
//!
//! Auditoria é o `target: "audit"` do tracing — quem chama não precisa de
//! outra API, e o filtro por aba sai do mesmo arquivo.

use std::collections::BTreeMap;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use chrono::{DateTime, Duration, Local, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use tracing::field::{Field, Visit};
use tracing::{Event, Level, Subscriber};
use tracing_subscriber::layer::Context;
use tracing_subscriber::Layer;

use crate::{Error, Result};

/// Dias de log mantidos em disco.
pub const KEEP_DAYS: i64 = 30;
const PREFIX: &str = "kyrios-";
const EXT: &str = ".jsonl";

pub fn log_dir() -> PathBuf {
    crate::paths::data_dir().join("logs")
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LogEntry {
    pub ts: DateTime<Utc>,
    pub level: String,
    pub target: String,
    pub message: String,
    /// `gui` ou `service`.
    pub source: String,
    pub pid: u32,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub fields: BTreeMap<String, String>,
}

impl LogEntry {
    pub fn is_audit(&self) -> bool {
        self.target == "audit"
    }
    pub fn is_error(&self) -> bool {
        self.level == "ERROR" || self.level == "WARN"
    }
}

#[derive(Default)]
struct Collect {
    message: String,
    fields: BTreeMap<String, String>,
}

impl Visit for Collect {
    fn record_str(&mut self, f: &Field, v: &str) {
        if f.name() == "message" {
            self.message = v.to_string();
        } else {
            self.fields.insert(f.name().to_string(), v.to_string());
        }
    }
    fn record_debug(&mut self, f: &Field, v: &dyn std::fmt::Debug) {
        let s = format!("{v:?}");
        if f.name() == "message" {
            self.message = s;
        } else {
            self.fields.insert(f.name().to_string(), s);
        }
    }
}

pub fn file_for(dir: &Path, day: NaiveDate) -> PathBuf {
    dir.join(format!("{PREFIX}{}{EXT}", day.format("%Y-%m-%d")))
}

fn day_of(path: &Path) -> Option<NaiveDate> {
    let name = path.file_name()?.to_str()?;
    let d = name.strip_prefix(PREFIX)?.strip_suffix(EXT)?;
    NaiveDate::parse_from_str(d, "%Y-%m-%d").ok()
}

/// Camada do tracing que grava em `dir`. Nível mínimo INFO: DEBUG de
/// bibliotecas (russh, reqwest) encheria o disco sem ajudar ninguém.
pub struct FileLayer {
    dir: PathBuf,
    source: &'static str,
    lock: Mutex<()>,
}

impl FileLayer {
    pub fn new(dir: PathBuf, source: &'static str) -> Self {
        let _ = std::fs::create_dir_all(&dir);
        prune(&dir, Local::now().date_naive());
        Self { dir, source, lock: Mutex::new(()) }
    }

    pub fn write(&self, e: &LogEntry) {
        let Ok(mut line) = serde_json::to_string(e) else { return };
        line.push('\n');
        let _g = self.lock.lock();
        let day = e.ts.with_timezone(&Local).date_naive();
        if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(file_for(&self.dir, day)) {
            let _ = f.write_all(line.as_bytes());
        }
    }
}

impl<S: Subscriber> Layer<S> for FileLayer {
    fn on_event(&self, event: &Event<'_>, _: Context<'_, S>) {
        let meta = event.metadata();
        let audit = meta.target() == "audit";
        if *meta.level() > Level::INFO && !audit {
            return;
        }
        // Bibliotecas só entram a partir de WARN.
        let ours = meta.target().starts_with("kyrios") || audit;
        if !ours && *meta.level() > Level::WARN {
            return;
        }
        let mut c = Collect::default();
        event.record(&mut c);
        self.write(&LogEntry {
            ts: Utc::now(),
            level: meta.level().to_string(),
            target: meta.target().to_string(),
            message: c.message,
            source: self.source.to_string(),
            pid: std::process::id(),
            fields: c.fields,
        });
    }
}

/// Apaga arquivos com mais de [`KEEP_DAYS`] dias. Só os nossos, pelo nome.
pub fn prune(dir: &Path, today: NaiveDate) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        if let Some(d) = day_of(&e.path()) {
            if today - d > Duration::days(KEEP_DAYS) {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum LogKind {
    App,
    Errors,
    Audit,
}

impl LogKind {
    fn accepts(self, e: &LogEntry) -> bool {
        match self {
            LogKind::App => !e.is_audit(),
            LogKind::Errors => e.is_error() && !e.is_audit(),
            LogKind::Audit => e.is_audit(),
        }
    }
}

/// Mais recentes primeiro, dos últimos `days` dias. Linha corrompida (gravação
/// interrompida) é pulada em vez de esconder o resto do arquivo.
pub fn read(dir: &Path, kind: LogKind, days: u32, limit: usize, today: NaiveDate) -> Vec<LogEntry> {
    let mut out = Vec::new();
    for back in 0..days.max(1) as i64 {
        let Ok(text) = std::fs::read_to_string(file_for(dir, today - Duration::days(back))) else { continue };
        let mut day: Vec<LogEntry> = text.lines().filter_map(|l| serde_json::from_str::<LogEntry>(l).ok()).filter(|e| kind.accepts(e)).collect();
        day.sort_by(|a, b| b.ts.cmp(&a.ts));
        out.extend(day);
        if out.len() >= limit {
            break;
        }
    }
    out.truncate(limit);
    out
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ExportFormat {
    Json,
    Csv,
}

pub fn csv_cell(s: &str) -> String {
    // Fórmula no começo vira comando no Excel (injeção de CSV).
    let s = if s.starts_with(['=', '+', '-', '@']) { format!("'{s}") } else { s.to_string() };
    format!("\"{}\"", s.replace('"', "\"\""))
}

pub fn render(entries: &[LogEntry], fmt: ExportFormat) -> Result<String> {
    Ok(match fmt {
        ExportFormat::Json => serde_json::to_string_pretty(entries)?,
        ExportFormat::Csv => {
            let mut s = String::from("timestamp,level,source,target,message,fields\n");
            for e in entries {
                let fields = e.fields.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(" ");
                s.push_str(&[e.ts.to_rfc3339(), e.level.clone(), e.source.clone(), e.target.clone(), e.message.clone(), fields].iter().map(|c| csv_cell(c)).collect::<Vec<_>>().join(","));
                s.push('\n');
            }
            s
        }
    })
}

/// Grava a exportação em `dir/exports` e devolve o caminho. O nome é montado
/// aqui, nunca vindo da tela.
pub fn export(dir: &Path, kind: LogKind, fmt: ExportFormat, entries: &[LogEntry]) -> Result<PathBuf> {
    write_export(&dir.join("exports"), kind, fmt, &render(entries, fmt)?)
}

/// Grava em `out` com o nome de sempre (tipo e data) e devolve o caminho.
pub fn write_export(out: &Path, kind: LogKind, fmt: ExportFormat, text: &str) -> Result<PathBuf> {
    std::fs::create_dir_all(out)?;
    let kind = match kind { LogKind::App => "logs", LogKind::Errors => "errors", LogKind::Audit => "audit" };
    let ext = match fmt { ExportFormat::Json => "json", ExportFormat::Csv => "csv" };
    let path = out.join(format!("kyrios-{kind}-{}.{ext}", Local::now().format("%Y%m%d-%H%M%S")));
    std::fs::write(&path, text).map_err(Error::Io)?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tracing_subscriber::prelude::*;

    #[test]
    fn grava_le_e_separa_auditoria() {
        let d = tempfile::tempdir().unwrap();
        let sub = tracing_subscriber::registry().with(FileLayer::new(d.path().into(), "gui"));
        tracing::subscriber::with_default(sub, || {
            tracing::info!(target: "kyrios_core::x", task = "Relatório", "execução concluída");
            tracing::error!(target: "kyrios_core::x", "falhou");
            tracing::info!(target: "audit", actor = "ana#7", device = "ABC", "dispositivo autorizado");
            tracing::debug!(target: "kyrios_core::x", "debug não entra");
            tracing::info!(target: "russh", "biblioteca em INFO não entra");
        });
        let today = Local::now().date_naive();
        let app = read(d.path(), LogKind::App, 1, 100, today);
        let mut msgs: Vec<&str> = app.iter().map(|e| e.message.as_str()).collect();
        msgs.sort();
        assert_eq!(msgs, vec!["execução concluída", "falhou"]);
        assert_eq!(app.len(), 2);
        assert_eq!(app.iter().find(|e| e.message == "execução concluída").unwrap().fields["task"], "Relatório");
        let errs = read(d.path(), LogKind::Errors, 1, 100, today);
        assert_eq!((errs.len(), errs[0].message.as_str()), (1, "falhou"));
        let audit = read(d.path(), LogKind::Audit, 1, 100, today);
        assert_eq!((audit.len(), audit[0].fields["actor"].as_str(), audit[0].source.as_str()), (1, "ana#7", "gui"));
    }

    #[test]
    fn linha_corrompida_nao_esconde_o_resto_e_limpeza_por_idade() {
        let d = tempfile::tempdir().unwrap();
        let today = NaiveDate::from_ymd_opt(2026, 12, 14).unwrap();
        let ok = LogEntry { ts: Utc::now(), level: "INFO".into(), target: "kyrios".into(), message: "ok".into(), source: "service".into(), pid: 1, fields: BTreeMap::new() };
        std::fs::write(file_for(d.path(), today), format!("{{lixo\n{}\n", serde_json::to_string(&ok).unwrap())).unwrap();
        assert_eq!(read(d.path(), LogKind::App, 1, 10, today).len(), 1);
        let old = file_for(d.path(), today - Duration::days(KEEP_DAYS + 1));
        std::fs::write(&old, "").unwrap();
        std::fs::write(d.path().join("outro.txt"), "").unwrap();
        prune(d.path(), today);
        assert!(!old.exists());
        assert!(file_for(d.path(), today).exists() && d.path().join("outro.txt").exists());
    }

    #[test]
    fn csv_neutraliza_formula() {
        let e = LogEntry { ts: Utc::now(), level: "INFO".into(), target: "audit".into(), message: "=HYPERLINK(\"x\")".into(), source: "gui".into(), pid: 1, fields: BTreeMap::new() };
        let csv = render(&[e], ExportFormat::Csv).unwrap();
        assert!(csv.contains("\"'=HYPERLINK(\"\"x\"\")\""), "{csv}");
    }
}
