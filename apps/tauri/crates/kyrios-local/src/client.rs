//! Cliente: um pedido por conexão. Abrir o pipe é barato, e assim um pedido
//! longo (um backup) não segura os outros.

use std::time::Duration;

use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper::Request;
use hyper_util::rt::TokioIo;
use serde_json::Value;

use crate::transport;

#[derive(Debug)]
pub enum Error {
    /// O serviço não está atendendo (parado, iniciando).
    Offline(String),
    /// Conectou, mas a conversa quebrou no meio.
    Broken(String),
}

impl Error {
    pub fn code(&self) -> &'static str {
        match self {
            Error::Offline(_) => "service.offline",
            Error::Broken(_) => "service.connectionLost",
        }
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Offline(e) | Error::Broken(e) => f.write_str(e),
        }
    }
}
impl std::error::Error for Error {}

fn broken(e: impl std::fmt::Display) -> Error {
    Error::Broken(e.to_string())
}

#[derive(Debug, Clone)]
pub struct Client {
    endpoint: String,
}

/// Resposta inteira. `body` é `Null` se veio vazia.
#[derive(Debug)]
pub struct Reply {
    pub status: u16,
    pub body: Value,
}

impl Reply {
    pub fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }
}

/// Corpo lido aos poucos.
pub struct Body(Incoming);

impl Body {
    pub async fn next(&mut self) -> Result<Option<Bytes>, Error> {
        while let Some(f) = self.0.frame().await {
            if let Ok(data) = f.map_err(broken)?.into_data() {
                return Ok(Some(data));
            }
        }
        Ok(None)
    }
}

impl Client {
    pub fn new(endpoint: impl Into<String>) -> Self {
        Self { endpoint: endpoint.into() }
    }

    /// Alguém atende e é de confiança?
    pub async fn reachable(&self) -> bool {
        matches!(tokio::time::timeout(Duration::from_secs(3), self.request("GET", "/local/ping", None)).await, Ok(Ok(r)) if r.ok())
    }

    /// Sem prazo: "executar agora" responde quando a execução termina.
    pub async fn open(&self, method: &str, path: &str, body: Option<&Value>) -> Result<(u16, Body), Error> {
        let stream = transport::connect(&self.endpoint).await.map_err(|e| Error::Offline(e.to_string()))?;
        let (mut send, conn) = hyper::client::conn::http1::handshake(TokioIo::new(stream)).await.map_err(broken)?;
        tokio::spawn(conn);
        let mut req = Request::builder().method(method).uri(path).header("host", "kyrios");
        if body.is_some() {
            req = req.header("content-type", "application/json");
        }
        let bytes = body.map(|b| Bytes::from(b.to_string())).unwrap_or_default();
        let res = send.send_request(req.body(Full::new(bytes)).map_err(broken)?).await.map_err(broken)?;
        Ok((res.status().as_u16(), Body(res.into_body())))
    }

    pub async fn request(&self, method: &str, path: &str, body: Option<&Value>) -> Result<Reply, Error> {
        let (status, body) = self.open(method, path, body).await?;
        let raw = body.0.collect().await.map_err(broken)?.to_bytes();
        let body = if raw.is_empty() { Value::Null } else { serde_json::from_slice(&raw).map_err(broken)? };
        Ok(Reply { status, body })
    }
}
