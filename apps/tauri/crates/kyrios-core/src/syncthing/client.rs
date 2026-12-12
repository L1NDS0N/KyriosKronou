//! Cliente REST do Syncthing.
//!
//! O Syncthing não autentica requisição nenhuma além da API key: quem a tiver
//! controla o daemon. A barreira é a key nunca sair da máquina, por isso o
//! cliente se recusa a falar com host que não seja loopback. `0.0.0.0` parece
//! loopback e não é — é "todas as interfaces".

use std::time::Duration;

use reqwest::Method;
use serde_json::Value;

use crate::{Error, Result};

pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(10);

pub fn is_loopback(host: &str) -> bool {
    let h = host.trim().trim_start_matches('[').trim_end_matches(']').to_ascii_lowercase();
    if h == "localhost" {
        return true;
    }
    h.parse::<std::net::IpAddr>().map(|ip| ip.is_loopback()).unwrap_or(false)
}

/// Falha da API: o status permite distinguir "pasta não existe" (404) de
/// "daemon fora do ar" (sem status).
#[derive(Debug)]
pub struct ApiError {
    pub status: Option<u16>,
    pub message: String,
}

#[derive(Clone)]
pub struct Client {
    base: String,
    key: String,
    http: reqwest::Client,
    pub port: u16,
}

impl Client {
    pub fn new(host: &str, port: u16, api_key: &str) -> Result<Self> {
        if !is_loopback(host) {
            return Err(Error::Network("network.nonLoopback".into()));
        }
        // no_proxy: HTTPS_PROXY do ambiente desviaria a key para o proxy.
        let http = reqwest::Client::builder()
            .no_proxy()
            .timeout(DEFAULT_TIMEOUT)
            .build()
            .map_err(|e| Error::Network(e.to_string()))?;
        Ok(Self { base: format!("http://{host}:{port}"), key: api_key.to_string(), http, port })
    }

    pub async fn call(&self, method: Method, path: &str, body: Option<&Value>) -> std::result::Result<Value, ApiError> {
        let mut req = self.http.request(method, format!("{}{}", self.base, path)).header("X-API-Key", &self.key);
        if let Some(b) = body {
            req = req.json(b);
        }
        let res = req.send().await.map_err(|e| ApiError { status: None, message: e.to_string() })?;
        let status = res.status();
        let text = res.text().await.map_err(|e| ApiError { status: Some(status.as_u16()), message: e.to_string() })?;
        if !status.is_success() {
            let msg = serde_json::from_str::<Value>(&text)
                .ok()
                .and_then(|v| v.get("error").and_then(Value::as_str).map(String::from))
                .unwrap_or_else(|| if text.trim().is_empty() { format!("HTTP {}", status.as_u16()) } else { text.trim().to_string() });
            return Err(ApiError { status: Some(status.as_u16()), message: msg });
        }
        if text.trim().is_empty() {
            return Ok(Value::Null);
        }
        Ok(serde_json::from_str(&text).unwrap_or(Value::String(text)))
    }

    /// Mesmo que `call`, com o erro já no formato do núcleo.
    pub async fn req(&self, method: Method, path: &str, body: Option<&Value>) -> Result<Value> {
        self.call(method, path, body).await.map_err(|e| Error::Network(format!("network.apiError|{}", e.message)))
    }

    pub async fn get(&self, path: &str) -> Result<Value> {
        self.req(Method::GET, path, None).await
    }

    pub async fn system_status(&self) -> std::result::Result<Value, ApiError> {
        self.call(Method::GET, "/rest/system/status", None).await
    }
}

pub fn enc(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn so_loopback() {
        for h in ["127.0.0.1", "127.8.9.1", "localhost", "::1", "[::1]"] {
            assert!(is_loopback(h), "{h}");
        }
        for h in ["0.0.0.0", "192.168.0.5", "example.com", "::", ""] {
            assert!(!is_loopback(h), "{h}");
        }
        assert!(Client::new("0.0.0.0", 8384, "k").is_err());
    }

    #[test]
    fn codifica_id_de_pasta() {
        assert_eq!(enc("a b/ç"), "a%20b%2F%C3%A7");
    }
}
