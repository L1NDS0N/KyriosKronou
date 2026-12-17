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

/// O que a tela de allowlist manda, limpo antes de gravar.
///
/// O id fixado só sobrevive se o login da entrada não mudou: editar o login de
/// uma linha não pode herdar o id (e o acesso) de outra pessoa. Escopo que não
/// existe no catálogo cai fora; login repetido também.
pub fn normalize(prev: &WebAccess, mut next: WebAccess) -> kyrios_core::Result<WebAccess> {
    if next.port < 1024 {
        return Err(kyrios_core::Error::Validation("web.port".into()));
    }
    let mut seen = std::collections::BTreeSet::new();
    let mut users = Vec::new();
    for u in next.users {
        let login = u.login.trim().trim_start_matches('@').to_lowercase();
        if login.is_empty() || !login.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') || !seen.insert(login.clone()) {
            continue;
        }
        let github_id = prev.users.iter().find(|p| p.login.trim().to_lowercase() == login).and_then(|p| p.github_id);
        let scopes = u.scopes.into_iter().map(|s| s.trim().to_lowercase()).filter(|s| !crate::perms::expand(&[s.as_str()]).is_empty()).collect();
        users.push(WebUser { github_id, login, scopes });
    }
    next.users = users;
    Ok(next)
}

const LEGACY_MARKER: &str = "legacy_web_access";

/// Traz a allowlist do Electron (`config/profiles/default.json`) uma vez só.
///
/// Mesma semântica do webPermissions.js: sem `WebUserPermissions`, todo login
/// liberado faz tudo; com ela, vale a entrada do login, senão `default`, senão nada.
/// O id do GitHub fica vazio e é fixado no primeiro login, como num cadastro novo.
pub async fn import_legacy(conn: &Connection, config_dir: &std::path::Path) -> Result<bool> {
    if conn.query("SELECT 1 FROM app_meta WHERE key = ?1", params![LEGACY_MARKER]).await?.next().await?.is_some() {
        return Ok(false);
    }
    let settings: serde_json::Value = std::fs::read_to_string(config_dir.join("profiles").join("default.json"))
        .ok()
        .and_then(|s| serde_json::from_str(s.trim_start_matches('\u{feff}')).ok())
        .unwrap_or_default();
    let list = |v: Option<&serde_json::Value>| -> Vec<String> {
        match v {
            Some(serde_json::Value::Array(a)) => a.iter().filter_map(|x| x.as_str()).map(str::to_string).collect(),
            Some(serde_json::Value::String(s)) => s.split(|c: char| c.is_whitespace() || c == ',' || c == ';').map(str::to_string).collect(),
            _ => Vec::new(),
        }
    };
    let logins = list(settings.get("WebAllowedUsers"));
    let imported = !logins.is_empty();
    if imported {
        let perms = settings.get("WebUserPermissions").and_then(|v| v.as_object()).filter(|o| !o.is_empty());
        let users = logins
            .into_iter()
            .map(|login| {
                let key = login.trim().to_lowercase();
                let scopes = match perms {
                    None => vec!["*".to_string()],
                    Some(p) => list(p.get(&key).or_else(|| p.get("default"))),
                };
                WebUser { github_id: None, login, scopes }
            })
            .collect();
        let draft = WebAccess {
            enabled: settings.get("ApiEnabled").and_then(|v| v.as_bool()).unwrap_or(false),
            bind_all: settings.get("ApiBindAll").and_then(|v| v.as_bool()).unwrap_or(false),
            port: settings.get("ApiPort").and_then(|v| v.as_u64()).and_then(|p| u16::try_from(p).ok()).filter(|p| *p >= 1024).unwrap_or(DEFAULT_PORT),
            users,
        };
        // Só preenche se o app novo ainda não tem allowlist: não sobrescreve o que já foi editado.
        let current = load(conn).await?;
        if current.users.is_empty() {
            save(conn, &normalize(&current, draft)?).await?;
        }
    }
    conn.execute("INSERT INTO app_meta (key, value) VALUES (?1, ?2)", params![LEGACY_MARKER, imported.to_string()]).await?;
    Ok(imported)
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

    async fn legacy(json: &str) -> (kyrios_core::db::Db, WebAccess, bool) {
        let dir = std::env::temp_dir().join(format!("kyrios-web-legacy-{}", crate::session::random_hex(6)));
        std::fs::create_dir_all(dir.join("profiles")).unwrap();
        std::fs::write(dir.join("profiles/default.json"), json).unwrap();
        let db = kyrios_core::db::Db::open(&kyrios_core::db::DbConfig::Memory).await.unwrap();
        let ok = import_legacy(db.conn(), &dir).await.unwrap();
        assert!(!import_legacy(db.conn(), &dir).await.unwrap(), "roda uma vez só");
        let a = load(db.conn()).await.unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        (db, a, ok)
    }

    #[tokio::test]
    async fn importa_allowlist_do_electron_com_a_mesma_semantica() {
        // Sem WebUserPermissions: todos fazem tudo.
        let (_d, a, ok) = legacy(r#"{"WebAllowedUsers":"Carol, bob","ApiEnabled":true,"ApiPort":7700,"ApiBindAll":true}"#).await;
        assert!(ok && a.enabled && a.bind_all && a.port == 7700);
        assert_eq!(a.users.iter().map(|u| (u.login.as_str(), u.scopes.clone())).collect::<Vec<_>>(), vec![("carol", vec!["*".to_string()]), ("bob", vec!["*".to_string()])]);
        assert!(a.users.iter().all(|u| u.github_id.is_none()));
        // Com permissões: entrada própria, senão default, senão nada.
        let (_d, a, _) = legacy(r#"{"WebAllowedUsers":["carol","bob","eve"],"WebUserPermissions":{"carol":["tasks:view"],"default":"monitor:view"}}"#).await;
        assert_eq!(a.users[0].scopes, vec!["tasks:view"]);
        assert_eq!(a.users[1].scopes, vec!["monitor:view"]);
        assert!(!a.enabled);
        let (_d, a, _) = legacy(r#"{"WebAllowedUsers":["carol","eve"],"WebUserPermissions":{"carol":["*"]}}"#).await;
        assert!(a.users[1].scopes.is_empty());
        let (_d, a, ok) = legacy(r#"{}"#).await;
        assert!(!ok && a.users.is_empty());
    }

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

    #[test]
    fn normalizar_nao_deixa_herdar_id_nem_escopo_invalido() {
        let prev = WebAccess { users: vec![WebUser { github_id: Some(10), login: "carol".into(), scopes: vec![] }], ..Default::default() };
        let next = WebAccess {
            users: vec![
                // Linha da carol renomeada para outro login, levando o id junto: perde o id.
                WebUser { github_id: Some(10), login: "mallory".into(), scopes: vec!["*".into()] },
                WebUser { github_id: None, login: " @Carol ".into(), scopes: vec!["tasks:view".into(), "tasks:explodir".into()] },
                WebUser { github_id: None, login: "carol".into(), scopes: vec![] },
                WebUser { github_id: None, login: "a b".into(), scopes: vec![] },
            ],
            ..Default::default()
        };
        let n = normalize(&prev, next).unwrap();
        assert_eq!(n.users.len(), 2);
        assert_eq!((n.users[0].login.as_str(), n.users[0].github_id), ("mallory", None));
        assert_eq!((n.users[1].login.as_str(), n.users[1].github_id), ("carol", Some(10)));
        assert_eq!(n.users[1].scopes, vec!["tasks:view".to_string()]);
        assert!(normalize(&prev, WebAccess { port: 80, ..Default::default() }).is_err());
    }
}
