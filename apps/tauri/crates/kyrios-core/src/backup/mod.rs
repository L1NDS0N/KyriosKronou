//! Backups de banco de dados.
//!
//! Um perfil = conexão + bancos + destino + agenda. Cada execução gera um
//! arquivo por banco (dump → compressão opcional) e uma linha de histórico.
//!
//! Diferenças em relação ao `backupManager.js`:
//! - o dump é escrito em `<arquivo>.part` e só ganha o nome final se a
//!   ferramenta terminar bem: um mysqldump interrompido deixava um `.sql`
//!   truncado com cara de backup válido;
//! - data e hora do nome do arquivo vêm do mesmo relógio local (o Electron
//!   misturava data UTC com hora local — perto da meia-noite o nome mentia);
//! - o nome é saneado: `{database}` com `\` ou `..` não escapa da pasta;
//! - sem timeout fixo de 10 minutos no mysqldump (banco grande nunca terminava);
//! - senha cifrada no banco (`secrets.rs`) e nunca devolvida para a UI.

pub mod artifacts;
pub mod compress;
pub mod mysql;
pub mod repo;
pub mod upload;
pub mod runner;
pub mod sqlserver;
pub mod tools;

use chrono::{DateTime, Local, Utc};
use serde::{Deserialize, Serialize};

pub use runner::{run_profile, BackupObserver, BackupRun, BackupStatus, DbResult, NoopBackupObserver, Secrets, ToolPaths};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Engine {
    Mysql,
    Sqlserver,
}

impl Engine {
    pub fn as_str(self) -> &'static str {
        match self {
            Engine::Mysql => "mysql",
            Engine::Sqlserver => "sqlserver",
        }
    }
    pub fn parse(s: &str) -> Self {
        if s.eq_ignore_ascii_case("sqlserver") { Engine::Sqlserver } else { Engine::Mysql }
    }
    pub fn default_port(self) -> u16 {
        match self {
            Engine::Mysql => 3306,
            Engine::Sqlserver => 1433,
        }
    }
}

/// Formato do SQL Server. `.bak` é escrito PELO servidor, no host do banco;
/// `.bacpac` é exportado para esta máquina pelo SqlPackage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum SqlServerFormat {
    #[default]
    Bak,
    Bacpac,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Compression {
    #[default]
    None,
    Zip,
    #[serde(rename = "7z")]
    SevenZip,
}

impl Compression {
    pub fn as_str(self) -> &'static str {
        match self {
            Compression::None => "none",
            Compression::Zip => "zip",
            Compression::SevenZip => "7z",
        }
    }
    pub fn parse(s: &str) -> Self {
        match s {
            "zip" => Compression::Zip,
            "7z" => Compression::SevenZip,
            _ => Compression::None,
        }
    }
    pub fn extension(self) -> &'static str {
        match self {
            Compression::None => "",
            Compression::Zip => ".zip",
            Compression::SevenZip => ".7z",
        }
    }
}

/// Banco "todos" do MySQL (vira `--all-databases`). SQL Server não tem.
pub const ALL_DATABASES: &str = "*";

pub const DEFAULT_TIMEOUT_SECS: u32 = 6 * 60 * 60;
pub const DEFAULT_NAMING: &str = "{database}_{date}_{time}";
pub const DEFAULT_MYSQL_ARGS: &[&str] = &["--single-transaction", "--routines", "--triggers", "--events"];

/// Perfil como o núcleo o usa. `password` é o valor **cifrado** do banco.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupProfile {
    pub id: String,
    pub name: String,
    pub description: String,
    pub engine: Engine,
    pub host: String,
    pub port: u16,
    pub user: String,
    #[serde(skip_serializing, default)]
    pub password: String,
    /// Vazio = todos (MySQL). SQL Server exige a lista.
    pub databases: Vec<String>,
    pub backup_path: String,
    pub naming_pattern: String,
    pub compression: Compression,
    pub compression_level: u8,
    pub extra_args: Vec<String>,
    pub sqlserver_format: SqlServerFormat,
    pub encrypt: bool,
    pub cron_expression: String,
    pub enabled: bool,
    pub timeout_secs: u32,
    /// Destinos de upload. Moram na tabela `backup_targets` (senha de cada um
    /// em coluna própria); vêm vazios no JSON do perfil.
    #[serde(default)]
    pub targets: Vec<upload::UploadTarget>,
    /// Manter o arquivo local depois de enviado. Só é apagado se TODOS os
    /// envios derem certo (o Electron apagava mesmo com upload falho).
    #[serde(default = "yes")]
    pub keep_local: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub last_run: Option<DateTime<Utc>>,
    pub last_status: Option<String>,
}

/// O que a UI recebe: tudo menos a senha, mais se ela existe.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupProfileView {
    #[serde(flatten)]
    pub profile: BackupProfile,
    pub has_password: bool,
}

impl From<BackupProfile> for BackupProfileView {
    fn from(p: BackupProfile) -> Self {
        Self {
            has_password: !p.password.is_empty(),
            profile: p,
        }
    }
}

/// O que a UI manda. `password: None` mantém a atual; `Some("")` apaga.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupProfileInput {
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub engine: Engine,
    pub host: String,
    #[serde(default)]
    pub port: Option<u16>,
    pub user: String,
    #[serde(default)]
    pub password: Option<String>,
    #[serde(default)]
    pub databases: Vec<String>,
    pub backup_path: String,
    #[serde(default)]
    pub naming_pattern: Option<String>,
    #[serde(default)]
    pub compression: Compression,
    #[serde(default)]
    pub compression_level: Option<u8>,
    #[serde(default)]
    pub extra_args: Option<Vec<String>>,
    #[serde(default)]
    pub sqlserver_format: SqlServerFormat,
    #[serde(default = "yes")]
    pub encrypt: bool,
    pub cron_expression: String,
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default)]
    pub timeout_secs: Option<u32>,
    #[serde(default)]
    pub targets: Vec<TargetInput>,
    #[serde(default = "yes")]
    pub keep_local: bool,
}

/// Destino vindo da UI. `id` de um existente preserva a senha (se `password`
/// for `None`) e a chave SFTP fixada (se servidor e porta não mudaram).
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TargetInput {
    #[serde(default)]
    pub id: Option<String>,
    pub kind: upload::TargetKind,
    #[serde(default)]
    pub host: String,
    #[serde(default)]
    pub port: Option<u16>,
    #[serde(default)]
    pub user: String,
    #[serde(default)]
    pub password: Option<String>,
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub tls: bool,
    /// SFTP: `Some("")` desfixa, `Some(k)` fixa `k` (vista no teste), `None`
    /// mantém a atual.
    #[serde(default)]
    pub host_key: Option<String>,
    #[serde(default = "yes")]
    pub enabled: bool,
}

fn yes() -> bool {
    true
}

/// Conexão em claro, só em memória, para testar/listar/executar.
#[derive(Debug, Clone)]
pub struct Connection {
    pub engine: Engine,
    pub host: String,
    pub port: u16,
    pub user: String,
    pub password: String,
    pub encrypt: bool,
}

/// Monta o nome do arquivo (sem extensão) a partir do padrão do perfil.
pub fn file_stem(pattern: &str, database: &str, now: DateTime<Local>) -> String {
    let db = if database == ALL_DATABASES { "all_databases" } else { database };
    let raw = if pattern.trim().is_empty() { DEFAULT_NAMING } else { pattern }
        .replace("{database}", db)
        .replace("{date}", &now.format("%Y%m%d").to_string())
        .replace("{time}", &now.format("%H%M%S").to_string())
        .replace("{timestamp}", &now.timestamp_millis().to_string());
    sanitize(&raw)
}

/// Nome de arquivo válido no Windows e sem como sair da pasta.
fn sanitize(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| if matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control() { '_' } else { c })
        .collect();
    let cleaned = cleaned.trim().trim_end_matches('.').trim_start_matches('.').to_string();
    if cleaned.is_empty() { "backup".into() } else { cleaned }
}

pub fn dump_extension(p: &BackupProfile) -> &'static str {
    match (p.engine, p.sqlserver_format) {
        (Engine::Mysql, _) => ".sql",
        (Engine::Sqlserver, SqlServerFormat::Bak) => ".bak",
        (Engine::Sqlserver, SqlServerFormat::Bacpac) => ".bacpac",
    }
}

pub fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = bytes as f64;
    let mut i = 0;
    while v >= 1024.0 && i < UNITS.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 { format!("{bytes} B") } else { format!("{v:.1} {}", UNITS[i]) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn nome_usa_o_mesmo_relogio_e_nao_escapa_da_pasta() {
        let now = Local.with_ymd_and_hms(2026, 12, 31, 23, 59, 7).unwrap();
        assert_eq!(file_stem("{database}_{date}_{time}", "erp", now), "erp_20261231_235907");
        assert_eq!(file_stem("", ALL_DATABASES, now), "all_databases_20261231_235907");
        let evil = file_stem("..\\..\\Windows\\{database}", "x/y", now);
        assert!(!evil.contains('\\') && !evil.contains('/') && !evil.starts_with('.'), "{evil}");
        assert_eq!(file_stem("{database}", "a:b?", now), "a_b_");
    }

    #[test]
    fn tamanho_legivel() {
        assert_eq!(human_size(512), "512 B");
        assert_eq!(human_size(1536), "1.5 KB");
        assert_eq!(human_size(5 * 1024 * 1024 * 1024), "5.0 GB");
    }
}
