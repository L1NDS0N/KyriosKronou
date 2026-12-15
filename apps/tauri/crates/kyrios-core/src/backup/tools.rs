//! Caminho escolhido para mysqldump, SqlPackage e 7-Zip (porta de
//! `set-mysqldump-path`/`check-mysqldump`). Vazio = procurar nos lugares de
//! costume. Fica no `app_meta`: o serviço precisa do mesmo caminho que a janela.
//!
//! O nome do arquivo é conferido: o serviço executa este caminho como
//! LocalSystem, e um campo "caminho do mysqldump" não deve virar um lugar para
//! apontar qualquer executável.

use std::path::Path;

use libsql::{params, Connection};
use serde::{Deserialize, Serialize};

use super::ToolPaths;
use crate::{Error, Result};

const KEY: &str = "backup_tools";

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct ToolConfig {
    pub mysqldump: String,
    pub sqlpackage: String,
    pub seven_zip: String,
}

impl ToolConfig {
    pub fn paths(&self) -> ToolPaths {
        let o = |s: &str| Some(s.to_string()).filter(|s| !s.is_empty());
        ToolPaths { mysqldump: o(&self.mysqldump), sqlpackage: o(&self.sqlpackage), seven_zip: o(&self.seven_zip) }
    }
}

fn allowed(field: &str) -> &'static [&'static str] {
    match field {
        "mysqldump" => &["mysqldump", "mariadb-dump"],
        "sqlpackage" => &["sqlpackage"],
        _ => &["7z", "7za"],
    }
}

fn check(field: &str, raw: &str) -> Result<String> {
    let s = raw.trim().trim_matches('"').to_string();
    if s.is_empty() {
        return Ok(s);
    }
    let p = Path::new(&s);
    let stem = p.file_stem().and_then(|n| n.to_str()).unwrap_or_default().to_ascii_lowercase();
    let ext_ok = p.extension().map(|e| e.eq_ignore_ascii_case("exe")).unwrap_or(!cfg!(windows));
    if !p.is_absolute() || !ext_ok || !allowed(field).contains(&stem.as_str()) {
        return Err(Error::BackupConnection(format!("tool.pathInvalid|{field}")));
    }
    if !p.is_file() {
        return Err(Error::BackupConnection(format!("tool.pathMissing|{s}")));
    }
    Ok(s)
}

pub fn validate(c: &ToolConfig) -> Result<ToolConfig> {
    Ok(ToolConfig { mysqldump: check("mysqldump", &c.mysqldump)?, sqlpackage: check("sqlpackage", &c.sqlpackage)?, seven_zip: check("sevenZip", &c.seven_zip)? })
}

pub async fn load(conn: &Connection) -> Result<ToolConfig> {
    let mut rows = conn.query("SELECT value FROM app_meta WHERE key = ?1", params![KEY]).await?;
    Ok(match rows.next().await? {
        Some(r) => serde_json::from_str(&r.get::<String>(0)?).unwrap_or_default(),
        None => ToolConfig::default(),
    })
}

pub async fn save(conn: &Connection, c: &ToolConfig) -> Result<ToolConfig> {
    let c = validate(c)?;
    conn.execute("INSERT INTO app_meta (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value", params![KEY, serde_json::to_string(&c)?]).await?;
    Ok(c)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{Db, DbConfig};

    #[tokio::test]
    async fn so_aceita_a_ferramenta_certa() {
        let d = tempfile::tempdir().unwrap();
        let name = if cfg!(windows) { "mysqldump.exe" } else { "mysqldump" };
        let good = d.path().join(name);
        std::fs::write(&good, "x").unwrap();
        let bad = d.path().join(if cfg!(windows) { "calc.exe" } else { "calc" });
        std::fs::write(&bad, "x").unwrap();
        let db = Db::open(&DbConfig::Memory).await.unwrap();
        assert_eq!(load(db.conn()).await.unwrap(), ToolConfig::default());
        let c = ToolConfig { mysqldump: format!("\"{}\"", good.display()), ..Default::default() };
        let saved = save(db.conn(), &c).await.unwrap();
        assert_eq!(saved.mysqldump, good.display().to_string());
        assert_eq!(load(db.conn()).await.unwrap().paths().mysqldump.as_deref(), Some(good.to_str().unwrap()));
        assert!(save(db.conn(), &ToolConfig { mysqldump: bad.display().to_string(), ..Default::default() }).await.is_err());
        assert!(save(db.conn(), &ToolConfig { seven_zip: "7z.exe".into(), ..Default::default() }).await.is_err(), "relativo");
        assert!(save(db.conn(), &ToolConfig { sqlpackage: d.path().join("SqlPackage.exe").display().to_string(), ..Default::default() }).await.is_err(), "não existe");
    }
}
