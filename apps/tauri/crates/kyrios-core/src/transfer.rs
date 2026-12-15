//! Exportar e importar: tarefas, perfis de backup e histórico.
//!
//! Porta `export-tasks`/`import-tasks`, `export-backup-profile`/
//! `import-backup-profile` e `export-history` do `main.js`, com o que lá
//! faltava:
//! - a importação passa pela mesma validação do formulário e é tudo ou nada
//!   (o Electron empurrava o JSON cru para a lista: cron inválido ou caminho
//!   vazio entravam e quebravam o agendador depois);
//! - itens importados ganham ids novos e entram **desativados**: um arquivo
//!   vindo de outra máquina não começa a executar programas sozinho;
//! - nenhuma senha sai no arquivo. O Electron mascarava a do banco (`***`)
//!   mas exportava em claro a dos destinos de upload;
//! - o CSV do histórico neutraliza fórmulas (`=`, `+`, `-`, `@`).
//!
//! Lê também o JSON exportado pelo Electron (PascalCase), para quem guardou
//! arquivos da versão anterior.

use chrono::{DateTime, Utc};
use libsql::{Connection, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::backup::repo::BackupRepo;
use crate::backup::upload::TargetKind;
use crate::backup::{BackupProfile, BackupProfileInput, Compression, Engine, SqlServerFormat};
use crate::model::{HistoryEntry, ScriptKind, Task, TaskInput};
use crate::repo::{HistoryRepo, TaskRepo};
use crate::{Error, Result};

pub const TASKS_KIND: &str = "kyrios-chronos/tasks";
pub const BACKUP_KIND: &str = "kyrios-chronos/backup-profile";
pub const FORMAT_VERSION: u32 = 1;
/// Arquivo maior que isto não é exportação nossa; recusado antes de ler.
pub const MAX_IMPORT_BYTES: u64 = 5 * 1024 * 1024;
/// Quanto histórico exportar (o agendador mantém menos que isso).
const HISTORY_EXPORT_LIMIT: u32 = 100_000;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Envelope<T> {
    kind: &'static str,
    version: u32,
    exported_at: DateTime<Utc>,
    #[serde(flatten)]
    body: T,
}

/// Campos de `TaskInput`, para a importação desserializar direto nele.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct TaskExport {
    name: String,
    cron_expression: String,
    script_path: String,
    script_kind: ScriptKind,
    arguments: Vec<String>,
    working_directory: Option<String>,
    description: String,
    enabled: bool,
    timeout_secs: u32,
}

impl From<Task> for TaskExport {
    fn from(t: Task) -> Self {
        Self {
            name: t.name,
            cron_expression: t.cron_expression,
            script_path: t.script_path,
            script_kind: t.script_kind,
            arguments: t.arguments,
            working_directory: t.working_directory,
            description: t.description,
            enabled: t.enabled,
            timeout_secs: t.timeout_secs,
        }
    }
}

#[derive(Serialize)]
struct TasksBody {
    tasks: Vec<TaskExport>,
}

/// Todas as tarefas, ou só as de `ids` (na ordem da lista). Devolve o JSON e
/// quantas foram.
pub async fn export_tasks(conn: &Connection, ids: Option<&[String]>) -> Result<(String, usize)> {
    let tasks: Vec<TaskExport> = TaskRepo(conn).list().await?.into_iter().filter(|t| ids.is_none_or(|ids| ids.contains(&t.id))).map(Into::into).collect();
    let n = tasks.len();
    let json = serde_json::to_string_pretty(&Envelope { kind: TASKS_KIND, version: FORMAT_VERSION, exported_at: Utc::now(), body: TasksBody { tasks } })?;
    Ok((json, n))
}

/// Problema num item do arquivo. `index` começa em 1, como o operador conta.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ItemError {
    pub index: usize,
    pub name: String,
    pub code: String,
    pub message: String,
}

impl ItemError {
    fn new(index: usize, name: &str, e: &Error) -> Self {
        Self { index, name: name.to_string(), code: e.code().into(), message: e.to_string() }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SourceFormat {
    Kyrios,
    Electron,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskImport {
    pub format: SourceFormat,
    /// Nomes importados. Vazio se houve qualquer erro (tudo ou nada).
    pub imported: Vec<String>,
    pub errors: Vec<ItemError>,
    /// Tarefas que no Electron rodavam como serviço NSSM próprio.
    pub nssm: Vec<String>,
}

fn parse_file(text: &str) -> Result<Value> {
    // Bloco de notas do Windows salva UTF-8 com BOM.
    serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|_| Error::Validation("importFile".into()))
}

fn is_envelope(v: &Value, kind: &str) -> bool {
    v.get("kind").and_then(Value::as_str) == Some(kind)
}

/// Lê o arquivo de tarefas (deste app ou do Electron), valida TUDO e só
/// grava se nenhum item tiver problema.
pub async fn import_tasks(conn: &Connection, text: &str) -> Result<TaskImport> {
    let v = parse_file(text)?;
    let (format, items): (SourceFormat, Vec<Value>) = if is_envelope(&v, TASKS_KIND) {
        if v.get("version").and_then(Value::as_u64).unwrap_or(0) > FORMAT_VERSION as u64 {
            return Err(Error::Validation("importVersion".into()));
        }
        (SourceFormat::Kyrios, v.get("tasks").and_then(Value::as_array).cloned().unwrap_or_default())
    } else {
        // O Electron gravava a lista crua; o import de lá aceitava um objeto só.
        match v {
            Value::Array(a) => (SourceFormat::Electron, a),
            o @ Value::Object(_) if o.get("Name").is_some() => (SourceFormat::Electron, vec![o]),
            _ => return Err(Error::Validation("importFile".into())),
        }
    };
    if items.is_empty() {
        return Err(Error::Validation("importEmpty".into()));
    }

    let mut inputs = Vec::with_capacity(items.len());
    let mut errors = Vec::new();
    let mut nssm = Vec::new();
    for (i, item) in items.into_iter().enumerate() {
        let parsed = match format {
            SourceFormat::Kyrios => serde_json::from_value::<TaskInput>(item).ok().map(|t| (t, false)),
            SourceFormat::Electron => crate::legacy::electron_task_input(item),
        };
        match parsed {
            Some((input, was_nssm)) => {
                if was_nssm {
                    nssm.push(input.name.trim().to_string());
                }
                inputs.push((i + 1, input));
            }
            None => errors.push(ItemError::new(i + 1, "", &Error::Validation("importItem".into()))),
        }
    }

    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate).await?;
    let mut imported = Vec::new();
    for (index, mut input) in inputs {
        input.enabled = false;
        let name = input.name.trim().to_string();
        match TaskRepo(&tx).create(input).await {
            Ok(t) => imported.push(t.name),
            Err(e @ (Error::Validation(_) | Error::InvalidCron(_))) => errors.push(ItemError::new(index, &name, &e)),
            Err(e) => return Err(e),
        }
    }
    if !errors.is_empty() {
        errors.sort_by_key(|e| e.index);
        // drop da tx = rollback: nada do arquivo entra.
        return Ok(TaskImport { format, imported: vec![], errors, nssm });
    }
    tx.commit().await?;
    Ok(TaskImport { format, imported, errors, nssm })
}

// ---- Perfil de backup -------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct TargetExport {
    kind: TargetKind,
    host: String,
    port: Option<u16>,
    user: String,
    path: String,
    tls: bool,
    /// Chave pública fixada: não é segredo, e mantê-la evita aceitar às
    /// cegas outra chave na primeira conexão da outra máquina.
    host_key: Option<String>,
    enabled: bool,
}

/// Campos de `BackupProfileInput`, sem senha.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct BackupExport {
    name: String,
    description: String,
    engine: Engine,
    host: String,
    port: u16,
    user: String,
    databases: Vec<String>,
    backup_path: String,
    naming_pattern: String,
    compression: Compression,
    compression_level: u8,
    extra_args: Vec<String>,
    sqlserver_format: SqlServerFormat,
    encrypt: bool,
    cron_expression: String,
    enabled: bool,
    timeout_secs: u32,
    keep_local: bool,
    targets: Vec<TargetExport>,
}

impl From<BackupProfile> for BackupExport {
    fn from(p: BackupProfile) -> Self {
        Self {
            name: p.name,
            description: p.description,
            engine: p.engine,
            host: p.host,
            port: p.port,
            user: p.user,
            databases: p.databases,
            backup_path: p.backup_path,
            naming_pattern: p.naming_pattern,
            compression: p.compression,
            compression_level: p.compression_level,
            extra_args: p.extra_args,
            sqlserver_format: p.sqlserver_format,
            encrypt: p.encrypt,
            cron_expression: p.cron_expression,
            enabled: p.enabled,
            timeout_secs: p.timeout_secs,
            keep_local: p.keep_local,
            targets: p
                .targets
                .into_iter()
                .map(|t| TargetExport { kind: t.kind, host: t.host, port: t.port, user: t.user, path: t.path, tls: t.tls, host_key: t.host_key, enabled: t.enabled })
                .collect(),
        }
    }
}

#[derive(Serialize)]
struct BackupBody {
    profile: BackupExport,
}

/// JSON do perfil, sem senha nenhuma. Devolve também o nome, para sugerir o
/// nome do arquivo.
pub async fn export_backup_profile(conn: &Connection, id: &str) -> Result<(String, String)> {
    let p = BackupRepo(conn).get(id).await?;
    let name = p.name.clone();
    let json = serde_json::to_string_pretty(&Envelope { kind: BACKUP_KIND, version: FORMAT_VERSION, exported_at: Utc::now(), body: BackupBody { profile: p.into() } })?;
    Ok((json, name))
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupImport {
    pub format: SourceFormat,
    pub id: String,
    pub name: String,
    /// Destinos que precisam de senha digitada na tela.
    pub targets: usize,
}

pub async fn import_backup_profile(conn: &Connection, text: &str) -> Result<BackupImport> {
    let v = parse_file(text)?;
    let (format, mut input) = if is_envelope(&v, BACKUP_KIND) {
        if v.get("version").and_then(Value::as_u64).unwrap_or(0) > FORMAT_VERSION as u64 {
            return Err(Error::Validation("importVersion".into()));
        }
        let profile = v.get("profile").cloned().unwrap_or_default();
        let input: BackupProfileInput = serde_json::from_value(profile).map_err(|_| Error::Validation("importFile".into()))?;
        (SourceFormat::Kyrios, input)
    } else if v.get("Name").is_some() {
        (SourceFormat::Electron, crate::legacy::electron_backup_input(v).ok_or_else(|| Error::Validation("importFile".into()))?)
    } else {
        return Err(Error::Validation("importFile".into()));
    };
    // Senha nunca vem de arquivo, nem num JSON montado à mão; ids são novos.
    input.password = None;
    input.enabled = false;
    for t in &mut input.targets {
        t.id = None;
        t.password = None;
    }
    let targets = input.targets.len();
    let p = BackupRepo(conn).create(input).await?;
    Ok(BackupImport { format, id: p.id, name: p.name, targets })
}

// ---- Histórico --------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HistoryFormat {
    Csv,
    Json,
}

impl HistoryFormat {
    pub fn extension(self) -> &'static str {
        match self {
            HistoryFormat::Csv => "csv",
            HistoryFormat::Json => "json",
        }
    }
}

pub fn render_history(entries: &[HistoryEntry], format: HistoryFormat) -> Result<String> {
    Ok(match format {
        HistoryFormat::Json => serde_json::to_string_pretty(entries)?,
        HistoryFormat::Csv => {
            use crate::logs::csv_cell;
            let mut s = String::from("startedAt,taskId,taskName,status,durationMs,exitCode,message\n");
            for e in entries {
                let row = [
                    e.started_at.to_rfc3339(),
                    e.task_id.clone(),
                    e.task_name.clone(),
                    e.status.as_str().to_string(),
                    e.duration_ms.to_string(),
                    e.exit_code.map(|c| c.to_string()).unwrap_or_default(),
                    e.message.clone(),
                ];
                s.push_str(&row.iter().map(|c| csv_cell(c)).collect::<Vec<_>>().join(","));
                s.push('\n');
            }
            s
        }
    })
}

/// Histórico de tarefas, mais recente primeiro. Devolve o texto e a contagem.
pub async fn export_history(conn: &Connection, format: HistoryFormat) -> Result<(String, usize)> {
    let entries = HistoryRepo(conn).recent(HISTORY_EXPORT_LIMIT, None).await?;
    Ok((render_history(&entries, format)?, entries.len()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{Db, DbConfig};
    use crate::model::RunStatus;

    async fn db() -> (Db, Connection) {
        let db = Db::open(&DbConfig::Memory).await.unwrap();
        let c = db.conn().clone();
        (db, c)
    }

    fn task(name: &str, cron: &str) -> TaskInput {
        serde_json::from_value(serde_json::json!({"name": name, "cronExpression": cron, "scriptPath": "C:\\s\\a b.ps1", "arguments": ["-x", "c:\\com espaço"]})).unwrap()
    }

    #[tokio::test]
    async fn tarefas_vao_e_voltam_com_ids_novos_e_desativadas() {
        let (_db, c) = db().await;
        let a = TaskRepo(&c).create(task("A", "0 3 * * *")).await.unwrap();
        TaskRepo(&c).create(task("B", "*/5 * * * *")).await.unwrap();
        let (json, n) = export_tasks(&c, Some(std::slice::from_ref(&a.id))).await.unwrap();
        assert_eq!(n, 1);
        assert!(!json.contains(&a.id), "id não viaja");

        let r = import_tasks(&c, &json).await.unwrap();
        assert_eq!((r.format, r.imported.clone()), (SourceFormat::Kyrios, vec!["A".to_string()]));
        let all = TaskRepo(&c).list().await.unwrap();
        let copy = all.iter().find(|t| t.name == "A" && t.id != a.id).unwrap();
        assert!(!copy.enabled);
        assert_eq!(copy.arguments, a.arguments, "argumento com espaço intacto");
        assert_eq!(copy.script_kind, ScriptKind::Ps1);
    }

    #[tokio::test]
    async fn importacao_e_tudo_ou_nada() {
        let (_db, c) = db().await;
        let file = serde_json::json!({"kind": TASKS_KIND, "version": 1, "tasks": [
            {"name": "Boa", "cronExpression": "0 1 * * *", "scriptPath": "C:\\a.bat"},
            {"name": "Cron ruim", "cronExpression": "*/0 * * * *", "scriptPath": "C:\\b.bat"},
            {"name": "", "cronExpression": "0 1 * * *", "scriptPath": "C:\\c.bat"},
            "lixo"
        ]});
        let r = import_tasks(&c, &file.to_string()).await.unwrap();
        assert!(r.imported.is_empty());
        let codes: Vec<_> = r.errors.iter().map(|e| (e.index, e.code.as_str())).collect();
        assert_eq!(codes, vec![(2, "error.invalidCron"), (3, "error.validation"), (4, "error.validation")]);
        assert!(TaskRepo(&c).list().await.unwrap().is_empty());

        assert!(matches!(import_tasks(&c, "não é json").await, Err(Error::Validation(f)) if f == "importFile"));
        assert!(matches!(import_tasks(&c, r#"{"kind":"kyrios-chronos/tasks","version":1,"tasks":[]}"#).await, Err(Error::Validation(f)) if f == "importEmpty"));
        assert!(matches!(import_tasks(&c, r#"{"kind":"kyrios-chronos/tasks","version":9,"tasks":[{}]}"#).await, Err(Error::Validation(f)) if f == "importVersion"));
    }

    #[tokio::test]
    async fn le_o_export_do_electron() {
        let (_db, c) = db().await;
        // Formato de `taskManager.exportTasks` (com BOM do Bloco de notas).
        let file = "\u{feff}[{\"Id\":\"a1\",\"Name\":\"Diário\",\"CronExpression\":\"0 3 * * *\",\"ScriptPath\":\"C:\\\\b.cmd\",\"Arguments\":\"-Full  -Zip\",\"ScriptType\":\"bat\",\"ManagementMode\":\"nssm\",\"Enabled\":true}]";
        let r = import_tasks(&c, file).await.unwrap();
        assert_eq!((r.format, r.nssm.clone()), (SourceFormat::Electron, vec!["Diário".to_string()]));
        let t = &TaskRepo(&c).list().await.unwrap()[0];
        assert_ne!(t.id, "a1");
        assert_eq!(t.arguments, vec!["-Full", "-Zip"]);
        assert_eq!(t.script_kind, ScriptKind::Bat);
        assert!(!t.enabled);
    }

    fn backup_input() -> BackupProfileInput {
        serde_json::from_value(serde_json::json!({
            "name": "ERP", "engine": "mysql", "host": "db", "user": "root", "password": "Sénh@", "databases": ["erp"],
            "backupPath": "D:\\bk", "cronExpression": "0 2 * * *",
            "targets": [{"kind": "sftp", "host": "nas", "user": "u", "password": "Fé-segredo", "path": "/b", "hostKey": "SHA256:abc"}]
        }))
        .unwrap()
    }

    #[tokio::test]
    async fn perfil_de_backup_exporta_sem_senha_e_importa_desativado() {
        let (_db, c) = db().await;
        let p = BackupRepo(&c).create(backup_input()).await.unwrap();
        let (json, name) = export_backup_profile(&c, &p.id).await.unwrap();
        assert_eq!(name, "ERP");
        for secret in ["Sénh@", "Fé-segredo", p.password.as_str(), p.targets[0].password.as_str(), "assword", &p.id, &p.targets[0].id] {
            assert!(!json.contains(secret), "{secret} vazou: {json}");
        }

        // Um JSON montado à mão com senha não a injeta.
        let mut v: Value = serde_json::from_str(&json).unwrap();
        v["profile"]["password"] = "injetada".into();
        let r = import_backup_profile(&c, &v.to_string()).await.unwrap();
        assert_eq!((r.format, r.targets), (SourceFormat::Kyrios, 1));
        let got = BackupRepo(&c).get(&r.id).await.unwrap();
        assert_ne!(got.id, p.id);
        assert!(!got.enabled && got.password.is_empty() && got.targets[0].password.is_empty());
        assert_eq!(got.targets[0].host_key.as_deref(), Some("SHA256:abc"));
        assert_ne!(got.targets[0].id, p.targets[0].id);
    }

    #[tokio::test]
    async fn perfil_do_electron_entra_sem_as_senhas() {
        let (_db, c) = db().await;
        // `backupManager.exportProfile`: senha do banco mascarada, a do destino em claro.
        let file = r#"{"Id":"b1","Name":"ERP","Host":"db","User":"root","Password":"***","Databases":["--all-databases"],
          "BackupPath":"D:\\bk","ExtraArgs":"--single-transaction  --routines","CronExpression":"0 2 * * *","Enabled":true,
          "UploadTargets":[{"type":"ftp","url":"ftp://files:2121/bk","user":"u","password":"claro"}]}"#;
        let r = import_backup_profile(&c, file).await.unwrap();
        assert_eq!(r.format, SourceFormat::Electron);
        let got = BackupRepo(&c).get(&r.id).await.unwrap();
        assert!(got.password.is_empty() && got.targets[0].password.is_empty());
        assert_eq!((got.targets[0].host.as_str(), got.targets[0].port, got.targets[0].path.as_str()), ("files", Some(2121), "/bk"));
        assert_eq!(got.databases, vec!["*"]);
        assert_eq!(got.extra_args, vec!["--single-transaction", "--routines"]);

        assert!(import_backup_profile(&c, r#"{"Name":"x","CronExpression":"nunca"}"#).await.is_err(), "validação do formulário vale");
        assert!(import_backup_profile(&c, "[1,2]").await.is_err());
    }

    #[test]
    fn historico_em_csv_neutraliza_formulas() {
        let e = HistoryEntry {
            id: "h".into(),
            task_id: "t".into(),
            task_name: "=cmd|' /C calc'!A0".into(),
            started_at: Utc::now(),
            duration_ms: 10,
            status: RunStatus::Error,
            exit_code: Some(2),
            message: "disse \"oi\"".into(),
            stdout: String::new(),
            stderr: String::new(),
        };
        let csv = render_history(std::slice::from_ref(&e), HistoryFormat::Csv).unwrap();
        assert!(csv.contains("\"'=cmd|' /C calc'!A0\""), "{csv}");
        assert!(csv.contains("\"disse \"\"oi\"\"\""));
        assert!(csv.contains(",\"error\",\"10\",\"2\","));
        let json = render_history(&[e], HistoryFormat::Json).unwrap();
        assert!(json.contains("\"taskName\""));
    }
}
