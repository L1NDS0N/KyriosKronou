//! Quem entra no painel e com que escopos, no `app_meta` (GUI e serviço leem o mesmo).

use kyrios_core::syncthing::auth::Actor;
use kyrios_core::Result;
use libsql::{params, Connection};
use serde::{Deserialize, Serialize};

const KEY: &str = "web_access";
pub const DEFAULT_PORT: u16 = 7600;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct WebAccess {
    pub enabled: bool,
    /// Escutar em todas as interfaces. Desligado, só a própria máquina alcança.
    pub bind_all: bool,
    pub port: u16,
    pub users: Vec<WebUser>,
}

impl Default for WebAccess {
    fn default() -> Self {
        Self { enabled: false, bind_all: false, port: DEFAULT_PORT, users: Vec::new() }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct WebUser {
    /// Id numérico do GitHub. Login pode ser renomeado e depois registrado
    /// por outra pessoa; o id não. Vazio só enquanto a pessoa não entrou.
    pub github_id: Option<i64>,
    pub login: String,
    pub scopes: Vec<String>,
}

impl WebAccess {
    /// A entrada de quem acabou de provar identidade, ou `None` (negado).
    ///
    /// Com id gravado, só o id vale. Sem id (cadastrado só pelo login), o login
    /// casa uma vez e o chamador grava o id — a partir daí renomear não abre.
    pub fn find(&self, actor: &Actor) -> Option<usize> {
        if actor.github_id <= 0 {
            return None;
        }
        if let Some(i) = self.users.iter().position(|u| u.github_id == Some(actor.github_id)) {
            return Some(i);
        }
        let login = actor.github_login.trim().to_lowercase();
        if login.is_empty() {
            return None;
        }
        self.users.iter().position(|u| u.github_id.is_none() && u.login.trim().to_lowercase() == login)
    }

    pub fn by_id(&self, id: i64) -> Option<&WebUser> {
        self.users.iter().find(|u| u.github_id == Some(id))
    }
}

pub async fn load(conn: &Connection) -> Result<WebAccess> {
    let mut rows = conn.query("SELECT value FROM app_meta WHERE key = ?1", params![KEY]).await?;
    Ok(match rows.next().await? {
        // JSON estragado nega tudo (padrão vazio), em vez de abrir.
        Some(r) => serde_json::from_str(&r.get::<String>(0)?).unwrap_or_default(),
        None => WebAccess::default(),
    })
}

pub async fn save(conn: &Connection, a: &WebAccess) -> Result<()> {
    conn.execute("INSERT INTO app_meta (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value", params![KEY, serde_json::to_string(a)?])
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn actor(id: i64, login: &str) -> Actor {
        Actor { github_id: id, github_login: login.into(), github_name: String::new(), github_avatar: String::new() }
    }

    #[test]
    fn id_vence_login_e_login_so_casa_sem_id() {
        let a = WebAccess {
            users: vec![
                WebUser { github_id: Some(10), login: "carol".into(), scopes: vec![] },
                WebUser { github_id: None, login: "Bob".into(), scopes: vec![] },
            ],
            ..Default::default()
        };
        assert_eq!(a.find(&actor(10, "outro-nome")), Some(0));
        // Alguém que registrou o login "carol" depois de ela renomear: id diferente, fora.
        assert_eq!(a.find(&actor(99, "carol")), None);
        assert_eq!(a.find(&actor(5, "bob")), Some(1));
        assert_eq!(a.find(&actor(0, "bob")), None);
        assert_eq!(WebAccess::default().find(&actor(1, "x")), None);
    }
}
