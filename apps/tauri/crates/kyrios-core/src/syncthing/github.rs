//! Login GitHub por Device Flow: só client ID, sem segredo embutido no app.
//! O resultado é um [`Actor`] montado do que a API do GitHub devolveu — a tela
//! nunca informa o próprio id.

use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::auth::Actor;
use crate::{Error, Result};

/// Mesmo app OAuth do Electron. `KYRIOS_GITHUB_CLIENT_ID` troca por outro.
const BUILTIN_CLIENT_ID: &str = "Ov23limjCfEniWd6J6CR";

pub fn client_id() -> String {
    std::env::var("KYRIOS_GITHUB_CLIENT_ID").ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).unwrap_or_else(|| BUILTIN_CLIENT_ID.into())
}

fn http() -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .user_agent("KyriosChronos")
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(|e| Error::Network(format!("network.loginFailed|{e}")))
}

fn fail(e: impl std::fmt::Display) -> Error {
    Error::Network(format!("network.loginFailed|{e}"))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceFlow {
    pub device_code: String,
    pub user_code: String,
    pub verification_uri: String,
    pub expires_in: u64,
    pub interval: u64,
}

pub async fn start() -> Result<DeviceFlow> {
    let v: Value = http()?
        .post("https://github.com/login/device/code")
        .header("Accept", "application/json")
        .form(&[("client_id", client_id().as_str()), ("scope", "read:user")])
        .send()
        .await
        .map_err(fail)?
        .json()
        .await
        .map_err(fail)?;
    let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
    if s("device_code").is_empty() {
        return Err(fail(if s("error_description").is_empty() { s("error") } else { s("error_description") }));
    }
    Ok(DeviceFlow {
        device_code: s("device_code"),
        user_code: s("user_code"),
        verification_uri: s("verification_uri"),
        expires_in: v.get("expires_in").and_then(Value::as_u64).unwrap_or(900),
        interval: v.get("interval").and_then(Value::as_u64).unwrap_or(5),
    })
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum Poll {
    /// Usuário ainda não aprovou: não é erro, a tela continua esperando.
    Pending { interval: u64 },
    Done { actor: Actor },
    Expired,
    Denied,
}

/// Interpreta a resposta do token. Separado para teste.
pub fn classify(v: &Value) -> std::result::Result<String, Poll> {
    if let Some(t) = v.get("access_token").and_then(Value::as_str).filter(|t| !t.is_empty()) {
        return Ok(t.to_string());
    }
    let interval = v.get("interval").and_then(Value::as_u64).unwrap_or(5);
    match v.get("error").and_then(Value::as_str).unwrap_or("") {
        "authorization_pending" => Err(Poll::Pending { interval }),
        "slow_down" => Err(Poll::Pending { interval: interval.max(10) }),
        "expired_token" => Err(Poll::Expired),
        _ => Err(Poll::Denied),
    }
}

pub async fn poll(device_code: &str) -> Result<Poll> {
    let http = http()?;
    let v: Value = http
        .post("https://github.com/login/oauth/access_token")
        .header("Accept", "application/json")
        .form(&[("client_id", client_id().as_str()), ("device_code", device_code), ("grant_type", "urn:ietf:params:oauth:grant-type:device_code")])
        .send()
        .await
        .map_err(fail)?
        .json()
        .await
        .map_err(fail)?;
    let token = match classify(&v) {
        Ok(t) => t,
        Err(p) => return Ok(p),
    };
    let u: Value = http
        .get("https://api.github.com/user")
        .header("Accept", "application/vnd.github+json")
        .bearer_auth(&token)
        .send()
        .await
        .map_err(fail)?
        .error_for_status()
        .map_err(fail)?
        .json()
        .await
        .map_err(fail)?;
    // O token não é guardado: só serviu para provar a identidade.
    let id = u.get("id").and_then(Value::as_i64).filter(|i| *i > 0).ok_or_else(|| fail("github user without id"))?;
    let s = |k: &str| u.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
    Ok(Poll::Done { actor: Actor { github_id: id, github_login: s("login").to_lowercase(), github_name: s("name"), github_avatar: s("avatar_url") } })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn classifica_respostas_do_token() {
        assert_eq!(classify(&json!({"access_token": "t"})), Ok("t".into()));
        assert_eq!(classify(&json!({"error": "authorization_pending"})), Err(Poll::Pending { interval: 5 }));
        assert_eq!(classify(&json!({"error": "slow_down", "interval": 6})), Err(Poll::Pending { interval: 10 }));
        assert_eq!(classify(&json!({"error": "expired_token"})), Err(Poll::Expired));
        assert_eq!(classify(&json!({"error": "access_denied"})), Err(Poll::Denied));
    }
}
