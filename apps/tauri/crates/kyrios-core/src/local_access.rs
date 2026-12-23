//! O que cada conta do Windows pode fazer pelo canal local do serviço.
//!
//! - Administrador com o privilégio ativo (ou SYSTEM): tudo, inclusive decidir
//!   sobre as outras contas;
//! - conta liberada na pasta de dados (`grant-access`, ver `access`): tudo
//!   menos isso — ela já abre o banco direto;
//! - conta desta lista: só os escopos gravados aqui, do mesmo catálogo do
//!   painel web (`perms`), sem nenhum acesso à pasta;
//! - qualquer outra: nada.

use std::collections::BTreeSet;

use libsql::{params, Connection};
use serde::{Deserialize, Serialize};

use crate::{perms, Error, Result};

const KEY: &str = "local_access";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Grant {
    pub sid: String,
    /// `DOMÍNIO\usuário` de quando foi liberada; quem vale é o SID.
    pub name: String,
    pub scopes: Vec<String>,
}

/// Direitos de quem está pedindo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rights {
    /// Decide sobre as outras contas.
    pub admin: bool,
    pub scopes: BTreeSet<String>,
}

impl Rights {
    pub fn full(admin: bool) -> Self {
        Self { admin, scopes: perms::expand(&["*"]) }
    }
    pub fn can(&self, scope: &str) -> bool {
        self.scopes.contains(scope)
    }
    /// Pode tudo: a senha guardada já está ao alcance dela (ver `retarget`).
    pub fn is_full(&self) -> bool {
        self.scopes == Self::full(false).scopes
    }
}

/// `folder`: contas que um administrador liberou na pasta de dados.
pub fn rights(admin: bool, sid: &str, folder: &[String], list: &[Grant]) -> Rights {
    if admin || folder.iter().any(|s| s == sid) {
        return Rights::full(admin);
    }
    let scopes = list.iter().find(|g| g.sid == sid).map(|g| perms::expand(&g.scopes)).unwrap_or_default();
    Rights { admin: false, scopes }
}

/// Contas liberadas na pasta de dados desta máquina. Falha de leitura nega.
pub fn folder_accounts() -> Vec<String> {
    crate::trusted::read(&crate::paths::data_dir()).map(|s| crate::access::granted(&s)).unwrap_or_default()
}

pub async fn load(conn: &Connection) -> Result<Vec<Grant>> {
    let mut rows = conn.query("SELECT value FROM app_meta WHERE key = ?1", params![KEY]).await?;
    Ok(match rows.next().await? {
        // JSON estragado nega (lista vazia), em vez de abrir.
        Some(r) => serde_json::from_str(&r.get::<String>(0)?).unwrap_or_default(),
        None => vec![],
    })
}

async fn change(conn: &Connection, f: impl FnOnce(&mut Vec<Grant>)) -> Result<()> {
    let tx = crate::db::transaction(conn).await?;
    let mut list = load(&tx).await?;
    f(&mut list);
    tx.execute("INSERT INTO app_meta (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value", params![KEY, serde_json::to_string(&list)?]).await?;
    tx.commit().await?;
    Ok(())
}

/// Libera (ou troca os escopos de) uma conta. Escopo fora do catálogo é
/// recusado: ignorado em silêncio, o administrador acharia que concedeu.
pub async fn grant(conn: &Connection, g: Grant) -> Result<()> {
    let bad: Vec<&str> = g.scopes.iter().map(String::as_str).filter(|s| perms::expand(&[s]).is_empty()).collect();
    if g.scopes.is_empty() || !bad.is_empty() {
        return Err(Error::Validation(format!("access.badScope|{}", bad.join(", "))));
    }
    change(conn, |l| {
        l.retain(|x| x.sid != g.sid);
        l.push(g);
        l.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    })
    .await
}

/// `false` se a conta não estava na lista.
pub async fn revoke(conn: &Connection, sid: &str) -> Result<bool> {
    let known = load(conn).await?.iter().any(|g| g.sid == sid);
    if known {
        change(conn, |l| l.retain(|x| x.sid != sid)).await?;
    }
    Ok(known)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn g(sid: &str, scopes: &[&str]) -> Grant {
        Grant { sid: sid.into(), name: sid.into(), scopes: scopes.iter().map(|s| s.to_string()).collect() }
    }

    #[test]
    fn quem_pode_o_que() {
        let list = [g("ana", &["tasks:view", "backups"])];
        let folder = ["bia".to_string()];
        assert_eq!(rights(true, "x", &[], &[]), Rights::full(true));
        let bia = rights(false, "bia", &folder, &list);
        assert!(bia.is_full() && !bia.admin, "liberada na pasta não decide sobre as outras");
        let ana = rights(false, "ana", &folder, &list);
        assert!(ana.can("tasks:view") && ana.can("backups:delete") && !ana.can("tasks:run") && !ana.is_full());
        assert!(rights(false, "caio", &folder, &list).scopes.is_empty(), "desconhecida: nada");
    }

    #[tokio::test]
    async fn grava_troca_e_revoga() {
        let db = crate::db::Db::open(&crate::db::DbConfig::Memory).await.unwrap();
        let c = db.conn();
        assert!(grant(c, g("ana", &["taks:view"])).await.unwrap_err().to_string().contains("access.badScope|taks:view"));
        assert!(grant(c, g("ana", &[])).await.is_err());
        grant(c, g("bia", &["*"])).await.unwrap();
        grant(c, g("ana", &["tasks"])).await.unwrap();
        grant(c, g("ana", &["logs:view"])).await.unwrap();
        assert_eq!(load(c).await.unwrap(), [g("ana", &["logs:view"]), g("bia", &["*"])]);
        assert!(revoke(c, "bia").await.unwrap() && !revoke(c, "bia").await.unwrap());
        assert_eq!(load(c).await.unwrap().len(), 1);
    }
}
