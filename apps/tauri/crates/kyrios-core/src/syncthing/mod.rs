//! Rede de sincronismo: um daemon Syncthing local, controlado pela API REST
//! em loopback, com a política de autorização de dispositivos do Kyrios.
//!
//! O Syncthing é GPLv3 e não entra no instalador (o Kyrios é MIT): é
//! dependência de sistema, como o NSSM.

pub mod auth;
pub mod client;
pub mod compress;
pub mod daemon;
pub mod github;
pub mod hooks;
pub mod installer;
pub mod instances;
pub mod model;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use libsql::Connection;
use reqwest::Method;
use serde::Serialize;
use serde_json::{json, Value};
use tokio::sync::Mutex;

use auth::{Actor, AuthRepo, DeviceAuth};
use client::{enc, Client};
use daemon::{Daemon, DaemonStatus};
use model::{Overview, RateTracker};

use crate::{Error, Result};

pub fn home() -> PathBuf {
    crate::paths::data_dir().join("syncthing")
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderView {
    /// Objeto do Syncthing normalizado, com todos os campos.
    pub folder: Value,
    /// Compartilhada só com dispositivos autorizados.
    pub authorized: bool,
    /// Fração sincronizada (0–100); `None` se o daemon não soube dizer.
    pub completion: Option<f64>,
    pub state: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceView {
    pub device: Value,
    pub authorized: bool,
    pub auth: Option<DeviceAuth>,
    pub connected: bool,
    pub last_seen: String,
    /// Esta máquina (aparece na lista de dispositivos do próprio Syncthing).
    pub is_self: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstanceView {
    pub id: String,
    pub name: String,
    pub home: PathBuf,
    /// Vazio enquanto o perfil não foi gerado.
    pub device_id: String,
    pub running: bool,
    pub port: Option<u16>,
    pub is_default: bool,
}

pub struct Network {
    conn: Connection,
    pub daemon: Daemon,
    /// Pastas que nunca podem ser compartilhadas (home do Syncthing, dados do
    /// Kyrios, instalação).
    reserved: Vec<PathBuf>,
    tracker: Mutex<RateTracker>,
    /// Um `Daemon` por instância extra: a trava de start/stop é dele, e
    /// recriar a cada chamada deixaria dois starts simultâneos passarem.
    extra: Mutex<HashMap<String, Arc<Daemon>>>,
}

impl Network {
    pub fn new(conn: Connection, daemon: Daemon) -> Self {
        let mut reserved = vec![daemon.home.clone(), crate::paths::data_dir()];
        if let Some(dir) = std::env::current_exe().ok().and_then(|p| p.parent().map(PathBuf::from)) {
            reserved.push(dir);
        }
        Self { conn, daemon, reserved, tracker: Mutex::new(RateTracker::default()), extra: Mutex::new(HashMap::new()) }
    }

    pub fn with_reserved(mut self, extra: PathBuf) -> Self {
        self.reserved.push(extra);
        self
    }

    pub async fn status(&self) -> DaemonStatus {
        self.daemon.status().await
    }

    async fn client(&self) -> Result<Client> {
        self.daemon.find_running().await.map(|(c, _)| c).ok_or_else(|| Error::Network("network.notRunning".into()))
    }

    pub async fn start(&self) -> Result<bool> {
        let (_, already) = self.daemon.start().await?;
        Ok(already)
    }

    pub async fn stop(&self) -> Result<bool> {
        self.daemon.stop().await
    }

    pub async fn overview(&self) -> Result<Overview> {
        let c = self.client().await?;
        let status = c.get("/rest/system/status").await?;
        let conns = c.get("/rest/system/connections").await.unwrap_or(Value::Null);
        let version = c.get("/rest/system/version").await.unwrap_or(Value::Null);
        let mut db = Vec::new();
        for f in c.get("/rest/config/folders").await?.as_array().cloned().unwrap_or_default() {
            if let Some(id) = f.get("id").and_then(Value::as_str) {
                if let Ok(s) = c.get(&format!("/rest/db/status?folder={}", enc(id))).await {
                    db.push(s);
                }
            }
        }
        let total = conns.get("total").cloned().unwrap_or(Value::Null);
        let rates = self.tracker.lock().await.sample(
            total.get("inBytesTotal").and_then(Value::as_u64).unwrap_or(0),
            total.get("outBytesTotal").and_then(Value::as_u64).unwrap_or(0),
            std::time::Instant::now(),
        );
        Ok(model::overview(&status, &conns, &version, &db, rates, chrono::Utc::now()))
    }

    pub async fn registry(&self) -> Result<Vec<DeviceAuth>> {
        AuthRepo(&self.conn).list().await
    }

    async fn my_id(&self, c: &Client) -> String {
        c.get("/rest/system/status").await.ok().and_then(|s| s.get("myID").and_then(Value::as_str).map(String::from)).unwrap_or_default()
    }

    pub async fn folders(&self) -> Result<Vec<FolderView>> {
        let c = self.client().await?;
        let reg = self.registry().await?;
        let me = self.my_id(&c).await;
        let mut out = Vec::new();
        for f in c.get("/rest/config/folders").await?.as_array().cloned().unwrap_or_default() {
            let folder = model::normalize_folder(&f);
            let id = folder["id"].as_str().unwrap_or_default().to_string();
            let others: Vec<String> = model::folder_device_ids(&folder).into_iter().filter(|d| *d != me).collect();
            let completion = c.get(&format!("/rest/db/completion?folder={}", enc(&id))).await.ok().and_then(|v| v.get("completion").and_then(Value::as_f64));
            let state = c.get(&format!("/rest/db/status?folder={}", enc(&id))).await.ok().and_then(|v| v.get("state").and_then(Value::as_str).map(String::from)).unwrap_or_default();
            out.push(FolderView { authorized: auth::unauthorized(&reg, others.iter().map(String::as_str)).is_empty(), folder, completion, state });
        }
        Ok(out)
    }

    /// Grava a pasta. Última barreira antes do dado cruzar a rede.
    pub async fn save_folder(&self, input: &Value) -> Result<Value> {
        let c = self.client().await?;
        let mut folder = model::normalize_folder(input);
        let id = folder["id"].as_str().unwrap_or_default().to_string();
        if id.is_empty() || id.len() > 256 {
            return Err(Error::Network("network.folderNeedsId".into()));
        }
        let path = model::validate_folder_path(folder["path"].as_str().unwrap_or_default(), &self.reserved).map_err(|e| Error::Network(e.into()))?;
        folder["path"] = json!(path);
        let me = self.my_id(&c).await;
        let ids: Vec<String> = model::folder_device_ids(&folder).into_iter().filter(|d| *d != me).collect();
        let blocked = auth::unauthorized(&self.registry().await?, ids.iter().map(String::as_str));
        if !blocked.is_empty() {
            return Err(Error::Network(format!("network.deviceNotAuthorized|{}", blocked.join(", "))));
        }
        c.req(Method::PUT, &format!("/rest/config/folders/{}", enc(&id)), Some(&folder)).await?;
        Ok(folder)
    }

    pub async fn delete_folder(&self, id: &str) -> Result<()> {
        self.client().await?.req(Method::DELETE, &format!("/rest/config/folders/{}", enc(id)), None).await?;
        // Sem a pasta, tarefa e compactação presas a ela não têm o que vigiar.
        hooks::HooksRepo(&self.conn).set(id, hooks::FolderHooks::default()).await
    }

    /// Retoma a pasta (o pré-sincronismo bloqueante a pausa quando falha).
    pub async fn resume_folder(&self, id: &str) -> Result<()> {
        self.client().await?.req(Method::PATCH, &format!("/rest/config/folders/{}", enc(id)), Some(&json!({ "paused": false }))).await.map(|_| ())
    }

    pub async fn folder_hooks(&self) -> Result<std::collections::BTreeMap<String, hooks::FolderHooks>> {
        hooks::HooksRepo(&self.conn).all().await
    }

    /// O caminho vem do Syncthing, nunca da tela: é contra ele que a
    /// compactação é validada (container fora da pasta).
    async fn folder_path(&self, c: &Client, id: &str) -> Result<String> {
        use hooks::Probe;
        c.folder_path(id).await.ok_or_else(|| Error::Network("network.folderNotFound".into()))
    }

    pub async fn save_folder_hooks(&self, id: &str, input: &hooks::FolderHooks) -> Result<hooks::FolderHooks> {
        let c = self.client().await?;
        let path = self.folder_path(&c, id).await?;
        let h = hooks::validate(&self.conn, input, &path).await?;
        hooks::HooksRepo(&self.conn).set(id, h.clone()).await?;
        Ok(h)
    }

    /// Compactar agora, com a política GRAVADA (a tela salva antes): o ciclo
    /// automático e o manual nunca usam políticas diferentes.
    pub async fn compress_folder(&self, id: &str) -> Result<compress::Outcome> {
        let c = self.client().await?;
        let policy = hooks::HooksRepo(&self.conn).get(id).await?.compression;
        if policy.mode == compress::Mode::None {
            return Err(Error::Network("network.compression.off".into()));
        }
        hooks::compress_folder(&self.conn, &c, &compress::Compressor::configured(&self.conn).await, id, &policy).await.ok_or_else(|| Error::Network("network.folderNotFound".into()))
    }

    pub async fn restore_folder(&self, id: &str) -> Result<compress::Outcome> {
        let c = self.client().await?;
        let path = self.folder_path(&c, id).await?;
        let policy = hooks::HooksRepo(&self.conn).get(id).await?.compression;
        let key = format!("stcompress:{id}");
        let pid = std::process::id();
        if !crate::retention::repo::try_lock(&self.conn, &key, pid).await? {
            return Err(Error::Network("network.compression.busy".into()));
        }
        let o = compress::Compressor::configured(&self.conn).await.restore(std::path::Path::new(&path), &policy).await;
        let _ = crate::retention::repo::unlock(&self.conn, &key, pid).await;
        if o.ok {
            tracing::info!(target: "audit", folder = %id, files = o.added, "pasta da rede restaurada do container");
        }
        Ok(o)
    }

    // ─── Instâncias extras ───

    async fn daemon_for(&self, id: &str) -> Result<Arc<Daemon>> {
        let inst = instances::InstanceRepo(&self.conn).get(id).await?;
        if inst.id == instances::DEFAULT_ID {
            return Err(Error::Network("network.instanceIsDefault".into()));
        }
        let mut map = self.extra.lock().await;
        let d = map.entry(inst.id.clone()).or_insert_with(|| {
            let mut d = Daemon::new(inst.home.clone());
            d.binary = self.daemon.binary.clone();
            d.base_port = self.daemon.base_port;
            Arc::new(d)
        });
        Ok(d.clone())
    }

    pub async fn instances(&self) -> Result<Vec<InstanceView>> {
        let mut out = Vec::new();
        for i in instances::InstanceRepo(&self.conn).list().await? {
            let is_default = i.id == instances::DEFAULT_ID;
            let found = if is_default { self.daemon.find_running().await } else { self.daemon_for(&i.id).await?.find_running().await };
            out.push(InstanceView {
                device_id: instances::device_id(&i.home).unwrap_or_default(),
                running: found.is_some(),
                port: found.map(|(c, _)| c.port),
                is_default,
                id: i.id,
                name: i.name,
                home: i.home,
            });
        }
        Ok(out)
    }

    /// Cria e já gera o perfil: sem ele não há device ID para autorizar.
    pub async fn create_instance(&self, name: &str) -> Result<InstanceView> {
        if self.daemon.installed().await.is_none() {
            return Err(Error::Network("network.notInstalled".into()));
        }
        let inst = instances::InstanceRepo(&self.conn).add(name).await?;
        if let Err(e) = self.daemon_for(&inst.id).await?.ensure_generated().await {
            let _ = instances::InstanceRepo(&self.conn).remove(&inst.id).await;
            self.extra.lock().await.remove(&inst.id);
            return Err(e);
        }
        tracing::info!(target: "audit", instance = %inst.id, "instância extra do Syncthing criada");
        Ok(InstanceView { device_id: instances::device_id(&inst.home).unwrap_or_default(), running: false, port: None, is_default: false, id: inst.id, name: inst.name, home: inst.home })
    }

    /// Para o daemon dela e tira da lista; o home fica no disco.
    pub async fn remove_instance(&self, id: &str) -> Result<()> {
        let d = self.daemon_for(id).await?;
        d.stop().await?;
        instances::InstanceRepo(&self.conn).remove(id).await?;
        self.extra.lock().await.remove(id);
        tracing::info!(target: "audit", instance = %id, "instância extra do Syncthing removida");
        Ok(())
    }

    pub async fn start_instance(&self, id: &str) -> Result<bool> {
        Ok(self.daemon_for(id).await?.start().await?.1)
    }

    pub async fn stop_instance(&self, id: &str) -> Result<bool> {
        self.daemon_for(id).await?.stop().await
    }

    pub async fn rescan(&self, id: &str) -> Result<()> {
        self.client().await?.req(Method::POST, &format!("/rest/db/scan?folder={}", enc(id)), None).await.map(|_| ())
    }

    pub async fn ignores(&self, id: &str) -> Result<Vec<String>> {
        let v = self.client().await?.get(&format!("/rest/db/ignores?folder={}", enc(id))).await?;
        Ok(v.get("ignore").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(String::from).collect()).unwrap_or_default())
    }

    pub async fn save_ignores(&self, id: &str, lines: &[String]) -> Result<()> {
        let body = json!({ "ignore": lines });
        self.client().await?.req(Method::POST, &format!("/rest/db/ignores?folder={}", enc(id)), Some(&body)).await.map(|_| ())
    }

    /// Dispositivos do Syncthing e os autorizados que ainda não estão nele.
    pub async fn devices(&self) -> Result<Vec<DeviceView>> {
        let reg = self.registry().await?;
        let Ok(c) = self.client().await else {
            return Ok(reg
                .into_iter()
                .map(|a| DeviceView { device: json!({"deviceID": a.device_id, "name": a.name}), authorized: true, auth: Some(a), connected: false, last_seen: String::new(), is_self: false })
                .collect());
        };
        let me = self.my_id(&c).await;
        let conns = c.get("/rest/system/connections").await.unwrap_or(Value::Null);
        let stats = c.get("/rest/stats/device").await.unwrap_or(Value::Null);
        let mut out = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for d in c.get("/rest/config/devices").await?.as_array().cloned().unwrap_or_default() {
            let device = model::normalize_device(&d);
            let id = device.get("deviceID").and_then(Value::as_str).unwrap_or_default().to_string();
            seen.insert(id.clone());
            let a = reg.iter().find(|e| e.device_id == id).cloned();
            out.push(DeviceView {
                authorized: a.is_some(),
                auth: a,
                connected: conns.pointer(&format!("/connections/{id}/connected")).and_then(Value::as_bool).unwrap_or(false),
                last_seen: stats.pointer(&format!("/{id}/lastSeen")).and_then(Value::as_str).unwrap_or_default().into(),
                is_self: id == me,
                device,
            });
        }
        for a in reg.into_iter().filter(|a| !seen.contains(&a.device_id)) {
            out.push(DeviceView { device: json!({"deviceID": a.device_id, "name": a.name}), authorized: true, auth: Some(a), connected: false, last_seen: String::new(), is_self: false });
        }
        Ok(out)
    }

    /// Autoriza e, com o daemon de pé, inclui o dispositivo no Syncthing.
    pub async fn authorize(&self, device_id: &str, name: &str, actor: &Actor) -> Result<DeviceAuth> {
        let e = AuthRepo(&self.conn).authorize(device_id, name, actor).await?;
        if let Ok(c) = self.client().await {
            let path = format!("/rest/config/devices/{}", enc(&e.device_id));
            if c.call(Method::GET, &path, None).await.is_err() {
                let body = json!({ "deviceID": e.device_id, "name": e.name, "addresses": ["dynamic"] });
                c.req(Method::PUT, &path, Some(&body)).await?;
            }
        }
        tracing::info!(target: "audit", device = %e.device_id, actor = %actor.label(), "dispositivo autorizado na rede");
        Ok(e)
    }

    /// Revogar tira o dispositivo também do Syncthing: só apagar o registro
    /// deixaria as pastas já compartilhadas trocando dados com ele.
    pub async fn revoke(&self, device_id: &str, actor: Option<&Actor>) -> Result<()> {
        let id = auth::normalize_device_id(device_id);
        AuthRepo(&self.conn).revoke(&id).await?;
        if let Ok(c) = self.client().await {
            if self.my_id(&c).await != id {
                let _ = c.call(Method::DELETE, &format!("/rest/config/devices/{}", enc(&id)), None).await;
            }
        }
        tracing::info!(target: "audit", device = %id, actor = %actor.map(Actor::label).unwrap_or_else(|| "unauthenticated".into()), "dispositivo revogado na rede");
        Ok(())
    }
}
