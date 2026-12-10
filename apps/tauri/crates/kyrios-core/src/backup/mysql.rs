//! MySQL / MariaDB via `mysqldump` (backup) e `mysql` (teste e lista).
//!
//! Regra que veio de produção: a senha NUNCA vai na linha de comando. No
//! Windows o argumento passa pela code page ANSI e uma senha não-ASCII vira
//! outra senha — era o `1045 Access denied` com a senha certa. Ela vai num
//! arquivo de opções temporário, escrito em UTF-8, passado por
//! `--defaults-file` (que precisa ser o PRIMEIRO argumento). Teste de conexão
//! e lista de bancos usam o mesmo arquivo, então só existe um caminho de senha.

use std::path::{Path, PathBuf};
use std::time::Duration;

use super::Connection;
use crate::process;

pub const SYSTEM_DATABASES: &[&str] = &["information_schema", "performance_schema", "mysql", "sys"];

fn candidates(exe: &str) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = [
        r"C:\xampp\mysql\bin",
        r"C:\tools\mysql\current\bin",
        r"C:\tools\mysql\bin",
        r"C:\ProgramData\chocolatey\bin",
        r"C:\MySQL\bin",
        "/usr/bin",
        "/usr/local/bin",
        "/usr/local/mysql/bin",
        "/opt/homebrew/bin",
    ]
    .iter()
    .map(|d| Path::new(d).join(exe))
    .collect();
    let mut roots = vec![PathBuf::from(r"C:\Program Files\MySQL"), PathBuf::from(r"C:\Program Files\MariaDB"), PathBuf::from(r"C:\Program Files (x86)\MySQL")];
    if let Ok(pf) = std::env::var("ProgramFiles") {
        roots.push(PathBuf::from(pf)); // "C:\Program Files\MariaDB 10.6\bin"
    }
    for env in ["MYSQL_HOME", "MARIADB_HOME"] {
        if let Ok(h) = std::env::var(env) {
            v.push(Path::new(&h).join("bin").join(exe));
        }
    }
    v.extend(process::scan_versioned_bins(&roots, exe));
    v
}

fn exe(name: &str) -> String {
    if cfg!(windows) { format!("{name}.exe") } else { name.to_string() }
}

pub fn find_mysqldump(configured: Option<&str>) -> Option<PathBuf> {
    let e = exe("mysqldump");
    process::find_tool(configured, &candidates(&e), &[&e])
}

/// O cliente `mysql` mora ao lado do mysqldump; preferir o vizinho garante a
/// mesma versão (e o mesmo plugin de autenticação).
pub fn find_mysql_client(configured_dump: Option<&str>) -> Option<PathBuf> {
    let e = exe("mysql");
    if let Some(sibling) = find_mysqldump(configured_dump).map(|d| d.with_file_name(&e)).filter(|p| p.is_file()) {
        return Some(sibling);
    }
    process::find_tool(None, &candidates(&e), &[&e])
}

/// Arquivo de opções com a conexão. Apagado (com a pasta) no `Drop`, inclusive
/// se o backup der pânico no meio.
pub struct DefaultsFile {
    dir: PathBuf,
    pub path: PathBuf,
}

impl DefaultsFile {
    pub fn write(c: &Connection) -> std::io::Result<Self> {
        let dir = std::env::temp_dir().join(format!("kyrios-mycnf-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
        }
        let path = dir.join("my.cnf");
        std::fs::write(&path, render(c).as_bytes())?;
        Ok(Self { dir, path })
    }

    fn arg(&self) -> String {
        format!("--defaults-file={}", self.path.display())
    }
}

impl Drop for DefaultsFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Dentro de valor entre aspas duplas, o MySQL trata `\` como escape.
fn render(c: &Connection) -> String {
    let esc = |v: &str| v.replace('\\', "\\\\").replace('"', "\\\"");
    format!(
        "[client]\nhost=\"{}\"\nport={}\nuser=\"{}\"\npassword=\"{}\"\n",
        esc(&c.host),
        c.port,
        esc(&c.user),
        esc(&c.password)
    )
}

/// Primeira linha útil do erro do cliente (o resto é ruído de warning).
fn clean_error(out: &process::Output) -> String {
    let msg = out.message();
    msg.lines().find(|l| l.contains("ERROR")).map(str::to_string).unwrap_or(msg)
}

async fn query(client: &Path, c: &Connection, sql: &str) -> Result<String, String> {
    let creds = DefaultsFile::write(c).map_err(|e| e.to_string())?;
    let args = vec![creds.arg(), "--connect-timeout=10".into(), "-N".into(), "-B".into(), "-e".into(), sql.into()];
    let out = process::run(client, &args, Duration::from_secs(30)).await.map_err(|e| e.to_string())?;
    if out.success() { Ok(out.stdout) } else { Err(clean_error(&out)) }
}

pub async fn test_connection(client: &Path, c: &Connection) -> Result<String, String> {
    query(client, c, "SELECT VERSION()").await.map(|v| v.trim().to_string())
}

pub async fn list_databases(client: &Path, c: &Connection) -> Result<Vec<String>, String> {
    let out = query(client, c, "SHOW DATABASES").await?;
    Ok(out
        .lines()
        .map(str::trim)
        .filter(|d| !d.is_empty() && !SYSTEM_DATABASES.contains(&d.to_ascii_lowercase().as_str()))
        .map(String::from)
        .collect())
}

/// Argumentos do mysqldump, sem o arquivo de credenciais. Separado para teste.
pub fn dump_args(defaults_arg: String, extra: &[String], database: &str, out: &Path) -> Vec<String> {
    let mut args = vec![defaults_arg];
    args.extend(extra.iter().filter(|a| !a.is_empty()).cloned());
    if database == super::ALL_DATABASES {
        args.push("--all-databases".into());
    } else {
        // Só o nome, como o Electron: `--databases x` mudaria o arquivo
        // (CREATE DATABASE + USE x) e impediria restaurar com outro nome.
        args.push(database.into());
    }
    args.push(format!("--result-file={}", out.display()));
    args
}

pub async fn dump(tool: &Path, c: &Connection, extra: &[String], database: &str, out: &Path, timeout: Duration) -> Result<process::Output, String> {
    let creds = DefaultsFile::write(c).map_err(|e| e.to_string())?;
    let args = dump_args(creds.arg(), extra, database, out);
    let result = process::run(tool, &args, timeout).await.map_err(|e| e.to_string())?;
    drop(creds);
    if result.success() { Ok(result) } else { Err(clean_error(&result)) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backup::Engine;

    fn conn(pw: &str) -> Connection {
        Connection { engine: Engine::Mysql, host: "db\\01".into(), port: 3307, user: "ro\"ot".into(), password: pw.into(), encrypt: true }
    }

    #[test]
    fn arquivo_de_credenciais_e_utf8_escapado_e_some_no_drop() {
        let f = DefaultsFile::write(&conn("çã\"o\\€")).unwrap();
        let bytes = std::fs::read(&f.path).unwrap();
        let text = String::from_utf8(bytes).expect("UTF-8, nunca ANSI");
        assert!(text.contains("password=\"çã\\\"o\\\\€\""), "{text}");
        assert!(text.contains("host=\"db\\\\01\"") && text.contains("port=3307") && text.contains("user=\"ro\\\"ot\""));
        let dir = f.path.parent().unwrap().to_path_buf();
        drop(f);
        assert!(!dir.exists());
    }

    #[test]
    fn defaults_file_e_o_primeiro_e_a_senha_nunca_vai_nos_argumentos() {
        let a = dump_args("--defaults-file=X".into(), &["--single-transaction".into(), "".into()], "erp", Path::new("o.sql"));
        assert_eq!(a, vec!["--defaults-file=X", "--single-transaction", "erp", "--result-file=o.sql"]);
        let all = dump_args("--defaults-file=X".into(), &[], super::super::ALL_DATABASES, Path::new("o.sql"));
        assert!(all.contains(&"--all-databases".to_string()));
        assert!(!a.iter().chain(all.iter()).any(|s| s.starts_with("-p") || s.starts_with("--password")));
    }
}
