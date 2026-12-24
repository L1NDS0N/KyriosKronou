//! Servidor HTTP do painel (axum).
//!
//! Ordem das portas, igual ao Electron: limite por IP → sessão → origem/CSRF
//! (só em escrita) → escopo da rota. Toda escrita é auditada com autor e IP.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::extract::{ConnectInfo, FromRequestParts, State};
use axum::http::header::{self, HeaderMap, HeaderValue};
use axum::http::request::Parts;
use axum::http::{Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use kyrios_core::syncthing::auth::Actor;
use kyrios_core::syncthing::github::{DeviceFlow, Poll};
use libsql::Connection;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::access::{self, WebAccess};
use crate::error::{internal, ApiError};
use crate::metrics::Metrics;
use crate::perms;
use crate::session::{self, Sessions};
use kyrios_core::syncthing::Network;
use std::path::PathBuf;
use std::sync::OnceLock;

/// Quem prova a identidade. Em produção é o GitHub; nos testes, um dublê —
/// assim a cadeia toda (allowlist, cookie, CSRF) é testada sem rede.
#[async_trait::async_trait]
pub trait Identity: Send + Sync {
    async fn start(&self) -> kyrios_core::Result<DeviceFlow>;
    async fn poll(&self, device_code: &str) -> kyrios_core::Result<Poll>;
}

pub struct GitHub;

#[async_trait::async_trait]
impl Identity for GitHub {
    async fn start(&self) -> kyrios_core::Result<DeviceFlow> {
        kyrios_core::syncthing::github::start().await
    }
    async fn poll(&self, device_code: &str) -> kyrios_core::Result<Poll> {
        kyrios_core::syncthing::github::poll(device_code).await
    }
}

struct PendingFlow {
    device_code: String,
    created: Instant,
}

/// Janela fixa por IP. O de autenticação é apertado de propósito: é o único
/// endpoint que um desconhecido alcança.
struct Limiter {
    max: u32,
    window: Duration,
    hits: Mutex<HashMap<IpAddr, (Instant, u32)>>,
}

impl Limiter {
    fn new(max: u32, window: Duration) -> Self {
        Self { max, window, hits: Mutex::new(HashMap::new()) }
    }
    fn allow(&self, ip: IpAddr) -> bool {
        let mut h = self.hits.lock().unwrap();
        let now = Instant::now();
        let e = h.entry(ip).or_insert((now, 0));
        if now.duration_since(e.0) > self.window {
            *e = (now, 0);
        }
        e.1 += 1;
        e.1 <= self.max
    }
}

#[derive(Clone)]
pub struct WebState(Arc<Inner>);

struct Inner {
    conn: Connection,
    network: Network,
    /// Começa no primeiro pedido do monitor e para junto com o servidor.
    metrics: OnceLock<Metrics>,
    /// Frontend web (vite `--mode web`). `None` = só a API.
    static_dir: Option<PathBuf>,
    sessions: Sessions,
    identity: Box<dyn Identity>,
    flows: Mutex<HashMap<String, PendingFlow>>,
    /// Conta GitHub verificada por conta do Windows (SID), para a tela Rede.
    accounts: Mutex<HashMap<String, Actor>>,
    auth_limit: Limiter,
    api_limit: Limiter,
    /// Só com TLS na frente o cookie leva `Secure`.
    https: bool,
}

impl WebState {
    pub async fn new(conn: Connection, identity: Box<dyn Identity>) -> kyrios_core::Result<Self> {
        let sessions = Sessions::load(&conn).await?;
        let network = Network::new(conn.clone(), kyrios_core::syncthing::daemon::Daemon::new(kyrios_core::syncthing::home()));
        Ok(Self(Arc::new(Inner {
            conn,
            network,
            metrics: OnceLock::new(),
            static_dir: None,
            sessions,
            identity,
            flows: Mutex::new(HashMap::new()),
            accounts: Mutex::new(HashMap::new()),
            auth_limit: Limiter::new(20, Duration::from_secs(300)),
            api_limit: Limiter::new(600, Duration::from_secs(60)),
            https: false,
        })))
    }

    /// Pasta do frontend web. Só na criação: depois o estado é compartilhado.
    pub fn with_static(mut self, dir: Option<PathBuf>) -> Self {
        if let Some(inner) = Arc::get_mut(&mut self.0) {
            inner.static_dir = dir;
        }
        self
    }

    pub fn conn(&self) -> &Connection {
        &self.0.conn
    }
    pub fn network(&self) -> &Network {
        &self.0.network
    }
    pub fn metrics(&self) -> &Metrics {
        self.0.metrics.get_or_init(Metrics::start)
    }
    pub fn sessions(&self) -> &Sessions {
        &self.0.sessions
    }
    pub(crate) fn identity(&self) -> &dyn Identity {
        self.0.identity.as_ref()
    }
    pub(crate) fn accounts(&self) -> std::sync::MutexGuard<'_, HashMap<String, Actor>> {
        self.0.accounts.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub(crate) fn static_dir(&self) -> Option<&std::path::Path> {
        self.0.static_dir.as_deref()
    }
}

// ─── Autenticação ───

async fn client_ip(parts: &mut Parts, st: &WebState) -> IpAddr {
    // Sem proxy declarado, X-Forwarded-For seria do atacante: só vale o socket.
    // O extrator (e não a extensão crua) também aceita o MockConnectInfo dos testes.
    match ConnectInfo::<SocketAddr>::from_request_parts(parts, st).await {
        Ok(c) => c.0.ip(),
        Err(_) => IpAddr::V4(Ipv4Addr::UNSPECIFIED),
    }
}

fn cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    headers.get_all(header::COOKIE).iter().filter_map(|v| v.to_str().ok()).flat_map(|v| v.split(';')).find_map(|kv| {
        let (k, v) = kv.trim().split_once('=')?;
        (k == name).then(|| v.to_string())
    })
}

/// A origem do pedido tem que ser este mesmo host. Sem `Origin` (navegador
/// antigo, curl), o token CSRF sozinho decide.
fn same_origin(headers: &HeaderMap) -> bool {
    let Some(origin) = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()) else { return true };
    let Some(host) = headers.get(header::HOST).and_then(|v| v.to_str().ok()) else { return false };
    origin.split_once("://").map(|(_, h)| h) == Some(host)
}

/// De onde veio o pedido.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Via {
    Web,
    /// A janela, pelo canal local (`local.rs`).
    Window,
}

/// Quem pede. Pela rede, extrair isto já aplica sessão, allowlist relida do
/// banco e, em método de escrita, origem e CSRF. Pelo canal local a conta do
/// Windows já foi identificada pela conexão, antes de chegar aqui.
#[derive(Clone)]
pub struct User {
    /// Conta GitHub. Na janela só existe depois do login da tela Rede.
    pub actor: Option<Actor>,
    /// Como aparece na auditoria.
    pub name: String,
    pub scopes: std::collections::BTreeSet<String>,
    /// Id da sessão web, ou SID da conta do Windows.
    pub sid: String,
    pub ip: Option<IpAddr>,
    pub via: Via,
    /// Conta da máquina que pode tudo: a senha guardada já é dela (ver
    /// `kyrios_core::retarget`). Nunca pela rede.
    pub full: bool,
}

impl User {
    pub fn need(&self, scope: &str) -> Result<(), ApiError> {
        if self.scopes.contains(scope) {
            Ok(())
        } else {
            // Recusa por escopo também é rastro: alguém tentando o que não pode.
            self.audit("web.forbidden", json!({ "scope": scope }), "denied");
            Err(self.forbidden())
        }
    }

    fn forbidden(&self) -> ApiError {
        match self.via {
            Via::Web => ApiError::forbidden(),
            Via::Window => ApiError::local(StatusCode::FORBIDDEN, "forbidden"),
        }
    }

    /// O que muda o que o serviço executa ou quem entra: só acesso total.
    pub(crate) fn need_full(&self) -> Result<(), ApiError> {
        if self.full {
            return Ok(());
        }
        self.audit("web.forbidden", json!({ "scope": "*" }), "denied");
        Err(self.forbidden())
    }

    /// Autor de um pedido gravado (`web:carol#42`, `window:LOJA\\ana`).
    pub(crate) fn origin(&self) -> String {
        format!("{}:{}", self.via_str(), self.name)
    }

    pub(crate) fn via_str(&self) -> &'static str {
        match self.via {
            Via::Web => "web",
            Via::Window => "window",
        }
    }

    pub(crate) fn ip_text(&self) -> String {
        self.ip.map(|i| i.to_string()).unwrap_or_else(|| "local".into())
    }

    /// Auditoria com autor e IP; `result` = success | failure | denied.
    pub(crate) fn audit(&self, action: &str, detail: Value, result: &str) {
        // As rotas são as mesmas; a ação diz por onde veio (`window.task.create`).
        let action = action.replacen("web", self.via_str(), 1);
        tracing::info!(target: "audit", action, actor = %self.name, ip = %self.ip_text(), via = self.via_str(), result, detail = %detail, "web");
    }
}

impl FromRequestParts<WebState> for User {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, st: &WebState) -> Result<Self, ApiError> {
        // Só `local::identify` põe um `User` na requisição, e ele não está no
        // caminho do servidor de rede.
        if let Some(u) = parts.extensions.get::<User>() {
            return Ok(u.clone());
        }
        let raw = cookie(&parts.headers, session::COOKIE).ok_or_else(ApiError::unauthorized)?;
        let (sid, s) = st.0.sessions.resolve(&raw).ok_or_else(ApiError::unauthorized)?;
        let acc = access::load(&st.0.conn).await.map_err(internal)?;
        // Desligar o painel ou tirar a pessoa da lista vale já na próxima chamada.
        let Some(entry) = acc.by_id(s.actor.github_id).filter(|_| acc.enabled) else {
            st.0.sessions.destroy(&sid);
            return Err(ApiError::unauthorized());
        };
        let ip = client_ip(parts, st).await;
        if parts.method != Method::GET && parts.method != Method::HEAD {
            if !same_origin(&parts.headers) {
                tracing::warn!(target: "kyrios_web", %ip, path = %parts.uri.path(), "escrita de outra origem recusada");
                return Err(ApiError::web(StatusCode::FORBIDDEN, "crossOrigin"));
            }
            let token = parts.headers.get("x-csrf-token").and_then(|v| v.to_str().ok()).unwrap_or("");
            if !st.0.sessions.csrf_ok(&sid, token) {
                tracing::warn!(target: "kyrios_web", %ip, path = %parts.uri.path(), "token CSRF ausente ou inválido");
                return Err(ApiError::web(StatusCode::FORBIDDEN, "csrf"));
            }
        }
        Ok(User { scopes: perms::expand(&entry.scopes), name: s.actor.label(), actor: Some(s.actor), sid, ip: Some(ip), via: Via::Web, full: false })
    }
}

// ─── Middlewares ───

async fn guard(State(st): State<WebState>, ConnectInfo(addr): ConnectInfo<SocketAddr>, req: axum::extract::Request, next: Next) -> Response {
    let path = req.uri().path().to_string();
    let limiter = if path.starts_with("/auth/") { &st.0.auth_limit } else { &st.0.api_limit };
    if !limiter.allow(addr.ip()) {
        tracing::warn!(target: "kyrios_web", ip = %addr.ip(), %path, "limite de requisições");
        let mut r = ApiError::web(StatusCode::TOO_MANY_REQUESTS, "rateLimited").into_response();
        r.headers_mut().insert(header::RETRY_AFTER, HeaderValue::from_static("60"));
        return r;
    }
    let mut res = next.run(req).await;
    let h = res.headers_mut();
    h.insert("x-content-type-options", HeaderValue::from_static("nosniff"));
    h.insert("x-frame-options", HeaderValue::from_static("DENY"));
    h.insert("referrer-policy", HeaderValue::from_static("no-referrer"));
    h.insert("content-security-policy", HeaderValue::from_static("default-src 'self'; img-src 'self' https://avatars.githubusercontent.com; frame-ancestors 'none'; base-uri 'none'; form-action 'self'"));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res
}

// ─── Rotas ───

pub fn router(st: WebState) -> Router {
    Router::new()
        .route("/api/health", get(|| async { Json(json!({ "ok": true })) }))
        .route("/auth/device/start", post(device_start))
        .route("/auth/device/poll", post(device_poll))
        .route("/auth/logout", post(logout))
        .route("/api/me", get(me))
        .merge(crate::api::routes())
        .fallback(crate::assets::serve)
        .layer(middleware::from_fn_with_state(st.clone(), guard))
        .with_state(st)
}

async fn device_start(State(st): State<WebState>) -> Result<Json<Value>, ApiError> {
    let flow = st.0.identity.start().await.map_err(|e| {
        tracing::warn!(target: "kyrios_web", "device flow: {e}");
        ApiError::web(StatusCode::BAD_GATEWAY, "githubUnavailable")
    })?;
    // O device_code fica no servidor; o navegador só recebe um apelido opaco.
    let handle = session::random_hex(16);
    let mut flows = st.0.flows.lock().unwrap();
    flows.retain(|_, f| f.created.elapsed() < Duration::from_secs(flow.expires_in.max(60)));
    flows.insert(handle.clone(), PendingFlow { device_code: flow.device_code, created: Instant::now() });
    Ok(Json(json!({
        "handle": handle,
        "userCode": flow.user_code,
        "verificationUri": flow.verification_uri,
        "interval": flow.interval,
        "expiresIn": flow.expires_in,
    })))
}

#[derive(Deserialize)]
struct PollBody {
    handle: String,
}

async fn device_poll(State(st): State<WebState>, ConnectInfo(addr): ConnectInfo<SocketAddr>, Json(body): Json<PollBody>) -> Result<Response, ApiError> {
    let code = st.0.flows.lock().unwrap().get(&body.handle).map(|f| f.device_code.clone());
    let Some(code) = code else { return Ok(Json(json!({ "status": "expired" })).into_response()) };
    let poll = st.0.identity.poll(&code).await.map_err(|e| {
        tracing::warn!(target: "kyrios_web", "device flow poll: {e}");
        ApiError::web(StatusCode::BAD_GATEWAY, "githubUnavailable")
    })?;
    let actor = match poll {
        Poll::Pending { interval } => return Ok(Json(json!({ "status": "pending", "interval": interval })).into_response()),
        Poll::Expired | Poll::Denied => {
            st.0.flows.lock().unwrap().remove(&body.handle);
            return Ok(Json(json!({ "status": if matches!(poll, Poll::Expired) { "expired" } else { "denied" } })).into_response());
        }
        Poll::Done { actor } => actor,
    };
    st.0.flows.lock().unwrap().remove(&body.handle);
    let ip = addr.ip();

    // Decide e grava o id contra a mesma leitura (ver `access::update`).
    let allowed = access::update(&st.0.conn, |acc: &mut WebAccess| {
        let Some(i) = acc.find(&actor).filter(|_| acc.enabled) else { return Ok(false) };
        acc.users[i].github_id.get_or_insert(actor.github_id);
        Ok(true)
    })
    .await
    .map_err(internal)?;
    if !allowed {
        tracing::warn!(target: "audit", action = "web.login.denied", actor = %actor.label(), %ip, via = "web", "web");
        return Ok(Json(json!({ "status": "forbidden" })).into_response());
    }
    tracing::info!(target: "audit", action = "web.login", actor = %actor.label(), %ip, via = "web", "web");
    let value = st.0.sessions.create(actor, &ip.to_string());
    let secure = if st.0.https { "; Secure" } else { "" };
    let set = format!("{}={value}; HttpOnly; SameSite=Strict; Path=/; Max-Age={}{secure}", session::COOKIE, session::TTL.as_secs());
    let mut res = Json(json!({ "status": "done" })).into_response();
    res.headers_mut().insert(header::SET_COOKIE, HeaderValue::from_str(&set).map_err(internal)?);
    Ok(res)
}

async fn logout(State(st): State<WebState>, user: User) -> Response {
    st.0.sessions.destroy(&user.sid);
    user.audit("web.logout", Value::Null, "success");
    let mut res = StatusCode::NO_CONTENT.into_response();
    res.headers_mut().insert(header::SET_COOKIE, HeaderValue::from_str(&format!("{}=; HttpOnly; SameSite=Strict; Path=/; Max-Age=0", session::COOKIE)).unwrap());
    res
}

async fn me(State(st): State<WebState>, user: User) -> Json<Value> {
    let actor = user.actor.as_ref();
    Json(json!({
        "githubId": actor.map(|a| a.github_id),
        "login": actor.map(|a| &a.github_login),
        "name": actor.map(|a| &a.github_name),
        "avatar": actor.map(|a| &a.github_avatar),
        "scopes": user.scopes,
        "csrf": st.0.sessions.csrf(&user.sid),
    }))
}

/// Endereço de escuta: 127.0.0.1 salvo `bind_all` ligado explicitamente.
pub fn bind_addr(acc: &WebAccess) -> SocketAddr {
    let ip = if acc.bind_all { IpAddr::V4(Ipv4Addr::UNSPECIFIED) } else { IpAddr::V4(Ipv4Addr::LOCALHOST) };
    SocketAddr::new(ip, acc.port)
}

