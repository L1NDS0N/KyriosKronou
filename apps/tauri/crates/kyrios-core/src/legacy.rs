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
//! - Perfis de backup e seus destinos de upload entram com as senhas cifradas.
//! - O que esta versão ainda não executa (sincronismo, retenção) é contado no relatório, para a UI avisar em vez de sumir calado.

use std::path::Path;

use chrono::{DateTime, Utc};
use libsql::{params, Connection};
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
    #[serde(default)]
    pub backups_imported: u32,
    #[serde(default)]
    pub backup_history_imported: u32,
    /// Perfis em modo NSSM: entram desativados (mesmo motivo das tarefas).
    #[serde(default)]
    pub backups_nssm: Vec<String>,
    /// Perfis com destinos de upload importados (chave SFTP será fixada na
    /// primeira conexão; FTP continua sem TLS como era).
    #[serde(default)]
    pub backups_with_uploads: Vec<String>,
    #[serde(default)]
    pub retention_imported: u32,
    #[serde(default)]
    pub retention_history_imported: u32,
    /// Perfis cuja política ou cron esta versão recusa: entram desativados
    /// em vez de apagar arquivos com uma interpretação diferente da de antes.
    #[serde(default)]
    pub retention_disabled: Vec<String>,
    #[serde(default)]
    pub syncs_imported: u32,
    #[serde(default)]
    pub sync_history_imported: u32,
    /// Perfis que esta versão recusa (caminho inexistente nesta máquina,
    /// destino dentro da origem, cron inválido...): entram desativados.
    #[serde(default)]
    pub syncs_disabled: Vec<String>,
    /// Espelho para FTP/SFTP: entram com ele desligado (ver `import_syncs`).
    #[serde(default)]
    pub syncs_mirror_off: Vec<String>,
    /// Arquivos do Electron que não puderam ser lidos por inteiro.
    #[serde(default)]
    pub files_damaged: Vec<String>,
    /// Obsoleto: o vigia foi portado. Mantido para relatórios já gravados.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub syncs_watch: Vec<String>,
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

/// Texto de um JSON do Electron. Ausente = `None`. Qualquer outro erro
/// (arquivo aberto, permissão) sobe: o marcador não é gravado e a próxima
/// abertura tenta de novo, em vez de dar os dados por inexistentes para sempre.
fn read_text(path: &Path) -> Result<Option<String>> {
    match std::fs::read(path) {
        Ok(b) => Ok(Some(String::from_utf8_lossy(&b).trim_start_matches('\u{feff}').to_string())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => {
            tracing::error!(file = %path.display(), "arquivo do Electron ilegível: {e}");
            Err(e.into())
        }
    }
}

/// Itens de um JSON do Electron. Um item ruim não derruba os outros, mas o
/// arquivo entra em `damaged`: a tela avisa em vez de a tarefa sumir calada.
fn read_array<T: for<'de> Deserialize<'de>>(path: &Path, damaged: &mut Vec<String>) -> Result<Vec<T>> {
    let Some(text) = read_text(path)? else { return Ok(vec![]) };
    // Vazio de verdade é o que o Electron deixa antes do primeiro cadastro.
    if text.trim().is_empty() {
        return Ok(vec![]);
    }
    let items = match serde_json::from_str(&text) {
        Ok(serde_json::Value::Array(items)) => items,
        _ => vec![serde_json::Value::Null],
    };
    let total = items.len();
    let out: Vec<T> = items.into_iter().filter_map(|v| serde_json::from_value(v).ok()).collect();
    if out.len() < total {
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        tracing::error!(file = %path.display(), read = out.len(), total, "arquivo do Electron danificado; importado só o que deu para ler");
        damaged.push(name);
    }
    Ok(out)
}

/// Configurações gerais do Electron (`profiles/default.json`).
pub fn electron_settings(config_dir: &Path) -> Result<serde_json::Value> {
    let path = config_dir.join("profiles").join("default.json");
    Ok(read_text(&path)?.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default())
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
    // Marcador próprio: a tabela chegou depois, e bancos que já importaram o
    // resto também precisam trazer os dispositivos autorizados.
    // Falha num deles não segura as tarefas e os backups: sem o marcador, ele
    // tenta de novo na próxima abertura.
    let extras = [
        import_network_devices(conn, config_dir).await.err(),
        import_network_instances(conn, config_dir).await.err(),
        import_backup_tools(conn, config_dir).await.err(),
    ];
    for e in extras.into_iter().flatten() {
        tracing::error!("importação das configurações do Electron: {e}");
    }
    let tx = crate::db::transaction(conn).await?;
    {
        let mut rows = tx.query("SELECT 1 FROM app_meta WHERE key = ?1", params![MARKER]).await?;
        if rows.next().await?.is_some() {
            return Ok(None); // drop da tx = rollback
        }
    }

    let mut rep = ImportReport {
        ..Default::default()
    };

    for t in read_array::<LegacyTask>(&config_dir.join("tasks.json"), &mut rep.files_damaged)? {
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

    let mut history = read_array::<LegacyHistory>(&config_dir.join("history.json"), &mut rep.files_damaged)?;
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

    import_backups(&tx, config_dir, &mut rep).await?;
    import_retention(&tx, config_dir, &mut rep).await?;
    import_syncs(&tx, config_dir, &mut rep).await?;

    tx.execute("INSERT INTO app_meta (key, value) VALUES (?1, ?2)", params![MARKER, serde_json::to_string(&rep)?]).await?;
    tx.commit().await?;
    Ok(Some(rep))
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct LegacyBackupProfile {
    id: Option<String>,
    name: Option<String>,
    description: Option<String>,
    engine: Option<String>,
    host: Option<String>,
    port: Option<u16>,
    user: Option<String>,
    password: Option<String>,
    #[serde(default)]
    databases: Vec<String>,
    backup_path: Option<String>,
    naming_pattern: Option<String>,
    compression: Option<String>,
    compression_level: Option<u8>,
    extra_args: Option<String>,
    backup_format: Option<String>,
    encrypt: Option<bool>,
    cron_expression: Option<String>,
    enabled: Option<bool>,
    management_mode: Option<String>,
    #[serde(default)]
    upload_targets: serde_json::Value,
    created_at: Option<String>,
    updated_at: Option<String>,
    last_run: Option<String>,
    last_status: Option<String>,
    keep_local: Option<bool>,
}

/// Destino de upload como o `backupManager.js` grava (camelCase, ao
/// contrário do resto do JSON).
#[derive(Deserialize, Default)]
#[serde(default)]
struct LegacyTarget {
    #[serde(rename = "type")]
    kind: String,
    host: Option<String>,
    port: Option<serde_json::Value>,
    user: Option<String>,
    password: Option<String>,
    path: Option<String>,
    url: Option<String>,
}

/// `ftp://host:21/pasta` → (host, porta, pasta). Perfis antigos só tinham `url`.
fn split_url(url: &str) -> (String, Option<u16>, String) {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let (hostport, path) = rest.split_once('/').map_or((rest, ""), |(h, p)| (h, p));
    let (host, port) = hostport.rsplit_once(':').and_then(|(h, p)| p.parse().ok().map(|p| (h, Some(p)))).unwrap_or((hostport, None));
    (host.to_string(), port, if path.is_empty() { String::new() } else { format!("/{path}") })
}

fn convert_target(t: LegacyTarget) -> Result<Option<crate::backup::upload::UploadTarget>> {
    use crate::backup::upload::{TargetKind, UploadTarget};
    let kind = match t.kind.to_ascii_lowercase().as_str() {
        "ftp" => TargetKind::Ftp,
        "sftp" => TargetKind::Sftp,
        "smb" | "nas" | "network" => TargetKind::Smb,
        _ => return Ok(None),
    };
    // O Electron aceitava porta como número ou texto (`parseInt(target.port)`).
    let port = t.port.as_ref().and_then(|v| v.as_u64().or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))).map(|p| p as u16);
    let (mut host, mut port, mut path) = (t.host.unwrap_or_default(), port, t.path.unwrap_or_default());
    if kind == TargetKind::Smb {
        if path.trim().is_empty() {
            path = t.url.unwrap_or_default();
        }
        host.clear();
    } else if host.trim().is_empty() {
        if let Some(url) = t.url.filter(|u| !u.trim().is_empty()) {
            let (h, p, dir) = split_url(url.trim());
            host = h;
            port = port.or(p);
            if path.trim().is_empty() {
                path = dir;
            }
        }
    }
    let password = crate::secrets::protect(&t.password.unwrap_or_default())?;
    Ok(Some(UploadTarget {
        id: uuid::Uuid::new_v4().to_string(),
        kind,
        host: host.trim().into(),
        port,
        user: t.user.unwrap_or_default().trim().into(),
        has_password: !password.is_empty(),
        password,
        path: path.trim().into(),
        // O Electron só fazia FTP sem TLS; ligar aqui quebraria o servidor.
        tls: false,
        // Fixada na primeira conexão (o Electron nunca verificou a chave).
        host_key: None,
        enabled: true,
    }))
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct LegacyBackupRun {
    id: Option<String>,
    profile_id: Option<String>,
    profile_name: Option<String>,
    timestamp: Option<String>,
    status: Option<String>,
    duration: Option<String>,
    total_size: Option<u64>,
    #[serde(default)]
    results: Vec<serde_json::Value>,
}

/// Perfis de backup do Electron. A senha estava em claro no JSON; aqui entra
/// cifrada. O JSON continua lá (veja o cabeçalho do módulo).
#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct LegacyRetentionProfile {
    id: Option<String>,
    name: Option<String>,
    description: Option<String>,
    folder_path: Option<String>,
    cron_expression: Option<String>,
    enabled: Option<bool>,
    #[serde(default)]
    retention: serde_json::Value,
    created_at: Option<String>,
    last_run: Option<String>,
    last_status: Option<String>,
    #[serde(default)]
    history: Vec<LegacyRetentionHistory>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct LegacyRetentionHistory {
    timestamp: Option<String>,
    status: Option<String>,
    deleted: Option<usize>,
    freed: Option<u64>,
    planned: Option<usize>,
    error: Option<String>,
}

/// A política do Electron é o mesmo conjunto de campos em PascalCase, com
/// dois nomes diferentes. Campo ausente pega o padrão, como lá.
fn convert_policy(v: &serde_json::Value) -> Option<crate::retention::policy::Policy> {
    let obj = v.as_object()?;
    let mut out = serde_json::Map::new();
    for (k, val) in obj {
        let key = match k.as_str() {
            "DatePatternRegex" => "datePattern".to_string(),
            "FileExtensions" => "extensions".to_string(),
            other => {
                let mut c = other.chars();
                c.next().map(|f| f.to_lowercase().collect::<String>() + c.as_str()).unwrap_or_default()
            }
        };
        out.insert(key, val.clone());
    }
    serde_json::from_value(serde_json::Value::Object(out)).ok()
}

fn legacy_retention_status(s: Option<&str>) -> String {
    match s {
        Some("Success") => "success",
        Some("Partial") => "partial",
        _ => "error",
    }
    .into()
}

async fn import_retention(tx: &libsql::Transaction, config_dir: &Path, rep: &mut ImportReport) -> Result<()> {
    use crate::retention::policy::{compile, Policy};
    use crate::retention::repo::{RetentionProfile, RetentionRun};

    for r in read_array::<LegacyRetentionProfile>(&config_dir.join("retention-profiles.json"), &mut rep.files_damaged)? {
        let (Some(name), Some(folder)) = (r.name.map(|n| n.trim().to_string()).filter(|n| !n.is_empty()), r.folder_path.filter(|f| !f.trim().is_empty())) else {
            rep.pending_retention_profiles += 1;
            continue;
        };
        let raw_cron = r.cron_expression.unwrap_or_else(|| "0 3 * * *".into());
        let converted = convert_policy(&r.retention);
        let valid = converted.as_ref().is_some_and(|p| compile(p).is_ok()) && CronSchedule::parse(&raw_cron).is_ok();
        let mut enabled = r.enabled.unwrap_or(true);
        if !valid {
            rep.retention_disabled.push(name.clone());
            enabled = false;
        }
        let created = parse_time(r.created_at.as_deref());
        let p = RetentionProfile {
            id: r.id.filter(|s| !s.is_empty()).unwrap_or_else(|| uuid::Uuid::new_v4().to_string()),
            name: name.clone(),
            description: r.description.unwrap_or_default(),
            folder_path: folder.trim().into(),
            policy: converted.unwrap_or_else(|| Policy { enabled: false, ..Default::default() }),
            cron_expression: raw_cron.split_whitespace().collect::<Vec<_>>().join(" "),
            enabled,
            created_at: created,
            updated_at: created,
            last_run: r.last_run.as_deref().map(|t| parse_time(Some(t))),
            last_status: r.last_status.as_deref().map(|s| legacy_retention_status(Some(s))),
        };
        let n = tx
            .execute(
                "INSERT OR IGNORE INTO retention_profiles (id, name, enabled, cron_expression, data, last_run, last_status) VALUES (?1,?2,?3,?4,?5,?6,?7)",
                params![p.id.clone(), p.name.clone(), p.enabled as i64, p.cron_expression.clone(), serde_json::to_string(&p)?, p.last_run.map(|d| d.to_rfc3339()), p.last_status.clone()],
            )
            .await?;
        rep.retention_imported += n as u32;
        for h in r.history {
            let run = RetentionRun {
                id: uuid::Uuid::new_v4().to_string(),
                profile_id: p.id.clone(),
                profile_name: p.name.clone(),
                folder_path: p.folder_path.clone(),
                started_at: parse_time(h.timestamp.as_deref()),
                duration_ms: 0,
                status: legacy_retention_status(h.status.as_deref()),
                deleted: h.deleted.unwrap_or(0),
                freed: h.freed.unwrap_or(0),
                planned: h.planned.unwrap_or(0),
                failed: vec![],
                removed: vec![],
                removed_truncated: false,
                error: h.error,
            };
            let n = tx
                .execute(
                    "INSERT OR IGNORE INTO retention_history (id, profile_id, profile_name, started_at, status, data) VALUES (?1,?2,?3,?4,?5,?6)",
                    params![run.id.clone(), run.profile_id.clone(), run.profile_name.clone(), run.started_at.to_rfc3339(), run.status.clone(), serde_json::to_string(&run)?],
                )
                .await?;
            rep.retention_history_imported += n as u32;
        }
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct LegacySync {
    id: Option<String>,
    name: Option<String>,
    description: Option<String>,
    source_path: Option<String>,
    engine: Option<String>,
    dest_path: Option<String>,
    host: Option<String>,
    #[serde(default, deserialize_with = "port_any")]
    port: Option<u16>,
    user: Option<String>,
    password: Option<String>,
    mode: Option<String>,
    mirror: Option<bool>,
    #[serde(default)]
    excludes: Vec<String>,
    #[serde(default)]
    retention: serde_json::Value,
    cron_expression: Option<String>,
    enabled: Option<bool>,
    watch_enabled: Option<bool>,
    #[serde(default, deserialize_with = "port_any_u64")]
    watch_debounce_ms: Option<u64>,
    trigger_task_id: Option<String>,
    trigger_on_failure: Option<bool>,
    created_at: Option<String>,
    last_run: Option<String>,
    last_status: Option<String>,
}

/// O Electron gravava a porta como número ou como texto do formulário.
fn port_any<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Option<u16>, D::Error> {
    Ok(match serde_json::Value::deserialize(d)? {
        serde_json::Value::Number(n) => n.as_u64().and_then(|n| u16::try_from(n).ok()),
        serde_json::Value::String(s) => s.trim().parse().ok(),
        _ => None,
    })
}

fn port_any_u64<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Option<u64>, D::Error> {
    Ok(match serde_json::Value::deserialize(d)? {
        serde_json::Value::Number(n) => n.as_u64(),
        serde_json::Value::String(s) => s.trim().parse().ok(),
        _ => None,
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct LegacySyncHistory {
    id: Option<String>,
    profile_id: Option<String>,
    profile_name: Option<String>,
    timestamp: Option<String>,
    status: Option<String>,
    duration: Option<String>,
    copied: Option<usize>,
    deleted: Option<usize>,
    total_source: Option<usize>,
    message: Option<String>,
    retention_deleted: Option<usize>,
}

async fn import_syncs(tx: &libsql::Transaction, config_dir: &Path, rep: &mut ImportReport) -> Result<()> {
    use crate::sync::repo::check_paths;
    use crate::sync::{Destination, EngineKind, Mode, SyncProfile, SyncRun};

    let mut names = std::collections::HashMap::new();
    for l in read_array::<LegacySync>(&config_dir.join("sync-profiles.json"), &mut rep.files_damaged)? {
        let (Some(name), Some(source)) = (l.name.map(|n| n.trim().to_string()).filter(|n| !n.is_empty()), l.source_path.filter(|p| !p.trim().is_empty())) else {
            rep.pending_sync_profiles += 1;
            continue;
        };
        let engine = EngineKind::parse(l.engine.as_deref().unwrap_or("local"));
        let dest = Destination {
            engine,
            path: l.dest_path.unwrap_or_default().trim().into(),
            host: if engine.is_fs() { String::new() } else { l.host.unwrap_or_default().trim().into() },
            port: l.port.filter(|_| !engine.is_fs()),
            user: l.user.unwrap_or_default().trim().into(),
            // O FTP do Electron era sempre sem TLS; continua assim até a
            // pessoa ligar o FTPS na tela.
            tls: false,
            host_key: None,
        };
        let retention = convert_policy(&l.retention).unwrap_or_default();
        let raw_cron = l.cron_expression.unwrap_or_default().split_whitespace().collect::<Vec<_>>().join(" ");
        let source = source.trim().to_string();
        let valid = crate::retention::fs::validate_folder(&source).is_ok()
            && check_paths(&source, &dest).is_ok()
            && (raw_cron.is_empty() || CronSchedule::parse(&raw_cron).is_ok())
            && (!retention.enabled || crate::retention::policy::compile(&retention).is_ok());
        // O Electron listava o destino pelo disco local: para FTP/SFTP o
        // espelho nunca apagou nada. Aqui ele funciona, e ligado apagaria na
        // primeira execução tudo o que o servidor guardou esse tempo todo.
        let mut mirror = l.mirror.unwrap_or(true);
        if mirror && !engine.is_fs() {
            rep.syncs_mirror_off.push(name.clone());
            mirror = false;
        }
        let mut enabled = l.enabled.unwrap_or(true);
        if !valid {
            rep.syncs_disabled.push(name.clone());
            enabled = false;
        }
        let password = match l.password.filter(|p| !p.is_empty()) {
            Some(p) => crate::secrets::protect(&p)?,
            None => String::new(),
        };
        let created = parse_time(l.created_at.as_deref());
        let p = SyncProfile {
            id: l.id.filter(|s| !s.is_empty()).unwrap_or_else(|| uuid::Uuid::new_v4().to_string()),
            name: name.clone(),
            description: l.description.unwrap_or_default(),
            source_path: source,
            dest,
            has_password: !password.is_empty(),
            password,
            mode: if l.mode.as_deref() == Some("full") { Mode::Full } else { Mode::Incremental },
            mirror,
            excludes: l.excludes.into_iter().map(|e| e.trim().to_string()).filter(|e| !e.is_empty()).collect(),
            retention,
            cron_expression: raw_cron,
            trigger_task_id: l.trigger_task_id.filter(|t| !t.is_empty()),
            trigger_on_failure: l.trigger_on_failure.unwrap_or(false),
            watch_enabled: l.watch_enabled.unwrap_or(false),
            watch_debounce_ms: l.watch_debounce_ms.unwrap_or(crate::sync::watch::DEFAULT_DEBOUNCE_MS).clamp(crate::sync::watch::MIN_DEBOUNCE_MS, crate::sync::watch::MAX_DEBOUNCE_MS),
            enabled,
            created_at: created,
            updated_at: created,
            last_run: l.last_run.as_deref().map(|t| parse_time(Some(t))),
            last_status: l.last_status.as_deref().map(|s| legacy_retention_status(Some(s))),
        };
        let n = tx
            .execute(
                "INSERT OR IGNORE INTO sync_profiles (id, name, enabled, cron_expression, trigger_task_id, data, password, last_run, last_status) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)",
                params![p.id.clone(), p.name.clone(), p.enabled as i64, p.cron_expression.clone(), p.trigger_task_id.clone(), serde_json::to_string(&p)?, p.password.clone(), p.last_run.map(|d| d.to_rfc3339()), p.last_status.clone()],
            )
            .await?;
        rep.syncs_imported += n as u32;
        names.insert(p.id.clone(), p.dest.label());
    }

    for h in read_array::<LegacySyncHistory>(&config_dir.join("sync-history.json"), &mut rep.files_damaged)?.into_iter().take(crate::sync::repo::HISTORY_KEEP as usize) {
        let profile_id = h.profile_id.unwrap_or_default();
        let status = legacy_retention_status(h.status.as_deref());
        let run = SyncRun {
            id: h.id.filter(|s| !s.is_empty()).unwrap_or_else(|| uuid::Uuid::new_v4().to_string()),
            dest: names.get(&profile_id).cloned().unwrap_or_default(),
            profile_id,
            profile_name: h.profile_name.unwrap_or_default(),
            started_at: parse_time(h.timestamp.as_deref()),
            // "12.3s" no Electron.
            duration_ms: h.duration.as_deref().and_then(|d| d.trim_end_matches('s').parse::<f64>().ok()).map_or(0, |s| (s * 1000.0) as u64),
            trigger: "schedule".into(),
            error: (status == "error").then(|| h.message.clone().unwrap_or_default()).filter(|m| !m.is_empty()),
            status,
            copied: h.copied.unwrap_or(0),
            copied_bytes: 0,
            deleted: h.deleted.unwrap_or(0),
            skipped: 0,
            total_source: h.total_source.unwrap_or(0),
            failed: vec![],
            failed_truncated: false,
            retention_deleted: h.retention_deleted.unwrap_or(0),
            retention_freed: 0,
            retention_error: None,
        };
        let n = tx
            .execute(
                "INSERT OR IGNORE INTO sync_history (id, profile_id, profile_name, started_at, status, data) VALUES (?1,?2,?3,?4,?5,?6)",
                params![run.id.clone(), run.profile_id.clone(), run.profile_name.clone(), run.started_at.to_rfc3339(), run.status.clone(), serde_json::to_string(&run)?],
            )
            .await?;
        rep.sync_history_imported += n as u32;
    }
    Ok(())
}

async fn import_backups(tx: &libsql::Transaction, config_dir: &Path, rep: &mut ImportReport) -> Result<()> {
    use crate::backup::{BackupProfile, BackupRun, BackupStatus, Compression, DbResult, Engine, SqlServerFormat, ALL_DATABASES, DEFAULT_NAMING, DEFAULT_TIMEOUT_SECS as BK_TIMEOUT};

    for b in read_array::<LegacyBackupProfile>(&config_dir.join("backup-profiles.json"), &mut rep.files_damaged)? {
        let Some(name) = b.name.map(|n| n.trim().to_string()).filter(|n| !n.is_empty()) else {
            rep.pending_backup_profiles += 1;
            continue;
        };
        let engine = Engine::parse(b.engine.as_deref().unwrap_or("mysql"));
        let databases: Vec<String> = b.databases.iter().map(|d| if d == "--all-databases" { ALL_DATABASES.to_string() } else { d.trim().to_string() }).filter(|d| !d.is_empty()).collect();
        let raw_cron = b.cron_expression.unwrap_or_else(|| "0 2 * * *".into());
        let cron_ok = CronSchedule::parse(&raw_cron).is_ok();
        let nssm = b.management_mode.as_deref() == Some("nssm");
        let targets = match serde_json::from_value::<Vec<LegacyTarget>>(b.upload_targets.clone()) {
            Ok(list) => list.into_iter().map(convert_target).collect::<Result<Vec<_>>>()?.into_iter().flatten().collect(),
            Err(_) => vec![],
        };
        let uploads = targets.len();
        if nssm {
            rep.backups_nssm.push(name.clone());
        }
        if uploads > 0 {
            rep.backups_with_uploads.push(name.clone());
        }
        let p = BackupProfile {
            id: b.id.filter(|s| !s.is_empty()).unwrap_or_else(|| uuid::Uuid::new_v4().to_string()),
            name: name.clone(),
            description: b.description.unwrap_or_default(),
            engine,
            host: b.host.unwrap_or_else(|| "localhost".into()),
            port: b.port.unwrap_or(engine.default_port()),
            user: b.user.unwrap_or_default(),
            password: crate::secrets::protect(&b.password.unwrap_or_default())?,
            databases,
            backup_path: b.backup_path.unwrap_or_default(),
            naming_pattern: b.naming_pattern.filter(|s| !s.trim().is_empty()).unwrap_or_else(|| DEFAULT_NAMING.into()),
            compression: Compression::parse(b.compression.as_deref().unwrap_or("none")),
            compression_level: b.compression_level.unwrap_or(5).clamp(1, 9),
            // Mesmo corte do Electron (`split(/\s+/)`).
            extra_args: b.extra_args.unwrap_or_default().split_whitespace().map(String::from).collect(),
            sqlserver_format: if b.backup_format.as_deref().is_some_and(|f| f.eq_ignore_ascii_case("bacpac")) { SqlServerFormat::Bacpac } else { SqlServerFormat::Bak },
            encrypt: b.encrypt != Some(false),
            enabled: b.enabled.unwrap_or(true) && !nssm && cron_ok,
            cron_expression: raw_cron,
            timeout_secs: BK_TIMEOUT,
            targets,
            keep_local: b.keep_local != Some(false),
            created_at: parse_time(b.created_at.as_deref()),
            updated_at: parse_time(b.updated_at.as_deref()),
            last_run: b.last_run.as_deref().map(|t| parse_time(Some(t))),
            last_status: b.last_status.map(|s| s.to_ascii_lowercase()),
        };
        let n = tx
            .execute(
                "INSERT OR IGNORE INTO backup_profiles (id, name, enabled, cron_expression, data, password, last_run, last_status) VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
                params![p.id.clone(), p.name.clone(), p.enabled as i64, p.cron_expression.clone(), crate::backup::repo::profile_json(&p)?, p.password.clone(), p.last_run.map(|d| d.to_rfc3339()), p.last_status.clone()],
            )
            .await?;
        if n > 0 {
            for (i, t) in p.targets.iter().enumerate() {
                tx.execute(
                    "INSERT INTO backup_targets (id, profile_id, position, data, password) VALUES (?1,?2,?3,?4,?5)",
                    params![t.id.clone(), p.id.clone(), i as i64, serde_json::to_string(t)?, t.password.clone()],
                )
                .await?;
            }
        }
        rep.backups_imported += n as u32;
    }

    for h in read_array::<LegacyBackupRun>(&config_dir.join("backup-history.json"), &mut rep.files_damaged)? {
        let results: Vec<DbResult> = h
            .results
            .iter()
            .map(|r| {
                let s = |k: &str| r.get(k).and_then(|v| v.as_str()).unwrap_or_default().to_string();
                let path = s("filePath");
                DbResult { database: s("database"), success: r.get("success").and_then(|v| v.as_bool()).unwrap_or(false), message: s("message"), file_path: (!path.is_empty()).then_some(path), size: r.get("size").and_then(|v| v.as_u64()).unwrap_or(0), remote_only: r.get("remoteOnly").and_then(|v| v.as_bool()).unwrap_or(false), uploads: vec![] }
            })
            .collect();
        let run = BackupRun {
            id: h.id.filter(|s| !s.is_empty()).unwrap_or_else(|| uuid::Uuid::new_v4().to_string()),
            profile_id: h.profile_id.unwrap_or_default(),
            profile_name: h.profile_name.unwrap_or_default(),
            started_at: parse_time(h.timestamp.as_deref()),
            duration_ms: parse_duration_ms(h.duration.as_deref()),
            status: BackupStatus::parse(&h.status.unwrap_or_default().to_ascii_lowercase()),
            total_size: h.total_size.unwrap_or(0),
            results,
            learned_host_keys: vec![],
        };
        let n = tx
            .execute(
                "INSERT OR IGNORE INTO backup_history (id, profile_id, profile_name, started_at, duration_ms, status, total_size, results) VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
                params![run.id.clone(), run.profile_id.clone(), run.profile_name.clone(), run.started_at.to_rfc3339(), run.duration_ms as i64, run.status.as_str(), run.total_size as i64, serde_json::to_string(&run.results)?],
            )
            .await?;
        rep.backup_history_imported += n as u32;
    }
    Ok(())
}

/// Tarefa no formato do Electron (`tasks.json` e o "Exportar" de lá) como
/// entrada da UI, para a importação por arquivo passar pela mesma validação
/// do formulário. `None` se não for um objeto de tarefa; o booleano diz se
/// ela rodava como serviço NSSM próprio.
pub(crate) fn electron_task_input(v: serde_json::Value) -> Option<(crate::model::TaskInput, bool)> {
    let t: LegacyTask = serde_json::from_value(v).ok()?;
    let script = t.script_path.unwrap_or_default();
    let kind = match t.script_type.as_deref().map(str::to_ascii_lowercase).as_deref() {
        Some("ps1") => ScriptKind::Ps1,
        Some("bat") | Some("cmd") => ScriptKind::Bat,
        _ => ScriptKind::from_path(&script),
    };
    let input = crate::model::TaskInput {
        name: t.name.unwrap_or_default(),
        cron_expression: t.cron_expression.unwrap_or_default(),
        script_kind: Some(kind),
        script_path: script,
        // Mesmo corte do Electron (`split(/\s+/)`): argumentos de antes.
        arguments: t.arguments.unwrap_or_default().split_whitespace().map(String::from).collect(),
        working_directory: t.working_directory,
        description: t.description.unwrap_or_default(),
        enabled: t.enabled.unwrap_or(true),
        timeout_secs: None,
    };
    Some((input, t.management_mode.as_deref() == Some("nssm")))
}

/// Perfil de backup no formato do Electron (o "Exportar perfil" de lá) como
/// entrada da UI. Senhas ficam de fora: a do banco vinha mascarada (`***`)
/// e a dos destinos não deve viajar em arquivo.
pub(crate) fn electron_backup_input(v: serde_json::Value) -> Option<crate::backup::BackupProfileInput> {
    use crate::backup::{BackupProfileInput, Compression, Engine, SqlServerFormat, TargetInput, ALL_DATABASES};
    let b: LegacyBackupProfile = serde_json::from_value(v).ok()?;
    let engine = Engine::parse(b.engine.as_deref().unwrap_or("mysql"));
    let targets = serde_json::from_value::<Vec<LegacyTarget>>(b.upload_targets).unwrap_or_default();
    let targets = targets
        .into_iter()
        .filter_map(|t| convert_target(LegacyTarget { password: None, ..t }).ok().flatten())
        .map(|t| TargetInput { id: None, kind: t.kind, host: t.host, port: t.port, user: t.user, password: None, path: t.path, tls: t.tls, host_key: None, enabled: t.enabled })
        .collect();
    Some(BackupProfileInput {
        name: b.name.unwrap_or_default(),
        description: b.description.unwrap_or_default(),
        engine,
        host: b.host.unwrap_or_else(|| "localhost".into()),
        port: b.port,
        user: b.user.unwrap_or_default(),
        password: None,
        databases: b.databases.iter().map(|d| if d == "--all-databases" { ALL_DATABASES.to_string() } else { d.clone() }).collect(),
        backup_path: b.backup_path.unwrap_or_default(),
        naming_pattern: b.naming_pattern,
        compression: Compression::parse(b.compression.as_deref().unwrap_or("none")),
        compression_level: b.compression_level,
        extra_args: b.extra_args.map(|a| a.split_whitespace().map(String::from).collect()),
        sqlserver_format: if b.backup_format.as_deref().is_some_and(|f| f.eq_ignore_ascii_case("bacpac")) { SqlServerFormat::Bacpac } else { SqlServerFormat::Bak },
        encrypt: b.encrypt != Some(false),
        cron_expression: b.cron_expression.unwrap_or_else(|| "0 2 * * *".into()),
        enabled: b.enabled.unwrap_or(true) && b.management_mode.as_deref() != Some("nssm"),
        timeout_secs: None,
        targets,
        keep_local: b.keep_local != Some(false),
    })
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

    const BACKUPS: &str = r#"[
      {"Id":"b1","Name":"ERP","Host":"db","Port":3306,"User":"root","Password":"Sénh@","Databases":["--all-databases"],
       "BackupPath":"D:\\bk","Compression":"zip","CompressionLevel":5,"ExtraArgs":"--single-transaction  --routines",
       "UploadTargets":[{"type":"ftp","url":"ftp://files.local:2121/bk","user":"u","password":"Fé"},
         {"type":"sftp","host":"s","port":"2222","user":"u","password":"p","path":"/b"},
         {"type":"nas","host":"nas","user":"d\\u","password":"p","path":"\\\\nas\\bk"},{"type":"dropbox"}],"KeepLocal":false,"KeepDays":7,"CronExpression":"0 2 * * *",
       "Enabled":true,"ManagementMode":"cronmaster","LastRun":null,"LastStatus":null},
      {"Id":"b2","Name":"SQL","Engine":"sqlserver","Host":"sql","User":"sa","Password":"p","Databases":["Vendas"],
       "BackupFormat":"bacpac","Encrypt":false,"CronExpression":"30 1 * * *","Enabled":true},
      {"Id":"b3","Name":"Via NSSM","Databases":["x"],"ManagementMode":"nssm","CronExpression":"0 2 * * *"},
      {"Id":"b4","Name":""}
    ]"#;
    const BACKUP_HISTORY: &str = r#"[
      {"Id":"bh1","ProfileId":"b1","ProfileName":"ERP","Timestamp":"2025-06-01T02:00:00.000Z","Status":"Partial","Duration":"12.3s",
       "TotalSize":42,"Results":[{"database":"erp","success":true,"size":42,"message":"","filePath":"D:\\bk\\erp.sql"}]}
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
        let (dir, db) = setup(&[("tasks.json", TASKS), ("history.json", HISTORY), ("backup-profiles.json", BACKUPS), ("backup-history.json", BACKUP_HISTORY), ("sync-profiles.json", "[{}]")]).await;
        let rep = import_once(db.conn(), &dir.path().join("config")).await.unwrap().unwrap();
        assert_eq!(rep.tasks_imported, 3);
        assert_eq!(rep.history_imported, 2);
        assert_eq!(rep.tasks_nssm, vec!["Serviço NSSM"]);
        assert_eq!(rep.tasks_invalid_cron, vec!["Cron estranho"]);
        assert_eq!((rep.pending_backup_profiles, rep.pending_sync_profiles, rep.pending_retention_profiles), (1, 1, 0), "sincronismo sem nome/origem fica pendente");
        assert_eq!((rep.backups_imported, rep.backup_history_imported), (3, 1));
        assert_eq!(rep.backups_nssm, vec!["Via NSSM"]);
        assert_eq!(rep.backups_with_uploads, vec!["ERP"]);
        let bk = crate::backup::repo::BackupRepo(db.conn());
        let erp = bk.get("b1").await.unwrap();
        assert!(erp.enabled);
        assert_eq!(erp.databases, vec!["*"]);
        assert_eq!(erp.extra_args, vec!["--single-transaction", "--routines"]);
        assert_eq!(erp.compression, crate::backup::Compression::Zip);
        assert!(!erp.password.contains("Sénh"), "senha do JSON entra cifrada");
        assert_eq!(crate::secrets::unprotect(&erp.password).unwrap(), "Sénh@");
        assert!(!erp.keep_local);
        let t = &erp.targets;
        assert_eq!(t.len(), 3, "tipo desconhecido é descartado");
        assert_eq!((t[0].host.as_str(), t[0].port, t[0].path.as_str(), t[0].tls), ("files.local", Some(2121), "/bk", false));
        assert_eq!(crate::secrets::unprotect(&t[0].password).unwrap(), "Fé");
        assert_eq!((t[1].port, t[1].host_key.as_deref()), (Some(2222), None));
        assert_eq!((t[2].kind, t[2].path.as_str(), t[2].host.as_str()), (crate::backup::upload::TargetKind::Smb, r"\\nas\bk", ""));
        let ss = bk.get("b2").await.unwrap();
        assert_eq!((ss.engine, ss.sqlserver_format, ss.encrypt, ss.port), (crate::backup::Engine::Sqlserver, crate::backup::SqlServerFormat::Bacpac, false, 1433));
        assert!(!bk.get("b3").await.unwrap().enabled);
        let h = bk.history(10).await.unwrap();
        assert_eq!((h[0].status, h[0].duration_ms, h[0].results[0].size), (crate::backup::BackupStatus::Partial, 12_300, 42));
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

    const RETENTION: &str = r#"[
      {"Id":"r1","Name":"Backups ERP","FolderPath":"D:\\Backups","CronExpression":"0  4 * * *","Enabled":true,
       "Retention":{"Enabled":true,"DateSource":"names","DatePatternRegex":"bk_(\\d{4})(\\d{2})(\\d{2})","FileExtensions":[".zip"],
                    "ByAge":true,"KeepDays":45,"ByWeekly":true,"WeeklyKeepWeeks":6,"MinKeep":2},
       "LastRun":"2026-01-02T04:00:00.000Z","LastStatus":"Partial",
       "History":[{"Timestamp":"2026-01-02T04:00:00.000Z","Status":"Partial","Deleted":3,"Freed":900,"Planned":4,"Failed":[{"file":"x"}]}]},
      {"Id":"r2","Name":"Sem critério","FolderPath":"D:\\Outro","Retention":{"Enabled":true}},
      {"Id":"r3","Name":"","FolderPath":"D:\\X"}
    ]"#;

    #[tokio::test]
    async fn importa_perfis_de_retencao_do_electron() {
        let (dir, db) = setup(&[("retention-profiles.json", RETENTION)]).await;
        let rep = import_once(db.conn(), &dir.path().join("config")).await.unwrap().unwrap();
        assert_eq!((rep.retention_imported, rep.retention_history_imported, rep.pending_retention_profiles), (2, 1, 1));
        assert_eq!(rep.retention_disabled, vec!["Sem critério"]);
        let repo = crate::retention::repo::RetentionRepo(db.conn());
        let p = repo.get("r1").await.unwrap();
        assert!(p.enabled);
        assert_eq!(p.cron_expression, "0 4 * * *");
        assert_eq!((p.policy.keep_days, p.policy.weekly_keep_weeks, p.policy.min_keep, p.policy.keep_count), (45, 6, 2, 10));
        assert_eq!(p.policy.date_pattern, r"bk_(\d{4})(\d{2})(\d{2})");
        assert_eq!(p.policy.date_source, crate::retention::policy::DateSource::Names);
        assert_eq!(p.policy.extensions.as_deref(), Some(&[".zip".to_string()][..]));
        assert_eq!(p.last_status.as_deref(), Some("partial"));
        assert!(!repo.get("r2").await.unwrap().enabled, "política sem critério não pode rodar");
        let h = repo.history(10).await.unwrap();
        assert_eq!((h[0].status.as_str(), h[0].deleted, h[0].freed, h[0].planned), ("partial", 3, 900, 4));
    }

    #[tokio::test]
    async fn importa_sincronismos_do_electron() {
        let src = tempfile::tempdir().unwrap();
        let dst = tempfile::tempdir().unwrap();
        let (s, d) = (src.path().display().to_string().replace('\\', "/"), dst.path().display().to_string().replace('\\', "/"));
        let profiles = format!(r#"[
          {{"Id":"s1","Name":"Docs","SourcePath":"{s}","Engine":"local","DestPath":"{d}","Mode":"incremental","Mirror":true,
            "Excludes":["*.tmp"," "],"CronExpression":"0  1 * * *","Enabled":true,"WatchEnabled":true,"TriggerTaskId":"t1",
            "Retention":{{"Enabled":true,"ByAge":true,"KeepDays":10,"DateSource":"names","FileExtensions":[".zip"],"Extensions":[".zip"]}}}},
          {{"Id":"s2","Name":"FTP","SourcePath":"{s}","Engine":"ftp","DestPath":"/bk","Host":"ftp.local","Port":"2121","User":"u","Password":"Fé"}},
          {{"Id":"s3","Name":"Dentro","SourcePath":"{s}","Engine":"local","DestPath":"{s}/sub"}}
        ]"#);
        let history = r#"[{"Id":"h1","ProfileId":"s1","ProfileName":"Docs","Timestamp":"2026-01-01T01:00:00Z","Status":"Success","Duration":"2.5s","Copied":3,"Deleted":1,"TotalSource":9}]"#;
        let (dir, db) = setup(&[("sync-profiles.json", &profiles), ("sync-history.json", history)]).await;
        let rep = import_once(db.conn(), &dir.path().join("config")).await.unwrap().unwrap();
        assert_eq!((rep.syncs_imported, rep.sync_history_imported, rep.pending_sync_profiles), (3, 1, 0));
        assert_eq!(rep.syncs_disabled, vec!["Dentro"]);
        assert!(rep.syncs_watch.is_empty(), "vigia portado: nada a avisar");
        let repo = crate::sync::SyncRepo(db.conn());
        let p = repo.get("s1").await.unwrap();
        assert!(p.enabled && p.mirror && p.watch_enabled);
        assert_eq!(p.watch_debounce_ms, 1500);
        assert_eq!((p.cron_expression.as_str(), p.excludes.clone(), p.trigger_task_id.as_deref()), ("0 1 * * *", vec!["*.tmp".to_string()], Some("t1")));
        assert_eq!((p.retention.keep_days, p.retention.extensions.clone()), (10, Some(vec![".zip".to_string()])));
        let f = repo.get("s2").await.unwrap();
        assert_eq!((f.dest.engine, f.dest.port, f.dest.host.as_str()), (crate::sync::EngineKind::Ftp, Some(2121), "ftp.local"));
        assert!(!f.mirror && f.enabled, "o espelho do Electron nunca apagou nada em FTP");
        assert_eq!(rep.syncs_mirror_off, vec!["FTP"]);
        assert_eq!(crate::secrets::unprotect(&f.password).unwrap(), "Fé");
        assert!(!serde_json::to_string(&f).unwrap().contains("Fé"));
        assert!(!repo.get("s3").await.unwrap().enabled, "destino dentro da origem nunca roda");
        let h = repo.history(5).await.unwrap();
        assert_eq!((h[0].status.as_str(), h[0].duration_ms, h[0].copied, h[0].dest.as_str()), ("success", 2500, 3, d.as_str()));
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

    /// Arquivo ilegível agora não é arquivo inexistente: antes o marcador era
    /// gravado e as tarefas nunca mais eram importadas.
    #[tokio::test]
    async fn arquivo_ilegivel_tenta_de_novo_e_danificado_e_avisado() {
        let (dir, db) = setup(&[("tasks.json", TASKS), ("sync-profiles.json", "[{\"Id\":"), ("backup-history.json", "")]).await;
        let cfg = dir.path().join("config");
        // Uma pasta no lugar do arquivo: existe, mas não dá para ler.
        std::fs::create_dir(cfg.join("history.json")).unwrap();
        assert!(import_once(db.conn(), &cfg).await.is_err());
        assert!(TaskRepo(db.conn()).list().await.unwrap().is_empty(), "nada pela metade");
        std::fs::remove_dir(cfg.join("history.json")).unwrap();
        let rep = import_once(db.conn(), &cfg).await.unwrap().unwrap();
        assert_eq!((rep.tasks_imported, rep.files_damaged), (3, vec!["tasks.json".to_string(), "sync-profiles.json".into()]), "tasks.json tem um item inválido");
    }

    #[tokio::test]
    async fn instalacao_nova_sem_electron() {
        let (dir, db) = setup(&[]).await;
        let rep = import_once(db.conn(), &dir.path().join("config")).await.unwrap().unwrap();
        assert_eq!(rep, ImportReport::default());
        assert!(import_once(db.conn(), &dir.path().join("config")).await.unwrap().is_none());
    }
}

const DEVICES_MARKER: &str = "legacy_syncthing_devices";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LegacyDeviceAuth {
    #[serde(rename = "deviceID")]
    device_id: Option<String>,
    github_id: Option<serde_json::Value>,
    github_login: Option<String>,
    name: Option<String>,
    authorized_by: Option<String>,
    authorized_at: Option<String>,
}

/// Dispositivos autorizados no Electron (`SyncNetworkDevices` do perfil de
/// configuração). Entrada sem id numérico do GitHub não conta como
/// autorizada lá e não entra aqui.
pub async fn import_network_devices(conn: &Connection, config_dir: &Path) -> Result<u32> {
    use crate::syncthing::auth::{is_valid_device_id, normalize_device_id};
    let tx = crate::db::transaction(conn).await?;
    if tx.query("SELECT 1 FROM app_meta WHERE key = ?1", params![DEVICES_MARKER]).await?.next().await?.is_some() {
        return Ok(0);
    }
    let settings = electron_settings(config_dir)?;
    let list: Vec<LegacyDeviceAuth> = settings.get("SyncNetworkDevices").cloned().and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default();
    let mut n = 0u32;
    for d in list {
        let id = normalize_device_id(d.device_id.as_deref().unwrap_or(""));
        // Number.isInteger no Electron: 7 vale, 7.5 e "7" não.
        let gid = d.github_id.as_ref().and_then(serde_json::Value::as_i64).filter(|g| *g > 0);
        let (true, Some(gid)) = (is_valid_device_id(&id), gid) else { continue };
        let login = d.github_login.unwrap_or_default().trim().to_string();
        n += tx
            .execute(
                "INSERT OR IGNORE INTO syncthing_devices (device_id, github_id, github_login, name, authorized_by, authorized_at) VALUES (?1,?2,?3,?4,?5,?6)",
                params![
                    id,
                    gid,
                    login.clone(),
                    d.name.unwrap_or_default().trim().to_string(),
                    d.authorized_by.filter(|s| !s.is_empty()).unwrap_or_else(|| format!("{login}#{gid}")),
                    parse_time(d.authorized_at.as_deref()).to_rfc3339(),
                ],
            )
            .await? as u32;
    }
    tx.execute("INSERT INTO app_meta (key, value) VALUES (?1, ?2)", params![DEVICES_MARKER, n.to_string()]).await?;
    tx.commit().await?;
    Ok(n)
}

const INSTANCES_MARKER: &str = "legacy_syncthing_instances";

/// Instâncias extras do Electron (`SyncNetworkInstances`). O home é o mesmo
/// (`syncthing-<slug>` na pasta de dados), então o certificado — o device ID
/// já pareado — continua valendo. Tarefa pré/pós e compactação não são
/// importadas: o Electron as mandava dentro do objeto da pasta para o
/// Syncthing, que descarta campo desconhecido, então nunca ficaram gravadas.
pub async fn import_network_instances(conn: &Connection, config_dir: &Path) -> Result<u32> {
    use crate::syncthing::instances::{home_for, slugify, Instance, InstanceRepo, DEFAULT_ID};
    {
        let mut rows = conn.query("SELECT 1 FROM app_meta WHERE key = ?1", params![INSTANCES_MARKER]).await?;
        if rows.next().await?.is_some() {
            return Ok(0);
        }
    }
    let settings = electron_settings(config_dir)?;
    let list = settings.get("SyncNetworkInstances").and_then(serde_json::Value::as_array).cloned().unwrap_or_default();
    let repo = InstanceRepo(conn);
    let mut n = 0u32;
    for v in list {
        let id = slugify(v.get("Id").and_then(serde_json::Value::as_str).unwrap_or_default());
        if id.is_empty() || id == DEFAULT_ID {
            continue;
        }
        let name = v.get("Name").and_then(serde_json::Value::as_str).filter(|s| !s.trim().is_empty()).unwrap_or(&id).trim().to_string();
        if repo.insert_raw(Instance { home: home_for(&id), id, name }).await? {
            n += 1;
        }
    }
    // INSERT OR IGNORE: GUI e serviço abrindo juntos gravam o marcador uma vez;
    // a lista já é idempotente pelo id.
    conn.execute("INSERT OR IGNORE INTO app_meta (key, value) VALUES (?1, ?2)", params![INSTANCES_MARKER, n.to_string()]).await?;
    Ok(n)
}

const TOOLS_MARKER: &str = "legacy_backup_tools";

/// `MysqldumpPath` e `7zPath` do Electron. Cada caminho passa pela mesma
/// conferência da tela (nome de executável conhecido, arquivo existente); o
/// que não passa fica vazio e cai na busca automática, em vez de travar a
/// importação inteira por um caminho que não existe mais.
pub async fn import_backup_tools(conn: &Connection, config_dir: &Path) -> Result<bool> {
    use crate::backup::tools::{self, ToolConfig};
    {
        let mut rows = conn.query("SELECT 1 FROM app_meta WHERE key = ?1", params![TOOLS_MARKER]).await?;
        if rows.next().await?.is_some() {
            return Ok(false);
        }
    }
    let settings = electron_settings(config_dir)?;
    let get = |k: &str| settings.get(k).and_then(serde_json::Value::as_str).unwrap_or_default().to_string();
    let keep = |c: ToolConfig| tools::validate(&c).ok();
    let cfg = ToolConfig {
        mysqldump: keep(ToolConfig { mysqldump: get("MysqldumpPath"), ..Default::default() }).map(|c| c.mysqldump).unwrap_or_default(),
        sqlpackage: String::new(),
        seven_zip: keep(ToolConfig { seven_zip: get("7zPath"), ..Default::default() }).map(|c| c.seven_zip).unwrap_or_default(),
    };
    let changed = cfg != ToolConfig::default() && tools::load(conn).await? == ToolConfig::default();
    if changed {
        tools::save(conn, &cfg).await?;
    }
    conn.execute("INSERT OR IGNORE INTO app_meta (key, value) VALUES (?1, '1')", params![TOOLS_MARKER]).await?;
    Ok(changed)
}

#[cfg(test)]
mod instance_tests {
    use super::*;
    use crate::db::{Db, DbConfig};

    #[tokio::test]
    async fn importa_instancias_extras_uma_vez() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("profiles")).unwrap();
        let json = serde_json::json!({"SyncNetworkInstances": [
            {"Id": "default", "Name": "Local", "Home": "C:\\x"},
            {"Id": "HD Externo", "Name": "HD Externo", "Home": "C:\\Windows"},
            {"Id": "!!"}
        ]});
        std::fs::write(dir.path().join("profiles/default.json"), json.to_string()).unwrap();
        let db = Db::open(&DbConfig::Memory).await.unwrap();
        assert_eq!(import_network_instances(db.conn(), dir.path()).await.unwrap(), 1);
        assert_eq!(import_network_instances(db.conn(), dir.path()).await.unwrap(), 0, "roda uma vez só");
        let list = crate::syncthing::instances::InstanceRepo(db.conn()).list().await.unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[1].id, "hd-externo");
        assert!(list[1].home.ends_with("syncthing-hd-externo"), "home vem do id, não do JSON");
    }

    #[tokio::test]
    async fn importa_caminho_valido_e_descarta_o_resto() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("profiles")).unwrap();
        let name = if cfg!(windows) { "7z.exe" } else { "7z" };
        let seven = dir.path().join(name);
        std::fs::write(&seven, b"").unwrap();
        let json = serde_json::json!({"MysqldumpPath": "C:\\nao\\existe\\calc.exe", "7zPath": seven.display().to_string()});
        std::fs::write(dir.path().join("profiles/default.json"), json.to_string()).unwrap();
        let db = Db::open(&DbConfig::Memory).await.unwrap();
        assert!(import_backup_tools(db.conn(), dir.path()).await.unwrap());
        assert!(!import_backup_tools(db.conn(), dir.path()).await.unwrap(), "roda uma vez só");
        let c = crate::backup::tools::load(db.conn()).await.unwrap();
        assert_eq!(c.mysqldump, "", "executável fora da lista não entra");
        assert_eq!(c.seven_zip, seven.display().to_string());
    }
}

#[cfg(test)]
mod device_tests {
    use super::*;
    use crate::db::{Db, DbConfig};

    #[tokio::test]
    async fn importa_so_dispositivos_com_id_numerico() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("profiles")).unwrap();
        let ok = "MFZWI3D-BONSGYC-YLTMRWG-C43ENR5-QXGZDMM-FZWI3DP-BONSGYY-LTMRWAD";
        let sem_id = ok.replace("MFZWI3D", "AAAAAAA");
        let json = serde_json::json!({"SyncNetworkDevices": [
            {"deviceID": ok.to_lowercase(), "githubId": 9, "githubLogin": "ana", "name": "PC"},
            {"deviceID": sem_id, "githubLogin": "ana"},
            {"deviceID": "lixo", "githubId": 3}
        ]});
        std::fs::write(dir.path().join("profiles/default.json"), json.to_string()).unwrap();
        let db = Db::open(&DbConfig::Memory).await.unwrap();
        assert_eq!(import_network_devices(db.conn(), dir.path()).await.unwrap(), 1);
        assert_eq!(import_network_devices(db.conn(), dir.path()).await.unwrap(), 0, "roda uma vez só");
        let reg = crate::syncthing::auth::AuthRepo(db.conn()).list().await.unwrap();
        assert_eq!((reg.len(), reg[0].device_id.as_str(), reg[0].authorized_by.as_str()), (1, ok, "ana#9"));
    }
}
