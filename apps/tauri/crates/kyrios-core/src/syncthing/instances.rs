//! Instâncias extras do Syncthing: a "cópia local".
//!
//! Sincronizar uma pasta com outro lugar do mesmo PC (um HD externo) é, no
//! Syncthing, uma segunda instância com home e certificado próprios — o
//! device ID mora no certificado. Uma instância não aponta a mesma pasta para
//! dois destinos, e duas pastas no mesmo índice fariam o daemon brigar consigo.
//! As duas se pareiam pelo mesmo caminho de autorização por GitHub das máquinas
//! remotas: nada de espelhar em disco por fora do protocolo.
//!
//! A lista fica no `app_meta` (`syncthing_instances`), que GUI e serviço leem.
//! A instância padrão é implícita: é a que já existe, e removê-la derrubaria o
//! pareamento de todo mundo.

use std::path::{Path, PathBuf};

use libsql::{params, Connection};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{Error, Result};

pub const DEFAULT_ID: &str = "default";
const KEY: &str = "syncthing_instances";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Instance {
    pub id: String,
    pub name: String,
    pub home: PathBuf,
}

/// Mesmo slug do Electron (`syncthingHome`): o home importado bate com o que
/// ele criou.
pub fn slugify(name: &str) -> String {
    let mut out = String::new();
    for c in name.to_lowercase().chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            out.push(c);
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    out.trim_matches('-').chars().take(48).collect::<String>().trim_matches('-').to_string()
}

pub fn home_for(id: &str) -> PathBuf {
    if id == DEFAULT_ID {
        super::home()
    } else {
        crate::paths::data_dir().join(format!("syncthing-{id}"))
    }
}

pub fn default_instance() -> Instance {
    Instance { id: DEFAULT_ID.into(), name: "Local".into(), home: super::home() }
}

pub struct InstanceRepo<'a>(pub &'a Connection);

impl InstanceRepo<'_> {
    /// Só as extras. O home é sempre recalculado do id: o daemon gera
    /// certificado e roda dentro dele, e um caminho gravado no banco poderia
    /// apontar para qualquer lugar do disco.
    pub async fn extras(&self) -> Result<Vec<Instance>> {
        let mut rows = self.0.query("SELECT value FROM app_meta WHERE key = ?1", params![KEY]).await?;
        Ok(match rows.next().await? {
            Some(r) => serde_json::from_str::<Vec<Instance>>(&r.get::<String>(0)?)
                .unwrap_or_default()
                .into_iter()
                .filter(|i| i.id != DEFAULT_ID && !i.id.is_empty() && slugify(&i.id) == i.id)
                .map(|mut i| {
                    i.home = home_for(&i.id);
                    i
                })
                .collect(),
            None => vec![],
        })
    }

    pub async fn list(&self) -> Result<Vec<Instance>> {
        let mut all = vec![default_instance()];
        all.extend(self.extras().await?);
        Ok(all)
    }

    pub async fn get(&self, id: &str) -> Result<Instance> {
        self.list().await?.into_iter().find(|i| i.id == id).ok_or_else(|| Error::Network("network.instanceNotFound".into()))
    }

    async fn save(&self, list: &[Instance]) -> Result<()> {
        self.0
            .execute("INSERT INTO app_meta (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value", params![KEY, serde_json::to_string(list)?])
            .await?;
        Ok(())
    }

    /// Registra; quem chama gera o perfil antes (sem perfil não há device ID
    /// para parear).
    pub async fn add(&self, name: &str) -> Result<Instance> {
        let name = name.trim();
        let id = slugify(name);
        if id.is_empty() {
            return Err(Error::Network("network.instanceNeedsName".into()));
        }
        if id == DEFAULT_ID || self.list().await?.iter().any(|i| i.id == id) {
            return Err(Error::Network("network.instanceExists".into()));
        }
        let inst = Instance { home: home_for(&id), id, name: name.chars().take(80).collect() };
        let mut list = self.extras().await?;
        list.push(inst.clone());
        self.save(&list).await?;
        Ok(inst)
    }

    /// Para a importação do Electron: registra como estava.
    pub async fn insert_raw(&self, inst: Instance) -> Result<bool> {
        let mut list = self.extras().await?;
        if inst.id == DEFAULT_ID || list.iter().any(|i| i.id == inst.id) {
            return Ok(false);
        }
        list.push(inst);
        self.save(&list).await?;
        Ok(true)
    }

    /// Tira da lista. O home fica no disco: o certificado É a identidade
    /// pareada, e apagá-lo não tem volta.
    pub async fn remove(&self, id: &str) -> Result<Instance> {
        if id == DEFAULT_ID {
            return Err(Error::Network("network.cannotRemoveDefault".into()));
        }
        let mut list = self.extras().await?;
        let pos = list.iter().position(|i| i.id == id).ok_or_else(|| Error::Network("network.instanceNotFound".into()))?;
        let gone = list.remove(pos);
        self.save(&list).await?;
        Ok(gone)
    }
}

const B32: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

fn base32(data: &[u8]) -> String {
    let mut out = String::new();
    let (mut buf, mut bits) = (0u32, 0u32);
    for &b in data {
        buf = (buf << 8) | b as u32;
        bits += 8;
        while bits >= 5 {
            out.push(B32[((buf >> (bits - 5)) & 31) as usize] as char);
            bits -= 5;
        }
    }
    if bits > 0 {
        out.push(B32[((buf << (5 - bits)) & 31) as usize] as char);
    }
    out
}

/// Dígito de verificação Luhn mod 32 do Syncthing (`luhnBase32.generate`).
fn luhn32(s: &str) -> char {
    let (mut factor, mut sum) = (1usize, 0usize);
    for c in s.bytes() {
        let cp = B32.iter().position(|&x| x == c).unwrap_or(0);
        let addend = factor * cp;
        factor = if factor == 2 { 1 } else { 2 };
        sum += addend / 32 + addend % 32;
    }
    B32[(32 - sum % 32) % 32] as char
}

/// Device ID = SHA-256 do certificado (DER), base32, Luhn a cada 13
/// caracteres, grupos de 7. Calculado do cert.pem porque o config.xml lista
/// primeiro os dispositivos das pastas: o primeiro `<device id=` (o que o
/// Electron lia) pode ser o de outra máquina.
pub fn device_id_from_der(der: &[u8]) -> String {
    let b = base32(&Sha256::digest(der));
    let mut with_check = String::new();
    for chunk in b.as_bytes().chunks(13) {
        let s = std::str::from_utf8(chunk).unwrap_or_default();
        with_check.push_str(s);
        with_check.push(luhn32(s));
    }
    with_check.as_bytes().chunks(7).map(|c| std::str::from_utf8(c).unwrap_or_default()).collect::<Vec<_>>().join("-")
}

pub fn device_id(home: &Path) -> Option<String> {
    use base64::Engine;
    let pem = std::fs::read_to_string(home.join("cert.pem")).ok()?;
    let body: String = pem
        .lines()
        .skip_while(|l| !l.starts_with("-----BEGIN CERTIFICATE"))
        .skip(1)
        .take_while(|l| !l.starts_with("-----END"))
        .collect();
    let der = base64::engine::general_purpose::STANDARD.decode(body.trim()).ok()?;
    Some(device_id_from_der(&der))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{Db, DbConfig};

    #[test]
    fn slug_igual_ao_do_electron() {
        assert_eq!(slugify("HD Externo #2"), "hd-externo-2");
        assert_eq!(slugify("  --Ção!! "), "o");
        assert_eq!(slugify("..\\..\\x"), "x");
        assert_eq!(slugify("***"), "");
    }

    #[test]
    fn base32_rfc4648() {
        assert_eq!(base32(b"foobar"), "MZXW6YTBOI");
        assert_eq!(base32(b"f"), "MY");
    }

    #[test]
    fn luhn_bate_com_ids_reais_do_syncthing() {
        // IDs válidos tirados da documentação/testes do Syncthing: tirando
        // o dígito de cada grupo de 14 e recalculando, tem que dar o mesmo.
        for id in ["MFZWI3D-BONSGYC-YLTMRWG-C43ENR5-QXGZDMM-FZWI3DP-BONSGYY-LTMRWAD", "P56IOI7-MZJNU2Y-IQGDREY-DM2MGTI-MGL3BXN-PQ6W5BM-TBBZ4TJ-XZWICQ2"] {
            let raw: String = id.chars().filter(|c| *c != '-').collect();
            for g in raw.as_bytes().chunks(14) {
                let g = std::str::from_utf8(g).unwrap();
                assert_eq!(luhn32(&g[..13]), g.chars().last().unwrap(), "{id}");
            }
        }
    }

    #[test]
    fn formato_do_device_id() {
        let id = device_id_from_der(b"qualquer certificado");
        assert_eq!(id.len(), 63);
        assert!(crate::syncthing::auth::is_valid_device_id(&id), "{id}");
        let d = tempfile::tempdir().unwrap();
        assert!(device_id(d.path()).is_none());
        std::fs::write(d.path().join("cert.pem"), "-----BEGIN CERTIFICATE-----\ncXVhbHF1ZXIgY2VydGlmaWNhZG8=\n-----END CERTIFICATE-----\n").unwrap();
        assert_eq!(device_id(d.path()).as_deref(), Some(id.as_str()));
    }

    #[tokio::test]
    async fn padrao_e_implicita_e_nao_sai() {
        let db = Db::open(&DbConfig::Memory).await.unwrap();
        let r = InstanceRepo(db.conn());
        assert_eq!(r.list().await.unwrap().len(), 1);
        let i = r.add("HD Externo").await.unwrap();
        assert_eq!(i.id, "hd-externo");
        assert!(i.home.ends_with("syncthing-hd-externo"));
        assert!(r.add("hd externo").await.is_err(), "mesmo slug");
        assert!(r.add("Default").await.is_err());
        assert!(r.add("!!").await.is_err());
        assert!(r.remove(DEFAULT_ID).await.is_err());
        assert_eq!(r.list().await.unwrap().len(), 2);
        r.remove("hd-externo").await.unwrap();
        assert_eq!(r.list().await.unwrap().len(), 1);
    }
}
