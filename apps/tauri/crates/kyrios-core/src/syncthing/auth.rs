//! Quem pode trocar dados com esta máquina.
//!
//! Duas camadas que não se substituem: a criptográfica é do Syncthing (o
//! device ID é a impressão digital do certificado TLS); a de política é nossa —
//! um dispositivo só entra autorizado por uma conta GitHub verificada.
//!
//! A autorização guarda o `id` numérico do GitHub, nunca o @login: o login é
//! texto que o dono troca e que outra pessoa pode registrar depois.
//! E o ator vem sempre da sessão verificada no backend (Device Flow), nunca de
//! um campo mandado pela tela.

use std::sync::OnceLock;

use chrono::Utc;
use libsql::{params, Connection};
use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::{Error, Result};

/// Oito grupos de sete caracteres base32.
pub fn is_valid_device_id(id: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[A-Z2-7]{7}(-[A-Z2-7]{7}){7}$").unwrap()).is_match(id)
}

pub fn normalize_device_id(id: &str) -> String {
    id.trim().to_ascii_uppercase()
}

/// Identidade confirmada pela API do GitHub depois do Device Flow.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Actor {
    pub github_id: i64,
    pub github_login: String,
    pub github_name: String,
    pub github_avatar: String,
}

impl Actor {
    pub fn label(&self) -> String {
        format!("{}#{}", self.github_login, self.github_id)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DeviceAuth {
    #[serde(rename = "deviceID")]
    pub device_id: String,
    pub github_id: i64,
    pub github_login: String,
    pub name: String,
    pub authorized_by: String,
    pub authorized_at: String,
}

pub struct AuthRepo<'a>(pub &'a Connection);

impl AuthRepo<'_> {
    pub async fn list(&self) -> Result<Vec<DeviceAuth>> {
        let mut rows = self
            .0
            .query("SELECT device_id, github_id, github_login, name, authorized_by, authorized_at FROM syncthing_devices ORDER BY authorized_at", ())
            .await?;
        let mut v = Vec::new();
        while let Some(r) = rows.next().await? {
            v.push(DeviceAuth {
                device_id: r.get(0)?,
                github_id: r.get(1)?,
                github_login: r.get(2)?,
                name: r.get(3)?,
                authorized_by: r.get(4)?,
                authorized_at: r.get(5)?,
            });
        }
        Ok(v)
    }

    /// O vínculo é sempre com a conta de quem autoriza: não há campo para
    /// dizer "autorize em nome de outro id".
    pub async fn authorize(&self, device_id: &str, name: &str, actor: &Actor) -> Result<DeviceAuth> {
        let id = normalize_device_id(device_id);
        if !is_valid_device_id(&id) {
            return Err(Error::Network("network.invalidDeviceId".into()));
        }
        if actor.github_id <= 0 {
            return Err(Error::Network("network.loginRequired".into()));
        }
        let e = DeviceAuth {
            device_id: id,
            github_id: actor.github_id,
            github_login: actor.github_login.clone(),
            name: name.trim().chars().take(200).collect(),
            authorized_by: actor.label(),
            authorized_at: Utc::now().to_rfc3339(),
        };
        self.0
            .execute(
                "INSERT OR REPLACE INTO syncthing_devices (device_id, github_id, github_login, name, authorized_by, authorized_at) VALUES (?1,?2,?3,?4,?5,?6)",
                params![e.device_id.clone(), e.github_id, e.github_login.clone(), e.name.clone(), e.authorized_by.clone(), e.authorized_at.clone()],
            )
            .await?;
        Ok(e)
    }

    pub async fn revoke(&self, device_id: &str) -> Result<bool> {
        let n = self.0.execute("DELETE FROM syncthing_devices WHERE device_id = ?1", params![normalize_device_id(device_id)]).await?;
        Ok(n > 0)
    }
}

/// Dispositivos da lista que não estão autorizados. Compartilhar uma pasta
/// com qualquer um deles entregaria os dados a uma máquina que ninguém
/// aprovou: quem chama recusa (falha fechada).
pub fn unauthorized<'a>(registry: &[DeviceAuth], ids: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    ids.into_iter()
        .map(normalize_device_id)
        .filter(|id| !registry.iter().any(|e| e.device_id == *id && e.github_id > 0))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{Db, DbConfig};

    const ID: &str = "MFZWI3D-BONSGYC-YLTMRWG-C43ENR5-QXGZDMM-FZWI3DP-BONSGYY-LTMRWAD";

    fn actor() -> Actor {
        Actor { github_id: 42, github_login: "ana".into(), github_name: "Ana".into(), github_avatar: String::new() }
    }

    #[test]
    fn valida_device_id() {
        assert!(is_valid_device_id(ID));
        assert!(!is_valid_device_id(&ID.to_lowercase()));
        assert!(!is_valid_device_id("ABC"));
        assert!(!is_valid_device_id(&ID.replace('M', "1")));
    }

    #[tokio::test]
    async fn autoriza_com_a_conta_de_quem_pede_e_revoga() {
        let db = Db::open(&DbConfig::Memory).await.unwrap();
        let r = AuthRepo(db.conn());
        let e = r.authorize(&ID.to_lowercase(), " Notebook ", &actor()).await.unwrap();
        assert_eq!((e.device_id.as_str(), e.github_id, e.name.as_str(), e.authorized_by.as_str()), (ID, 42, "Notebook", "ana#42"));
        let reg = r.list().await.unwrap();
        assert!(unauthorized(&reg, [ID]).is_empty());
        let other = ID.replace("MFZWI3D", "AAAAAAA");
        assert_eq!(unauthorized(&reg, [ID, other.as_str()]), vec![other.clone()]);
        assert!(r.revoke(ID).await.unwrap());
        assert_eq!(unauthorized(&r.list().await.unwrap(), [ID]), vec![ID.to_string()]);
    }

    #[tokio::test]
    async fn recusa_id_invalido_e_ator_sem_id() {
        let db = Db::open(&DbConfig::Memory).await.unwrap();
        let r = AuthRepo(db.conn());
        assert!(r.authorize("XYZ", "", &actor()).await.is_err());
        let mut a = actor();
        a.github_id = 0;
        assert!(r.authorize(ID, "", &a).await.is_err());
    }
}
