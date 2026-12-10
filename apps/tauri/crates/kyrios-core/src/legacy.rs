//! Importação dos dados do app Electron.
//!
//! O instalador novo substitui o antigo, mas os dados ficam: o Electron guarda
//! tudo em JSON em `%ProgramData%\KyriosChronos\config`, a mesma pasta de dados
//! desta versão. Na primeira abertura (GUI ou serviço, o que vier antes),
//! tarefas e histórico viram linhas do banco.
//!
//! - Roda uma vez só: marcador em `app_meta`, gravado na mesma transação
//!   `IMMEDIATE` dos dados — GUI e serviço subindo juntos não importam em dobro.
//! - Os JSON não são apagados nem alterados: voltar para o Electron continua
//!   possível.
//! - O que esta versão ainda não executa (perfis de backup, sincronismo e
//!   retenção) é contado no relatório, para a UI avisar em vez de sumir calado.

use std::path::Path;

use chrono::{DateTime, Utc};
use libsql::{params, Connection, TransactionBehavior};
use serde::{Deserialize, Serialize};

use crate::cron::CronSchedule;
use crate::model::{HistoryEntry, RunStatus, ScriptKind, DEFAULT_TIMEOUT_SECS};
use crate::Result;

const MARKER: &str = "legacy_import";
/// Quanto histórico trazer (o mesmo limite que o agendador mantém).
const HISTORY_LIMIT: usize = crate::scheduler::HISTORY_KEEP as usize;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ImportReport {
    pub tasks_imported: u32,
    pub history_imported: u32,
    /// Tarefas com cron que o parser novo recusa: entram desativadas.
    pub tasks_invalid_cron: Vec<String>,
    /// Tarefas que rodavam como serviço NSSM próprio: entram desativadas para
    /// não executar em dobro com o serviço delas, que continua instalado.
    pub tasks_nssm: Vec<String>,
    /// Perfis que existem no Electron e esta versão ainda não executa.
    pub pending_backup_profiles: u32,
    pub pending_sync_profiles: u32,
    pub pending_retention_profiles: u32,
}

impl ImportReport {
    pub fn has_pending(&self) -> bool {
        self.pending_backup_profiles + self.pending_sync_profiles + self.pending_retention_profiles > 0
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct LegacyTask {
    id: Option<String>,
    name: Option<String>,
    cron_expression: Option<String>,
    script_path: Option<String>,
    #[serde(default)]
    arguments: Option<String>,
    working_directory: Option<String>,
    description: Option<String>,
    script_type: Option<String>,
    management_mode: Option<String>,
    enabled: Option<bool>,
    created_at: Option<String>,
    updated_at: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct LegacyHistory {
    id: Option<String>,
    task_id: Option<String>,
    task_name: Option<String>,
    timestamp: Option<String>,
    status: Option<String>,
    duration: Option<String>,
    message: Option<String>,
    stdout: Option<String>,
    stderr: Option<String>,
}

fn read_array<T: for<'de> Deserialize<'de>>(path: &Path) -> Vec<T> {
    // Arquivo ausente ou corrompido = nada a importar daquele tipo; um item
    // ruim não derruba os outros.
    let Ok(text) = std::fs::read_to_string(path) else { return vec![] };
    let text = text.trim_start_matches('\u{feff}');
    let Ok(serde_json::Value::Array(items)) = serde_json::from_str(text) else { return vec![] };
    items.into_iter().filter_map(|v| serde_json::from_value(v).ok()).collect()
}

fn count_array(path: &Path) -> u32 {
    read_array::<serde_json::Value>(path).len() as u32
}

fn parse_time(s: Option<&str>) -> DateTime<Utc> {
    s.and_then(|s| DateTime::parse_from_rfc3339(s).ok()).map(|d| d.with_timezone(&Utc)).unwrap_or_else(Utc::now)
}

/// "1.2s" (formato do Electron) → ms.
fn parse_duration_ms(s: Option<&str>) -> u64 {
    s.and_then(|s| s.trim().trim_end_matches('s').parse::<f64>().ok()).map(|secs| (secs * 1000.0) as u64).unwrap_or(0)
}

/// Pasta `config` do Electron dentro da pasta de dados.
pub fn legacy_config_dir(data_dir: &Path) -> std::path::PathBuf {
    data_dir.join("config")
}

/// Relatório da importação já feita, se houve.
pub async fn report(conn: &Connection) -> Result<Option<ImportReport>> {
    let mut rows = conn.query("SELECT value FROM app_meta WHERE key = ?1", params![MARKER]).await?;
    Ok(match rows.next().await? {
        Some(r) => serde_json::from_str(&r.get::<String>(0)?).ok(),
        None => None,
    })
}

/// Importa uma vez. `None` se já tinha sido feito (por este ou outro processo).
pub async fn import_once(conn: &Connection, config_dir: &Path) -> Result<Option<ImportReport>> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate).await?;
    {
        let mut rows = tx.query("SELECT 1 FROM app_meta WHERE key = ?1", params![MARKER]).await?;
        if rows.next().await?.is_some() {
            return Ok(None); // drop da tx = rollback
        }
    }

    let mut rep = ImportReport {
        pending_backup_profiles: count_array(&config_dir.join("backup-profiles.json")),
        pending_sync_profiles: count_array(&config_dir.join("sync-profiles.json")),
        pending_retention_profiles: count_array(&config_dir.join("retention-profiles.json")),
        ..Default::default()
    };

    for t in read_array::<LegacyTask>(&config_dir.join("tasks.json")) {
        let (Some(name), Some(script)) = (t.name.filter(|n| !n.trim().is_empty()), t.script_path.filter(|p| !p.trim().is_empty())) else {
            continue;
        };
        let raw_cron = t.cron_expression.unwrap_or_default();
        let cron = CronSchedule::parse(&raw_cron).ok();
        let nssm = t.management_mode.as_deref() == Some("nssm");
        let mut enabled = t.enabled.unwrap_or(true);
        if cron.is_none() {
            rep.tasks_invalid_cron.push(name.clone());
            enabled = false;
        }
        if nssm {
            rep.tasks_nssm.push(name.clone());
            enabled = false;
        }
        let kind = match t.script_type.as_deref().map(str::to_ascii_lowercase).as_deref() {
            Some("ps1") => ScriptKind::Ps1,
            Some("bat") | Some("cmd") => ScriptKind::Bat,
            _ => ScriptKind::from_path(&script),
        };
        // O Electron fazia `Arguments.split(/\s+/)`; reproduz o mesmo corte
        // para a tarefa importada receber exatamente os argumentos de antes.
        let args: Vec<String> = t.arguments.unwrap_or_default().split_whitespace().map(String::from).collect();
        let created = parse_time(t.created_at.as_deref());
        let id = t.id.filter(|s| !s.is_empty()).unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        let inserted = tx
            .execute(
                "INSERT OR IGNORE INTO tasks (id, name, cron_expression, script_path, script_kind, arguments, working_directory, \
                 description, enabled, timeout_secs, created_at, updated_at) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)",
                params![
                    id,
                    name.trim().to_string(),
                    cron.as_ref().map(|c| c.source().to_string()).unwrap_or(raw_cron),
                    script.trim().to_string(),
                    kind.as_str(),
                    serde_json::to_string(&args)?,
                    t.working_directory.filter(|d| !d.trim().is_empty()),
                    t.description.unwrap_or_default(),
                    enabled as i64,
                    DEFAULT_TIMEOUT_SECS as i64,
                    created.to_rfc3339(),
                    parse_time(t.updated_at.as_deref()).to_rfc3339(),
                ],
            )
            .await?;
        rep.tasks_imported += inserted as u32;
    }

    let mut history = read_array::<LegacyHistory>(&config_dir.join("history.json"));
    history.truncate(HISTORY_LIMIT); // o Electron guarda o mais recente primeiro
    for h in history {
        let e = HistoryEntry {
            id: h.id.filter(|s| !s.is_empty()).unwrap_or_else(|| uuid::Uuid::new_v4().to_string()),
            task_id: h.task_id.unwrap_or_default(),
            task_name: h.task_name.unwrap_or_default(),
            started_at: parse_time(h.timestamp.as_deref()),
            duration_ms: parse_duration_ms(h.duration.as_deref()),
            status: if h.status.as_deref() == Some("Success") { RunStatus::Success } else { RunStatus::Error },
            exit_code: None,
            message: h.message.unwrap_or_default(),
            stdout: h.stdout.unwrap_or_default(),
            stderr: h.stderr.unwrap_or_default(),
        };
        let n = tx
            .execute(
                "INSERT OR IGNORE INTO history (id, task_id, task_name, started_at, duration_ms, status, exit_code, message, stdout, stderr) \
                 VALUES (?1,?2,?3,?4,?5,?6,NULL,?7,?8,?9)",
                params![e.id, e.task_id, e.task_name, e.started_at.to_rfc3339(), e.duration_ms as i64, e.status.as_str(), e.message, e.stdout, e.stderr],
            )
            .await?;
        rep.history_imported += n as u32;
    }

    tx.execute("INSERT INTO app_meta (key, value) VALUES (?1, ?2)", params![MARKER, serde_json::to_string(&rep)?]).await?;
    tx.commit().await?;
    Ok(Some(rep))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{Db, DbConfig};
    use crate::repo::{HistoryRepo, TaskRepo};

    // Formato real gravado pelo taskManager.js / backupManager.js.
    const TASKS: &str = r#"[
      {"Id":"a1","Name":"Backup diário","CronExpression":"0 3 * * *","ScriptPath":"C:\\Scripts\\b.ps1","Arguments":"-Full  -Zip",
       "WorkingDirectory":"","Description":"x","DescriptionHtml":"","ScriptContent":"","ScriptType":"ps1","ManagementMode":"cronmaster",
       "Enabled":true,"CreatedAt":"2025-01-02T03:04:05.000Z","UpdatedAt":"2025-01-02T03:04:05.000Z"},
      {"Id":"a2","Name":"Serviço NSSM","CronExpression":"* * * * *","ScriptPath":"C:\\s.bat","ManagementMode":"nssm","Enabled":true},
      {"Id":"a3","Name":"Cron estranho","CronExpression":"*/0 * * * *","ScriptPath":"C:\\x.exe","Enabled":true},
      {"Id":"a4","Name":"","ScriptPath":"C:\\sem-nome.exe"},
      "lixo"
    ]"#;
    const HISTORY: &str = r#"[
      {"Id":"h1","TaskId":"a1","TaskName":"Backup diário","CronExpression":"0 3 * * *","Timestamp":"2025-06-01T03:00:00.000Z","Status":"Success","Duration":"1.5s","Message":"ok"},
      {"Id":"h2","TaskId":"a1","TaskName":"Backup diário","Timestamp":"2025-05-31T03:00:00.000Z","Status":"Error","Duration":"0s","Message":"Script not found"}
    ]"#;

    async fn setup(files: &[(&str, &str)]) -> (tempfile::TempDir, Db) {
        let dir = tempfile::tempdir().unwrap();
        let cfg = dir.path().join("config");
        std::fs::create_dir_all(&cfg).unwrap();
        for (name, body) in files {
            // BOM: o PowerShell e alguns editores gravam assim.
            std::fs::write(cfg.join(name), format!("\u{feff}{body}")).unwrap();
        }
        let db = Db::open(&DbConfig::Local { path: dir.path().join("kyrios.db") }).await.unwrap();
        (dir, db)
    }

    #[tokio::test]
    async fn importa_tarefas_e_historico_do_electron() {
        let (dir, db) = setup(&[("tasks.json", TASKS), ("history.json", HISTORY), ("backup-profiles.json", "[{},{}]"), ("sync-profiles.json", "[{}]")]).await;
        let rep = import_once(db.conn(), &dir.path().join("config")).await.unwrap().unwrap();
        assert_eq!(rep.tasks_imported, 3);
        assert_eq!(rep.history_imported, 2);
        assert_eq!(rep.tasks_nssm, vec!["Serviço NSSM"]);
        assert_eq!(rep.tasks_invalid_cron, vec!["Cron estranho"]);
        assert_eq!((rep.pending_backup_profiles, rep.pending_sync_profiles, rep.pending_retention_profiles), (2, 1, 0));
        assert!(rep.has_pending());

        let repo = TaskRepo(db.conn());
        let t = repo.get("a1").await.unwrap();
        assert_eq!(t.arguments, vec!["-Full", "-Zip"]);
        assert_eq!(t.script_kind, ScriptKind::Ps1);
        assert!(t.enabled);
        assert_eq!(t.working_directory, None);
        assert!(!repo.get("a2").await.unwrap().enabled, "NSSM não pode rodar em dobro");
        assert!(!repo.get("a3").await.unwrap().enabled, "cron inválido entra desligado");

        let h = HistoryRepo(db.conn()).recent(10, None).await.unwrap();
        assert_eq!(h[0].duration_ms, 1500);
        assert_eq!(h[1].status, RunStatus::Error);

        // Os JSON continuam lá, intactos.
        assert!(std::fs::read_to_string(dir.path().join("config/tasks.json")).unwrap().contains("Backup diário"));
        assert_eq!(report(db.conn()).await.unwrap(), Some(rep));
    }

    #[tokio::test]
    async fn roda_uma_vez_so_mesmo_com_dois_processos() {
        let (dir, db) = setup(&[("tasks.json", TASKS)]).await;
        let other = Db::open(&DbConfig::Local { path: dir.path().join("kyrios.db") }).await.unwrap();
        let cfg = dir.path().join("config");
        let (a, b) = tokio::join!(import_once(db.conn(), &cfg), import_once(other.conn(), &cfg));
        assert_eq!([a.unwrap().is_some(), b.unwrap().is_some()].iter().filter(|x| **x).count(), 1);
        assert_eq!(TaskRepo(db.conn()).list().await.unwrap().len(), 3);
    }

    #[tokio::test]
    async fn instalacao_nova_sem_electron() {
        let (dir, db) = setup(&[]).await;
        let rep = import_once(db.conn(), &dir.path().join("config")).await.unwrap().unwrap();
        assert_eq!(rep, ImportReport::default());
        assert!(import_once(db.conn(), &dir.path().join("config")).await.unwrap().is_none());
    }
}
