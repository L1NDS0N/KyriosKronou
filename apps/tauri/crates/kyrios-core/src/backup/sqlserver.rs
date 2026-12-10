//! Microsoft SQL Server.
//!
//! Conexão por TDS em Rust puro (`tiberius`), não por `sqlcmd`: o sqlcmd nem
//! sempre está instalado e, como o mysqldump, passaria a senha pela code page
//! ANSI.
//!
//! Dois formatos, porque são ferramentas diferentes de verdade:
//! - `.bak`: `BACKUP DATABASE` roda DENTRO do SQL Server; o arquivo é gravado
//!   no host do banco pela conta do serviço do SQL. Se o host for outra
//!   máquina, não há arquivo aqui para comprimir — o resultado diz isso.
//! - `.bacpac`: exportação portável pelo SqlPackage.exe, gravada nesta máquina.

use std::path::{Path, PathBuf};
use std::time::Duration;

use tiberius::{AuthMethod, Client, Config, EncryptionLevel};
use tokio::net::TcpStream;
use tokio_util::compat::{Compat, TokioAsyncWriteCompatExt};

use super::Connection;
use crate::process;

async fn connect(c: &Connection) -> Result<Client<Compat<TcpStream>>, String> {
    let mut config = Config::new();
    config.host(&c.host);
    config.port(c.port);
    config.database("master");
    config.authentication(AuthMethod::sql_server(&c.user, &c.password));
    // Instalação local quase sempre usa certificado autoassinado; recusar
    // tornaria o produto inutilizável contra um SQL Server típico.
    config.trust_cert();
    config.encryption(if c.encrypt { EncryptionLevel::Required } else { EncryptionLevel::NotSupported });
    let tcp = tokio::time::timeout(Duration::from_secs(15), TcpStream::connect(config.get_addr()))
        .await
        .map_err(|_| "timeout ao conectar".to_string())?
        .map_err(|e| e.to_string())?;
    tcp.set_nodelay(true).ok();
    Client::connect(config, tcp.compat_write()).await.map_err(|e| e.to_string())
}

async fn strings(client: &mut Client<Compat<TcpStream>>, sql: &str) -> Result<Vec<String>, String> {
    let rows = client.simple_query(sql).await.map_err(|e| e.to_string())?.into_first_result().await.map_err(|e| e.to_string())?;
    Ok(rows.iter().filter_map(|r| r.get::<&str, _>(0).map(String::from)).collect())
}

pub async fn test_connection(c: &Connection) -> Result<String, String> {
    let mut client = connect(c).await?;
    let v = strings(&mut client, "SELECT @@VERSION").await?;
    Ok(v.first().and_then(|s| s.lines().next()).unwrap_or_default().trim().to_string())
}

pub async fn list_databases(c: &Connection) -> Result<Vec<String>, String> {
    let mut client = connect(c).await?;
    // database_id > 4 pula master/tempdb/model/msdb; state 0 = ONLINE.
    strings(&mut client, "SELECT name FROM sys.databases WHERE database_id > 4 AND state = 0 ORDER BY name").await
}

/// Nome de objeto não pode ser parâmetro: vai entre colchetes com `]` dobrado.
/// O caminho é parâmetro de verdade (`@P1`).
pub fn backup_statement(database: &str) -> String {
    format!(
        "BACKUP DATABASE [{}] TO DISK = @P1 WITH INIT, FORMAT, SKIP, NOREWIND, NOUNLOAD, COMPRESSION, STATS = 10",
        database.replace(']', "]]")
    )
}

pub async fn backup_native(c: &Connection, database: &str, out: &Path, timeout: Duration) -> Result<(), String> {
    let mut client = connect(c).await?;
    let path = out.display().to_string();
    tokio::time::timeout(timeout, client.execute(backup_statement(database), &[&path]))
        .await
        .map_err(|_| format!("timeout after {}s", timeout.as_secs()))?
        .map_err(|e| e.to_string())?;
    Ok(())
}

pub fn find_sqlpackage(configured: Option<&str>) -> Option<PathBuf> {
    let mut cands = Vec::new();
    for env in ["LOCALAPPDATA", "USERPROFILE"] {
        if let Ok(base) = std::env::var(env) {
            cands.push(Path::new(&base).join(r"Microsoft\SqlPackage\SqlPackage.exe"));
            cands.push(Path::new(&base).join(r".dotnet\tools\SqlPackage.exe"));
        }
    }
    let roots: Vec<PathBuf> = ["ProgramFiles", "ProgramFiles(x86)"]
        .iter()
        .filter_map(|e| std::env::var(e).ok())
        .map(|r| Path::new(&r).join("Microsoft SQL Server"))
        .collect();
    // ...\Microsoft SQL Server\<ver>\DAC\bin\SqlPackage.exe
    for root in &roots {
        if let Ok(entries) = std::fs::read_dir(root) {
            for e in entries.flatten() {
                cands.push(e.path().join(r"DAC\bin\SqlPackage.exe"));
            }
        }
    }
    process::find_tool(configured, &cands, &["SqlPackage.exe", "sqlpackage"])
}

/// LIMITAÇÃO conhecida, herdada do Electron: o SqlPackage só aceita a senha
/// por argumento (`/SourcePassword`), então ela fica visível na lista de
/// processos e uma senha não-ASCII pode ser corrompida pela code page. O
/// formato `.bak` não tem esse problema; a UI recomenda-o.
pub fn bacpac_args(c: &Connection, database: &str, out: &Path) -> Vec<String> {
    let mut a = vec![
        "/Action:Export".to_string(),
        format!("/SourceServerName:{},{}", c.host, c.port),
        format!("/SourceDatabaseName:{database}"),
        format!("/SourceUser:{}", c.user),
        format!("/SourcePassword:{}", c.password),
        format!("/TargetFile:{}", out.display()),
        "/SourceTrustServerCertificate:True".into(),
        "/Quiet:True".into(),
    ];
    if !c.encrypt {
        a.push("/SourceEncryptConnection:False".into());
    }
    a
}

pub async fn backup_bacpac(tool: &Path, c: &Connection, database: &str, out: &Path, timeout: Duration) -> Result<process::Output, String> {
    let r = process::run(tool, &bacpac_args(c, database, out), timeout).await.map_err(|e| e.to_string())?;
    if r.success() { Ok(r) } else { Err(r.message()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nome_do_banco_nao_injeta_t_sql() {
        let s = backup_statement("x]; DROP DATABASE y; --");
        assert!(s.starts_with("BACKUP DATABASE [x]]; DROP DATABASE y; --] TO DISK = @P1"), "{s}");
    }
}
