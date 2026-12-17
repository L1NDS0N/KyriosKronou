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

fn invalid(code: &str) -> kyrios_core::Error {
    kyrios_core::Error::Web(format!("web.{code}"))
}

/// Login do GitHub: letras, números e hífen, até 39, sem hífen nas pontas.
pub fn valid_login(login: &str) -> Option<String> {
    let l = login.trim().trim_start_matches('@').to_lowercase();
    let ok = !l.is_empty() && l.len() <= 39 && !l.starts_with('-') && !l.ends_with('-') && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    ok.then_some(l)
}

/// Só o que o catálogo conhece, em minúsculas e sem repetição; o que não
/// existe é recusado aqui (na leitura seria ignorado em silêncio).
pub fn normalize_scopes<S: AsRef<str>>(list: &[S]) -> Result<Vec<String>> {
    let mut out: Vec<String> = Vec::new();
    for raw in list {
        let item = raw.as_ref().trim().to_lowercase();
        if item.is_empty() {
            continue;
        }
        if crate::perms::expand(&[item.as_str()]).is_empty() {
            return Err(invalid("invalidScope"));
        }
        if !out.contains(&item) {
            out.push(item);
        }
    }
    Ok(out)
}

impl WebAccess {
    fn position(&self, login: &str) -> Option<usize> {
        let l = login.trim().to_lowercase();
        self.users.iter().position(|u| u.login.trim().to_lowercase() == l)
    }

    /// Pessoa nova entra sem escopo nenhum: quem cadastra escolhe o que libera.
    pub fn add_user(&mut self, login: &str) -> Result<()> {
        let l = valid_login(login).ok_or_else(|| invalid("invalidLogin"))?;
        if self.position(&l).is_some() {
            return Err(invalid("userExists"));
        }
        self.users.push(WebUser { github_id: None, login: l, scopes: Vec::new() });
        Ok(())
    }

    pub fn remove_user(&mut self, login: &str) -> Result<()> {
        let i = self.position(login).ok_or_else(|| invalid("userNotFound"))?;
        self.users.remove(i);
        Ok(())
    }

    pub fn set_scopes<S: AsRef<str>>(&mut self, login: &str, scopes: &[S]) -> Result<()> {
        let scopes = normalize_scopes(scopes)?;
        let i = self.position(login).ok_or_else(|| invalid("userNotFound"))?;
        self.users[i].scopes = scopes;
        Ok(())
    }

    /// Porta abaixo de 1024 exige privilégio e colide com serviços do sistema.
    pub fn set_server(&mut self, enabled: bool, port: u16, bind_all: bool) -> Result<()> {
        if port < 1024 {
            return Err(invalid("invalidPort"));
        }
        self.enabled = enabled;
        self.port = port;
        self.bind_all = bind_all;
        Ok(())
    }
}

const LEGACY_MARKER: &str = "legacy_web_access";

/// Traz a allowlist do Electron (`config/profiles/default.json`) uma vez só.
///
/// Mesma semântica do webPermissions.js: sem `WebUserPermissions`, todo login
/// liberado faz tudo; com ela, vale a entrada do login, senão `default`, senão
/// nada. Login inválido e escopo fora do catálogo ficam de fora (com aviso no
/// log). O id do GitHub fica vazio e é fixado no primeiro login, como num
/// cadastro novo. Só preenche se o app novo ainda não tem ninguém na lista:
/// não sobrescreve o que já foi editado aqui.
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
            Some(serde_json::Value::String(s)) => s.split(|c: char| c.is_whitespace() || c == ',' || c == ';').filter(|x| !x.is_empty()).map(str::to_string).collect(),
            _ => Vec::new(),
        }
    };
    let logins = list(settings.get("WebAllowedUsers"));
    let perms = settings.get("WebUserPermissions").and_then(|v| v.as_object()).filter(|o| !o.is_empty());
    let mut users = Vec::new();
    for raw in logins {
        let Some(login) = valid_login(&raw) else {
            tracing::warn!(target: "kyrios_web", login = %raw, "allowlist do Electron: login inválido ignorado");
            continue;
        };
        if users.iter().any(|u: &WebUser| u.login == login) {
            continue;
        }
        let wanted = match perms {
            None => vec!["*".to_string()],
            Some(p) => list(p.get(&login).or_else(|| p.get("default"))),
        };
        let scopes: Vec<String> = wanted.iter().map(|x| x.trim().to_lowercase()).filter(|x| !crate::perms::expand(&[x.as_str()]).is_empty()).fold(Vec::new(), |mut acc, x| {
            if !acc.contains(&x) {
                acc.push(x);
            }
            acc
        });
        if scopes.len() < wanted.len() {
            tracing::warn!(target: "kyrios_web", %login, "allowlist do Electron: escopos fora do catálogo ignorados");
        }
        users.push(WebUser { github_id: None, login, scopes });
    }
    let imported = !users.is_empty();
    update(conn, |acc| {
        if imported && acc.users.is_empty() {
            acc.enabled = settings.get("ApiEnabled").and_then(|v| v.as_bool()).unwrap_or(false);
            acc.bind_all = settings.get("ApiBindAll").and_then(|v| v.as_bool()).unwrap_or(false);
            acc.port = settings.get("ApiPort").and_then(|v| v.as_u64()).and_then(|p| u16::try_from(p).ok()).filter(|p| *p >= 1024).unwrap_or(DEFAULT_PORT);
            acc.users = users;
        }
        Ok(())
    })
    .await?;
    if imported {
        tracing::info!(target: "audit", action = "web.access.importLegacy", via = "migration", "allowlist do painel web trazida do Electron");
    }
    conn.execute("INSERT INTO app_meta (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO NOTHING", params![LEGACY_MARKER, imported.to_string()]).await?;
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

/// Lê, aplica `f` e grava numa transação só. Ler fora e gravar depois perdia
/// a mudança de quem gravou no meio: a pessoa removida na janela enquanto
/// concluía o login voltava com os escopos quando o login gravava o id.
/// Grava só se `f` mudou alguma coisa; erro de `f` não grava nada.
pub async fn update<T>(conn: &Connection, f: impl FnOnce(&mut WebAccess) -> Result<T>) -> Result<T> {
    let tx = kyrios_core::db::transaction(conn).await?;
    let before = load(&tx).await?;
    let mut acc = before.clone();
    let out = f(&mut acc)?;
    if acc != before {
        save(&tx, &acc).await?;
    }
    tx.commit().await?;
    Ok(out)
}

pub async fn save(conn: &Connection, a: &WebAccess) -> Result<()> {
    conn.execute("INSERT INTO app_meta (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value", params![KEY, serde_json::to_string(a)?])
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A janela remove/cadastra enquanto outro (o login no painel) está no
    /// meio da sua leitura-e-gravação: nenhuma das duas mudanças se perde.
    /// Antes (ler fora, gravar depois) o segundo lia o estado velho e
    /// regravava por cima.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn atualizacao_concorrente_nao_se_perde() {
        let db = kyrios_core::db::Db::open(&kyrios_core::db::DbConfig::Memory).await.unwrap();
        let held = kyrios_core::db::transaction(db.conn()).await.unwrap();
        let conn = db.conn().clone();
        let other = tokio::spawn(async move { update(&conn, |a| a.add_user("bob")).await });
        tokio::time::sleep(std::time::Duration::from_millis(150)).await;
        let mut a = load(&held).await.unwrap();
        a.add_user("carol").unwrap();
        save(&held, &a).await.unwrap();
        held.commit().await.unwrap();
        other.await.unwrap().unwrap();
        let logins: Vec<String> = load(db.conn()).await.unwrap().users.into_iter().map(|u| u.login).collect();
        assert_eq!(logins, ["carol", "bob"]);
    }

    #[tokio::test]
    async fn erro_na_mudanca_nao_grava() {
        let db = kyrios_core::db::Db::open(&kyrios_core::db::DbConfig::Memory).await.unwrap();
        update(db.conn(), |a| a.add_user("bob")).await.unwrap();
        let e = update(db.conn(), |a| {
            a.remove_user("bob")?;
            a.add_user("-ruim")
        })
        .await;
        assert!(e.is_err());
        assert_eq!(load(db.conn()).await.unwrap().users.len(), 1);
    }

    async fn legacy(json: &str) -> (kyrios_core::db::Db, WebAccess, bool) {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("profiles")).unwrap();
        std::fs::write(dir.path().join("profiles/default.json"), json).unwrap();
        let db = kyrios_core::db::Db::open(&kyrios_core::db::DbConfig::Memory).await.unwrap();
        let ok = import_legacy(db.conn(), dir.path()).await.unwrap();
        assert!(!import_legacy(db.conn(), dir.path()).await.unwrap(), "roda uma vez só");
        let a = load(db.conn()).await.unwrap();
        (db, a, ok)
    }

    #[tokio::test]
    async fn importa_allowlist_do_electron_com_a_mesma_semantica() {
        // Sem WebUserPermissions: todos fazem tudo.
        let (_d, a, ok) = legacy(r#"{"WebAllowedUsers":"Carol, bob","ApiEnabled":true,"ApiPort":7700,"ApiBindAll":true}"#).await;
        assert!(ok && a.enabled && a.bind_all && a.port == 7700);
        assert_eq!(a.users.iter().map(|u| (u.login.as_str(), u.scopes.clone())).collect::<Vec<_>>(), vec![("carol", vec!["*".to_string()]), ("bob", vec!["*".to_string()])]);
        assert!(a.users.iter().all(|u| u.github_id.is_none()));
        // Com permissões: entrada própria, senão default, senão nada; escopo desconhecido cai.
        let (_d, a, _) = legacy(r#"{"WebAllowedUsers":["carol","bob","eve","-ruim"],"WebUserPermissions":{"carol":["tasks:view","tasks:explodir"],"default":"monitor:view"}}"#).await;
        assert_eq!(a.users.len(), 3);
        assert_eq!(a.users[0].scopes, vec!["tasks:view"]);
        assert_eq!(a.users[1].scopes, vec!["monitor:view"]);
        assert!(!a.enabled, "painel continua desligado se o Electron não o ligava");
        let (_d, a, _) = legacy(r#"{"WebAllowedUsers":["carol","eve"],"WebUserPermissions":{"carol":["*"]}}"#).await;
        assert!(a.users[1].scopes.is_empty());
        let (_d, a, ok) = legacy(r#"{}"#).await;
        assert!(!ok && a.users.is_empty());
    }

    #[tokio::test]
    async fn importacao_nao_sobrescreve_lista_ja_editada() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("profiles")).unwrap();
        std::fs::write(dir.path().join("profiles/default.json"), r#"{"WebAllowedUsers":["mallory"],"ApiEnabled":true}"#).unwrap();
        let db = kyrios_core::db::Db::open(&kyrios_core::db::DbConfig::Memory).await.unwrap();
        update(db.conn(), |a| a.add_user("carol")).await.unwrap();
        import_legacy(db.conn(), dir.path()).await.unwrap();
        let a = load(db.conn()).await.unwrap();
        assert_eq!(a.users.iter().map(|u| u.login.as_str()).collect::<Vec<_>>(), ["carol"]);
        assert!(!a.enabled);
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
    fn cadastro_valida_login_escopo_e_porta() {
        let mut a = WebAccess::default();
        a.add_user("@Carol-Dev").unwrap();
        assert_eq!(a.users[0].login, "carol-dev");
        assert!(a.users[0].scopes.is_empty());
        assert!(a.add_user("carol-dev").is_err());
        for bad in ["", "-x", "x-", "a b", "a/b", &"a".repeat(40)] {
            assert!(a.add_user(bad).is_err(), "{bad}");
        }
        a.set_scopes("CAROL-DEV", &["Tasks:View", "tasks:view", "*:view"]).unwrap();
        assert_eq!(a.users[0].scopes, vec!["tasks:view", "*:view"]);
        assert!(a.set_scopes("carol-dev", &["tasks:explode"]).is_err());
        assert!(a.set_scopes("ninguem", &["*"]).is_err());
        assert!(a.set_server(true, 80, false).is_err());
        a.set_server(true, 8443, true).unwrap();
        assert!(a.enabled && a.bind_all && a.port == 8443);
        a.remove_user("carol-dev").unwrap();
        assert!(a.users.is_empty());
    }
}
