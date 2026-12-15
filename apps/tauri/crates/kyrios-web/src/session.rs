//! Sessões do painel: id aleatório num cookie assinado com HMAC, mapa no servidor.
//!
//! O cookie não carrega identidade nem escopo — só o id. Quem a pessoa é e o
//! que pode fazer é relido a cada requisição, então tirar alguém da allowlist
//! derruba a sessão na próxima chamada, sem esperar o cookie expirar.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use hmac::{Hmac, Mac};
use kyrios_core::syncthing::auth::Actor;
use libsql::{params, Connection};
use rand::RngCore;
use sha2::Sha256;

type HmacSha256 = Hmac<Sha256>;

pub const COOKIE: &str = "kyrios_sid";
pub const TTL: Duration = Duration::from_secs(12 * 3600);
const SECRET_KEY: &str = "web_session_secret";

pub fn random_hex(bytes: usize) -> String {
    let mut b = vec![0u8; bytes];
    rand::rngs::OsRng.fill_bytes(&mut b);
    hex::encode(b)
}

#[derive(Debug, Clone)]
pub struct Session {
    pub actor: Actor,
    pub ip: String,
    created: Instant,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub last_seen: chrono::DateTime<chrono::Utc>,
}

/// O que a janela mostra em "sessões ativas": nada que reabra a sessão.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SessionInfo {
    pub github_id: i64,
    pub login: String,
    pub ip: String,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub last_seen: chrono::DateTime<chrono::Utc>,
}

pub struct Sessions {
    secret: Vec<u8>,
    map: Mutex<HashMap<String, Session>>,
}

impl Sessions {
    pub fn new(secret: Vec<u8>) -> Self {
        Self { secret, map: Mutex::new(HashMap::new()) }
    }

    /// Segredo persistido: sessões sobrevivem a reiniciar o serviço.
    pub async fn load(conn: &Connection) -> kyrios_core::Result<Self> {
        let mut rows = conn.query("SELECT value FROM app_meta WHERE key = ?1", params![SECRET_KEY]).await?;
        let existing = match rows.next().await? {
            Some(r) => hex::decode(r.get::<String>(0)?).ok().filter(|s| s.len() >= 32),
            None => None,
        };
        let secret = match existing {
            Some(s) => s,
            None => {
                let s = random_hex(32);
                conn.execute("INSERT INTO app_meta (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value", params![SECRET_KEY, s.clone()])
                    .await?;
                hex::decode(s).expect("hex")
            }
        };
        Ok(Self::new(secret))
    }

    fn mac(&self, label: &str, sid: &str) -> HmacSha256 {
        let mut m = HmacSha256::new_from_slice(&self.secret).expect("hmac aceita qualquer chave");
        m.update(label.as_bytes());
        m.update(b":");
        m.update(sid.as_bytes());
        m
    }

    fn sign(&self, label: &str, sid: &str) -> String {
        hex::encode(self.mac(label, sid).finalize().into_bytes())
    }

    /// `verify_slice` compara em tempo constante: a assinatura não se adivinha byte a byte.
    fn verify(&self, label: &str, sid: &str, sig_hex: &str) -> bool {
        match hex::decode(sig_hex) {
            Ok(sig) => self.mac(label, sid).verify_slice(&sig).is_ok(),
            Err(_) => false,
        }
    }

    /// Abre a sessão e devolve o valor do cookie.
    pub fn create(&self, actor: Actor, ip: &str) -> String {
        let sid = random_hex(32);
        self.map.lock().unwrap().insert(sid.clone(), Session { actor, ip: ip.to_string(), created: Instant::now(), created_at: chrono::Utc::now(), last_seen: chrono::Utc::now() });
        format!("{sid}.{}", self.sign("sid", &sid))
    }

    /// O id da sessão que o cookie prova, se for válido e não tiver vencido.
    pub fn resolve(&self, cookie: &str) -> Option<(String, Session)> {
        let (sid, sig) = cookie.split_once('.')?;
        if !self.verify("sid", sid, sig) {
            return None;
        }
        let mut map = self.map.lock().unwrap();
        let s = map.get_mut(sid)?;
        if s.created.elapsed() > TTL {
            map.remove(sid);
            return None;
        }
        s.last_seen = chrono::Utc::now();
        Some((sid.to_string(), s.clone()))
    }

    pub fn destroy(&self, sid: &str) {
        self.map.lock().unwrap().remove(sid);
    }

    /// Token anti-CSRF derivado da sessão: não há estado extra a guardar.
    pub fn csrf(&self, sid: &str) -> String {
        self.sign("csrf", sid)
    }

    pub fn csrf_ok(&self, sid: &str, token: &str) -> bool {
        self.verify("csrf", sid, token)
    }

    /// Sessões abertas, mais recentes primeiro.
    pub fn snapshot(&self) -> Vec<SessionInfo> {
        let mut v: Vec<SessionInfo> = self
            .map
            .lock()
            .unwrap()
            .values()
            .filter(|s| s.created.elapsed() <= TTL)
            .map(|s| SessionInfo { github_id: s.actor.github_id, login: s.actor.github_login.clone(), ip: s.ip.clone(), created_at: s.created_at, last_seen: s.last_seen })
            .collect();
        v.sort_by_key(|s| std::cmp::Reverse(s.last_seen));
        v
    }

    pub fn sweep(&self) {
        self.map.lock().unwrap().retain(|_, s| s.created.elapsed() <= TTL);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn actor() -> Actor {
        Actor { github_id: 1, github_login: "a".into(), github_name: String::new(), github_avatar: String::new() }
    }

    #[test]
    fn cookie_adulterado_nao_passa() {
        let s = Sessions::new(vec![7; 32]);
        let c = s.create(actor(), "127.0.0.1");
        let (sid, _) = s.resolve(&c).unwrap();
        let (_, sig) = c.split_once('.').unwrap();
        // Outro sid com a assinatura copiada.
        assert!(s.resolve(&format!("{}.{sig}", random_hex(32))).is_none());
        assert!(s.resolve(&format!("{sid}.00")).is_none());
        assert!(s.resolve(&sid).is_none());
        // Mesma chave em outra instância valida a assinatura, mas a sessão não existe nela.
        assert!(Sessions::new(vec![7; 32]).resolve(&c).is_none());
        // Chave diferente: assinatura inválida.
        assert!(!Sessions::new(vec![8; 32]).csrf_ok(&sid, &s.csrf(&sid)));
        assert!(s.csrf_ok(&sid, &s.csrf(&sid)));
        assert!(!s.csrf_ok(&sid, "zz"));
        s.destroy(&sid);
        assert!(s.resolve(&c).is_none());
    }

    #[tokio::test]
    async fn segredo_persiste() {
        let db = kyrios_core::db::Db::open(&kyrios_core::db::DbConfig::Memory).await.unwrap();
        let a = Sessions::load(db.conn()).await.unwrap();
        let b = Sessions::load(db.conn()).await.unwrap();
        assert_eq!(a.secret, b.secret);
        assert_eq!(a.secret.len(), 32);
    }
}
