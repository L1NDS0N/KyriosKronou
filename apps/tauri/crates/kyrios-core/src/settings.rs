//! Preferências do app, no `app_meta` do banco (GUI e serviço leem o mesmo).

use libsql::{params, Connection};
use serde::{Deserialize, Serialize};

use crate::Result;

const KEY: &str = "settings";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    /// Fechar a janela esconde na bandeja; o agendador da janela continua
    /// rodando (sem serviço instalado, é ele que executa as tarefas).
    pub close_to_tray: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self { close_to_tray: true }
    }
}

pub async fn load(conn: &Connection) -> Result<Settings> {
    let mut rows = conn.query("SELECT value FROM app_meta WHERE key = ?1", params![KEY]).await?;
    Ok(match rows.next().await? {
        // Campo novo ou JSON estragado não derruba o app: volta ao padrão.
        Some(r) => serde_json::from_str(&r.get::<String>(0)?).unwrap_or_default(),
        None => Settings::default(),
    })
}

pub async fn save(conn: &Connection, s: &Settings) -> Result<()> {
    conn.execute("INSERT INTO app_meta (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value", params![KEY, serde_json::to_string(s)?])
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{Db, DbConfig};

    #[tokio::test]
    async fn padrao_grava_e_le() {
        let db = Db::open(&DbConfig::Memory).await.unwrap();
        assert!(load(db.conn()).await.unwrap().close_to_tray);
        save(db.conn(), &Settings { close_to_tray: false }).await.unwrap();
        assert!(!load(db.conn()).await.unwrap().close_to_tray);
        db.conn().execute("UPDATE app_meta SET value = '{lixo' WHERE key = 'settings'", ()).await.unwrap();
        assert_eq!(load(db.conn()).await.unwrap(), Settings::default());
    }
}
