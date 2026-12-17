//! Tradução do Syncthing para o que a tela mostra.
//!
//! Pastas e dispositivos atravessam como JSON: a config do Syncthing tem dezenas
//! de campos que a tela não edita, e o PUT precisa devolvê-los intactos.
//! Normalizar só garante as invariantes que o Syncthing aceitaria gravar e só
//! acusaria em log depois.

use std::path::{Component, Path, PathBuf};

use serde::Serialize;
use serde_json::{json, Map, Value};

pub const FOLDER_TYPES: [&str; 4] = ["sendreceive", "sendonly", "receiveonly", "receiveencrypted"];
pub const VERSIONING_TYPES: [&str; 4] = ["off", "trashcan", "simple", "staggered"];

fn b(v: Option<&Value>) -> bool {
    matches!(v, Some(Value::Bool(true))) || matches!(v, Some(Value::String(s)) if s == "true")
}

fn pos(v: Option<&Value>, default: f64) -> Value {
    let n = v.and_then(|v| v.as_f64().or_else(|| v.as_str().and_then(|s| s.parse().ok()))).filter(|n| *n > 0.0).unwrap_or(default);
    json!(n as u64)
}

pub fn normalize_folder(input: &Value) -> Value {
    let mut f: Map<String, Value> = input.as_object().cloned().unwrap_or_default();
    let ty = f.get("type").and_then(Value::as_str).filter(|t| FOLDER_TYPES.contains(t)).unwrap_or("sendreceive").to_string();
    for k in ["ignorePerms", "syncOwnership", "sendOwnership", "syncXattrs", "sendXattrs"] {
        let v = b(f.get(k));
        f.insert(k.into(), json!(v));
    }
    let watch = f.get("fsWatcherEnabled").map(|v| b(Some(v))).unwrap_or(true);
    f.insert("fsWatcherEnabled".into(), json!(watch));
    let r = pos(f.get("rescanIntervalS"), 3600.0);
    f.insert("rescanIntervalS".into(), r);
    let d = pos(f.get("fsWatcherDelayS"), 10.0);
    f.insert("fsWatcherDelayS".into(), d);
    // Quem aplica o metadado recebido também precisa enviar o próprio.
    if b(f.get("syncOwnership")) {
        f.insert("sendOwnership".into(), json!(true));
    }
    if b(f.get("syncXattrs")) {
        f.insert("sendXattrs".into(), json!(true));
    }
    // Por último de propósito: em "receber somente" o envio é proibido, e
    // essa regra vence a implicação acima.
    if ty == "receiveonly" {
        f.insert("sendOwnership".into(), json!(false));
        f.insert("sendXattrs".into(), json!(false));
    }
    f.insert("type".into(), json!(ty));
    for k in ["id", "label", "path"] {
        let s = f.get(k).and_then(Value::as_str).unwrap_or_default().trim().to_string();
        f.insert(k.into(), json!(s));
    }
    if !f.get("devices").is_some_and(Value::is_array) {
        f.insert("devices".into(), json!([]));
    }
    let ver = normalize_versioning(f.get("versioning"));
    f.insert("versioning".into(), ver);
    Value::Object(f)
}

pub fn normalize_versioning(v: Option<&Value>) -> Value {
    let mut m = v.and_then(Value::as_object).cloned().unwrap_or_default();
    let ty = m.get("type").and_then(Value::as_str).filter(|t| VERSIONING_TYPES.contains(t)).unwrap_or("off").to_string();
    let mut params = m.get("params").and_then(Value::as_object).cloned().unwrap_or_default();
    // A API do Syncthing guarda os parâmetros como texto.
    let mut set = |k: &str, d: f64| {
        let n = pos(params.get(k), d);
        params.insert(k.into(), json!(n.to_string()));
    };
    match ty.as_str() {
        "staggered" => {
            set("maxAge", 365.0 * 24.0 * 60.0 * 60.0);
            set("cleanInterval", 3600.0);
        }
        "simple" => set("keep", 5.0),
        "trashcan" => set("cleanoutDays", 30.0),
        _ => {}
    }
    m.insert("type".into(), json!(if ty == "off" { "" } else { ty.as_str() }));
    m.insert("params".into(), Value::Object(params));
    Value::Object(m)
}

pub fn folder_device_ids(folder: &Value) -> Vec<String> {
    folder
        .get("devices")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|d| d.get("deviceID").and_then(Value::as_str)).map(String::from).collect())
        .unwrap_or_default()
}

/// Taxa = diferença entre duas leituras do total. A v2 tirou inRate/outRate da
/// API; sem amostra anterior a taxa é 0 em vez de um número inventado.
#[derive(Default)]
pub struct RateTracker {
    prev: Option<(std::time::Instant, u64, u64)>,
}

impl RateTracker {
    pub fn sample(&mut self, incoming: u64, outgoing: u64, now: std::time::Instant) -> (f64, f64) {
        let prev = self.prev.replace((now, incoming, outgoing));
        let Some((at, pi, po)) = prev else { return (0.0, 0.0) };
        let secs = now.saturating_duration_since(at).as_secs_f64();
        // Meio segundo de janela não dá base; contador reiniciado daria negativo.
        if secs < 0.5 {
            return (0.0, 0.0);
        }
        (incoming.saturating_sub(pi) as f64 / secs, outgoing.saturating_sub(po) as f64 / secs)
    }
}

#[derive(Debug, Clone, Serialize, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Overview {
    #[serde(rename = "deviceID")]
    pub device_id: String,
    pub version: String,
    pub os: String,
    pub arch: String,
    pub uptime_secs: u64,
    pub in_rate: f64,
    pub out_rate: f64,
    pub in_bytes: u64,
    pub out_bytes: u64,
    pub local_files: u64,
    pub local_dirs: u64,
    pub local_bytes: u64,
    pub listeners_ok: u32,
    pub listeners_total: u32,
    pub discovery_enabled: bool,
    pub discovery_ok: u32,
    pub discovery_total: u32,
    pub connections: u32,
}

fn u(v: &Value, k: &str) -> u64 {
    v.get(k).and_then(Value::as_u64).unwrap_or(0)
}

fn ok_count(m: Option<&Value>) -> (u32, u32) {
    let Some(m) = m.and_then(Value::as_object) else { return (0, 0) };
    let ok = m.values().filter(|s| s.get("error").map_or(true, |e| e.is_null() || e.as_str() == Some(""))).count();
    (ok as u32, m.len() as u32)
}

/// `status` = /rest/system/status, `conns` = /rest/system/connections,
/// `version` = /rest/system/version, `db` = um /rest/db/status por pasta.
pub fn overview(status: &Value, conns: &Value, version: &Value, db: &[Value], rates: (f64, f64), now: chrono::DateTime<chrono::Utc>) -> Overview {
    let total = conns.get("total").cloned().unwrap_or(Value::Null);
    let (lo, lt) = ok_count(status.get("connectionServiceStatus"));
    let (dok, dtot) = ok_count(status.get("discoveryStatus"));
    // v1: uptime em segundos; v2: startTime ISO.
    let uptime = status.get("uptime").and_then(Value::as_u64).unwrap_or_else(|| {
        status
            .get("startTime")
            .and_then(Value::as_str)
            .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
            .map(|t| (now - t.with_timezone(&chrono::Utc)).num_seconds().max(0) as u64)
            .unwrap_or(0)
    });
    let connected = conns
        .get("connections")
        .and_then(Value::as_object)
        .map(|m| m.values().filter(|c| c.get("connected").and_then(Value::as_bool).unwrap_or(false)).count())
        .unwrap_or(0);
    Overview {
        device_id: status.get("myID").and_then(Value::as_str).unwrap_or_default().into(),
        version: version.get("version").and_then(Value::as_str).unwrap_or_default().into(),
        os: version.get("os").and_then(Value::as_str).unwrap_or_default().into(),
        arch: version.get("arch").and_then(Value::as_str).unwrap_or_default().into(),
        uptime_secs: uptime,
        in_rate: rates.0,
        out_rate: rates.1,
        in_bytes: u(&total, "inBytesTotal"),
        out_bytes: u(&total, "outBytesTotal"),
        local_files: db.iter().map(|d| u(d, "localFiles")).sum(),
        local_dirs: db.iter().map(|d| u(d, "localDirectories")).sum(),
        local_bytes: db.iter().map(|d| u(d, "localBytes")).sum(),
        listeners_ok: lo,
        listeners_total: lt,
        discovery_enabled: status.get("discoveryEnabled").and_then(Value::as_bool).unwrap_or(dtot > 0),
        discovery_ok: dok,
        discovery_total: status.get("discoveryMethods").and_then(Value::as_u64).map(|n| n as u32).unwrap_or(dtot),
        connections: connected as u32,
    }
}

/// Normalização léxica: `..` sobe, `.` some. Sem isso
/// `C:\ProgramData\KyriosChronos\..\KyriosChronos` passaria pela checagem.
pub(crate) fn lexical(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// O caminho vem da tela e é a única barreira entre ela e o que sai da
/// máquina: uma pasta no home do Syncthing replicaria key.pem e o config.xml
/// (com a API key) para todos os pareados; no data dir, o banco.
pub fn validate_folder_path(raw: &str, reserved: &[PathBuf]) -> std::result::Result<String, &'static str> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err("network.folderPathRequired");
    }
    let p = Path::new(raw);
    // Absoluto ANTES de resolver: relativo no serviço cairia em System32.
    if !p.is_absolute() {
        return Err("network.folderPathNotAbsolute");
    }
    let target = lexical(p).display().to_string();
    for r in reserved {
        let r = lexical(r).display().to_string();
        if crate::sync::repo::is_within(&target, &r) {
            return Err("network.folderPathReserved");
        }
    }
    Ok(target)
}

pub fn normalize_device(input: &Value) -> Value {
    let mut d = input.as_object().cloned().unwrap_or_default();
    let addrs = d.get("addresses").and_then(Value::as_array).cloned().unwrap_or_default();
    let dynamic = addrs.iter().any(|a| a.as_str() == Some("dynamic"));
    d.insert("addresses".into(), Value::Array(addrs));
    d.insert("dynamic".into(), json!(dynamic));
    for k in ["paused", "introducer", "autoAcceptFolders"] {
        let v = b(d.get(k));
        d.insert(k.into(), json!(v));
    }
    Value::Object(d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn receber_somente_nunca_envia_metadado() {
        let f = normalize_folder(&json!({"id":"a","type":"receiveonly","syncOwnership":true,"syncXattrs":"true","extra":1}));
        assert_eq!(f["sendOwnership"], json!(false));
        assert_eq!(f["sendXattrs"], json!(false));
        assert_eq!(f["syncOwnership"], json!(true));
        assert_eq!(f["extra"], json!(1), "campos desconhecidos atravessam");
        let g = normalize_folder(&json!({"type":"x","syncOwnership":true}));
        assert_eq!((g["type"].as_str(), g["sendOwnership"].as_bool()), (Some("sendreceive"), Some(true)));
        assert_eq!((g["fsWatcherEnabled"].as_bool(), g["rescanIntervalS"].as_u64()), (Some(true), Some(3600)));
    }

    #[test]
    fn versionamento_com_padroes() {
        let v = normalize_versioning(Some(&json!({"type":"simple","params":{"keep":"0"}})));
        assert_eq!(v["params"]["keep"], json!("5"));
        assert_eq!(normalize_versioning(Some(&json!({"type":"bogus"})))["type"], json!(""));
    }

    #[test]
    fn taxa_por_diferenca() {
        let mut t = RateTracker::default();
        let t0 = std::time::Instant::now();
        assert_eq!(t.sample(100, 50, t0), (0.0, 0.0));
        assert_eq!(t.sample(300, 50, t0 + std::time::Duration::from_secs(2)), (100.0, 0.0));
        assert_eq!(t.sample(10, 0, t0 + std::time::Duration::from_secs(4)), (0.0, 0.0), "contador reiniciado não dá negativo");
    }

    #[test]
    fn caminho_reservado_recusado_mesmo_com_pontos() {
        let base = if cfg!(windows) { "C:\\ProgramData\\KyriosChronos" } else { "/var/KyriosChronos" };
        let reserved = vec![PathBuf::from(base)];
        let sep = std::path::MAIN_SEPARATOR;
        assert_eq!(validate_folder_path(&format!("{base}{sep}syncthing"), &reserved), Err("network.folderPathReserved"));
        assert_eq!(validate_folder_path(&format!("{base}{sep}..{sep}KyriosChronos{sep}db"), &reserved), Err("network.folderPathReserved"));
        assert!(validate_folder_path(&format!("{base}-bkp"), &reserved).is_ok());
        assert_eq!(validate_folder_path("rel/x", &reserved), Err("network.folderPathNotAbsolute"));
        assert_eq!(validate_folder_path("  ", &reserved), Err("network.folderPathRequired"));
    }

    #[test]
    fn visao_geral_v2() {
        let st = json!({"myID":"X","startTime":"2026-01-01T00:00:00Z","connectionServiceStatus":{"a":{"error":null},"b":{"error":"x"}},"discoveryStatus":{"g":{"error":null}},"discoveryMethods":2});
        let c = json!({"total":{"inBytesTotal":10,"outBytesTotal":20},"connections":{"D1":{"connected":true},"D2":{"connected":false}}});
        let now = chrono::DateTime::parse_from_rfc3339("2026-01-01T00:01:00Z").unwrap().with_timezone(&chrono::Utc);
        let o = overview(&st, &c, &json!({"version":"v2.1.4"}), &[json!({"localFiles":3,"localBytes":9})], (1.0, 2.0), now);
        assert_eq!((o.uptime_secs, o.listeners_ok, o.listeners_total, o.discovery_ok, o.discovery_total, o.connections), (60, 1, 2, 1, 2, 1));
        assert_eq!((o.in_bytes, o.local_files, o.local_bytes), (10, 3, 9));
    }
}
