//! Servidor HTTP do painel (axum).
//!
//! Ordem das portas, igual ao Electron: limite por IP → sessão → origem/CSRF
//! (só em escrita) → escopo da rota. Toda escrita é auditada com autor e IP.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::extract::{ConnectInfo, FromRequestParts, Path, Query, State};
use axum::http::header::{self, HeaderMap, HeaderValue};
use axum::http::request::Parts;
use axum::http::{Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use kyrios_core::repo::{HistoryRepo, TaskRepo};
use kyrios_core::syncthing::auth::Actor;
use kyrios_core::syncthing::github::{DeviceFlow, Poll};
use libsql::Connection;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::access::{self, WebAccess};
use crate::perms;
use crate::session::{self, Sessions};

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
    network: kyrios_core::syncthing::Network,
    sessions: Sessions,
    identity: Box<dyn Identity>,
    flows: Mutex<HashMap<String, PendingFlow>>,
    auth_limit: Limiter,
    api_limit: Limiter,
    /// Só com TLS na frente o cookie leva `Secure`.
    https: bool,
    /// Build web do React (`npm run build:web`).
    web_root: std::path::PathBuf,
}

impl WebState {
    pub async fn new(conn: Connection, identity: Box<dyn Identity>) -> kyrios_core::Result<Self> {
        let sessions = Sessions::load(&conn).await?;
        let network = kyrios_core::syncthing::Network::new(conn.clone(), kyrios_core::syncthing::daemon::Daemon::new(kyrios_core::syncthing::home()));
        Ok(Self(Arc::new(Inner {
            network,
            conn,
            sessions,
            identity,
            flows: Mutex::new(HashMap::new()),
            auth_limit: Limiter::new(20, Duration::from_secs(300)),
            api_limit: Limiter::new(600, Duration::from_secs(60)),
            https: false,
            web_root: web_root(),
        })))
    }
}

// ─── Erros ───

pub struct ApiError(StatusCode, &'static str);

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(json!({ "error": self.1 }))).into_response()
    }
}

fn internal(e: impl std::fmt::Display) -> ApiError {
    // O detalhe vai para o log, não para quem está do outro lado da rede.
    tracing::error!(target: "kyrios_web", "erro interno: {e}");
    ApiError(StatusCode::INTERNAL_SERVER_ERROR, "internal")
}

// ─── Autenticação ───

fn client_ip(parts: &Parts) -> IpAddr {
    // Sem proxy declarado, X-Forwarded-For seria do atacante: só vale o socket.
    parts.extensions.get::<ConnectInfo<SocketAddr>>().map(|c| c.0.ip()).unwrap_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED))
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

/// Pessoa autenticada na requisição. Extrair isto já aplica sessão, allowlist
/// relida do banco e, em método de escrita, origem e CSRF.
pub struct User {
    pub actor: Actor,
    pub scopes: std::collections::BTreeSet<String>,
    pub sid: String,
    pub ip: IpAddr,
}

impl User {
    pub fn need(&self, scope: &str) -> Result<(), ApiError> {
        if self.scopes.contains(scope) {
            Ok(())
        } else {
            Err(ApiError(StatusCode::FORBIDDEN, "forbidden"))
        }
    }

    fn audit(&self, action: &str, detail: Value) {
        tracing::info!(target: "audit", action, actor = %self.actor.label(), ip = %self.ip, via = "web", detail = %detail, "web");
    }
}

impl FromRequestParts<WebState> for User {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, st: &WebState) -> Result<Self, ApiError> {
        let unauthorized = ApiError(StatusCode::UNAUTHORIZED, "unauthorized");
        let raw = cookie(&parts.headers, session::COOKIE).ok_or(ApiError(StatusCode::UNAUTHORIZED, "unauthorized"))?;
        let (sid, s) = st.0.sessions.resolve(&raw).ok_or(ApiError(StatusCode::UNAUTHORIZED, "unauthorized"))?;
        let acc = access::load(&st.0.conn).await.map_err(internal)?;
        // Desligar o painel ou tirar a pessoa da lista vale já na próxima chamada.
        let Some(entry) = acc.by_id(s.actor.github_id).filter(|_| acc.enabled) else {
            st.0.sessions.destroy(&sid);
            return Err(unauthorized);
        };
        let ip = client_ip(parts);
        if parts.method != Method::GET && parts.method != Method::HEAD {
            if !same_origin(&parts.headers) {
                tracing::warn!(target: "kyrios_web", %ip, path = %parts.uri.path(), "escrita de outra origem recusada");
                return Err(ApiError(StatusCode::FORBIDDEN, "cross_origin"));
            }
            let token = parts.headers.get("x-csrf-token").and_then(|v| v.to_str().ok()).unwrap_or("");
            if !st.0.sessions.csrf_ok(&sid, token) {
                tracing::warn!(target: "kyrios_web", %ip, path = %parts.uri.path(), "token CSRF ausente ou inválido");
                return Err(ApiError(StatusCode::FORBIDDEN, "csrf"));
            }
        }
        Ok(User { scopes: perms::expand(&entry.scopes), actor: s.actor, sid, ip })
    }
}

// ─── Middlewares ───

async fn guard(State(st): State<WebState>, ConnectInfo(addr): ConnectInfo<SocketAddr>, req: axum::extract::Request, next: Next) -> Response {
    let path = req.uri().path().to_string();
    let limiter = if path.starts_with("/auth/") { &st.0.auth_limit } else { &st.0.api_limit };
    if !limiter.allow(addr.ip()) {
        tracing::warn!(target: "kyrios_web", ip = %addr.ip(), %path, "limite de requisições");
        let mut r = ApiError(StatusCode::TOO_MANY_REQUESTS, "rate_limited").into_response();
        r.headers_mut().insert(header::RETRY_AFTER, HeaderValue::from_static("60"));
        return r;
    }
    let mut res = next.run(req).await;
    let h = res.headers_mut();
    h.insert("x-content-type-options", HeaderValue::from_static("nosniff"));
    h.insert("x-frame-options", HeaderValue::from_static("DENY"));
    h.insert("referrer-policy", HeaderValue::from_static("no-referrer"));
    h.insert("content-security-policy", HeaderValue::from_static("default-src 'self'; img-src 'self' data: https://avatars.githubusercontent.com; font-src 'self' data:; frame-ancestors 'none'; base-uri 'none'; form-action 'self'"));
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
        .route("/api/tasks", get(tasks))
        .route("/api/history", get(history))
        .route("/api/rpc/{cmd}", post(rpc))
        .route("/api/events", get(events_stream))
        .fallback(get(static_file))
        .layer(middleware::from_fn_with_state(st.clone(), guard))
        .with_state(st)
}

async fn device_start(State(st): State<WebState>) -> Result<Json<Value>, ApiError> {
    let flow = st.0.identity.start().await.map_err(|e| {
        tracing::warn!(target: "kyrios_web", "device flow: {e}");
        ApiError(StatusCode::BAD_GATEWAY, "github_unavailable")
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
        ApiError(StatusCode::BAD_GATEWAY, "github_unavailable")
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

    let mut acc: WebAccess = access::load(&st.0.conn).await.map_err(internal)?;
    let Some(i) = acc.find(&actor).filter(|_| acc.enabled) else {
        tracing::warn!(target: "audit", action = "web.login.denied", actor = %actor.label(), %ip, via = "web", "web");
        return Ok(Json(json!({ "status": "forbidden" })).into_response());
    };
    if acc.users[i].github_id.is_none() {
        acc.users[i].github_id = Some(actor.github_id);
        access::save(&st.0.conn, &acc).await.map_err(internal)?;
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
    user.audit("web.logout", Value::Null);
    let mut res = StatusCode::NO_CONTENT.into_response();
    res.headers_mut().insert(header::SET_COOKIE, HeaderValue::from_str(&format!("{}=; HttpOnly; SameSite=Strict; Path=/; Max-Age=0", session::COOKIE)).unwrap());
    res
}

async fn me(State(st): State<WebState>, user: User) -> Json<Value> {
    Json(json!({
        "githubId": user.actor.github_id,
        "login": user.actor.github_login,
        "name": user.actor.github_name,
        "avatar": user.actor.github_avatar,
        "scopes": user.scopes,
        "csrf": st.0.sessions.csrf(&user.sid),
    }))
}

async fn tasks(State(st): State<WebState>, user: User) -> Result<Json<Value>, ApiError> {
    user.need("tasks:view")?;
    let list = TaskRepo(&st.0.conn).list().await.map_err(internal)?;
    Ok(Json(serde_json::to_value(list).map_err(internal)?))
}

#[derive(Deserialize)]
struct HistoryQuery {
    limit: Option<u32>,
    task: Option<String>,
}

async fn history(State(st): State<WebState>, user: User, Query(q): Query<HistoryQuery>) -> Result<Json<Value>, ApiError> {
    user.need("history:view")?;
    let list = HistoryRepo(&st.0.conn).recent(q.limit.unwrap_or(100).min(1000), q.task.as_deref()).await.map_err(internal)?;
    Ok(Json(serde_json::to_value(list).map_err(internal)?))
}

/// Endereço de escuta: 127.0.0.1 salvo `bind_all` ligado explicitamente.
pub fn bind_addr(acc: &WebAccess) -> SocketAddr {
    let ip = if acc.bind_all { IpAddr::V4(Ipv4Addr::UNSPECIFIED) } else { IpAddr::V4(Ipv4Addr::LOCALHOST) };
    SocketAddr::new(ip, acc.port)
}

/// Sobe o painel se estiver ligado e roda até `stop`. Painel desligado não abre porta nenhuma.
pub async fn serve(conn: Connection, stop: impl std::future::Future<Output = ()> + Send + 'static) -> kyrios_core::Result<()> {
    let acc = access::load(&conn).await?;
    if !acc.enabled {
        tracing::info!(target: "kyrios_web", "painel web desligado");
        return Ok(());
    }
    let addr = bind_addr(&acc);
    let st = WebState::new(conn, Box::new(GitHub)).await?;
    let sweeper = st.clone();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(60)).await;
            sweeper.0.sessions.sweep();
        }
    });
    let listener = tokio::net::TcpListener::bind(addr).await?;
    tracing::info!(target: "kyrios_web", %addr, "painel web escutando");
    axum::serve(listener, router(st).into_make_service_with_connect_info::<SocketAddr>()).with_graceful_shutdown(stop).await?;
    Ok(())
}

async fn rpc(State(st): State<WebState>, user: User, Path(cmd): Path<String>, body: Option<Json<Value>>) -> Result<Json<Value>, Response> {
    let scope = crate::rpc::scope(&cmd).ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "unknown_command").into_response())?;
    user.need(scope).map_err(IntoResponse::into_response)?;
    let args = body.map(|b| b.0).unwrap_or(Value::Null);
    if crate::rpc::mutates(&cmd) {
        // Só o comando e o alvo: os argumentos podem trazer senha.
        let target = args.get("id").or_else(|| args.get("deviceId")).or_else(|| args.pointer("/op/name")).or_else(|| args.pointer("/hooks/folderId")).cloned();
        user.audit(&format!("web.{cmd}"), json!({ "id": target }));
    }
    let ctx = crate::rpc::Ctx { conn: &st.0.conn, network: &st.0.network, actor: &user.actor };
    match crate::rpc::dispatch(&ctx, &cmd, &args).await {
        Ok(v) => Ok(Json(v)),
        // Banco e disco são detalhe interno; o resto já é texto feito para a UI.
        Err(e @ (kyrios_core::Error::Db(_) | kyrios_core::Error::Io(_))) => Err(internal(e).into_response()),
        Err(e) => Err((StatusCode::BAD_REQUEST, Json(serde_json::to_value(&e).unwrap_or(Value::Null))).into_response()),
    }
}

/// `KYRIOS_WEB_ROOT`, ou a pasta `web` ao lado do executável (onde o instalador põe o build).
fn web_root() -> std::path::PathBuf {
    if let Ok(dir) = std::env::var("KYRIOS_WEB_ROOT") {
        return dir.into();
    }
    std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("web"))).unwrap_or_else(|| "web".into())
}

/// Caminho relativo seguro dentro da raiz: só componentes normais, nada de
/// `..`, raiz ou prefixo de unidade — a URL não sai da pasta do build.
pub fn safe_relative(path: &str) -> Option<std::path::PathBuf> {
    let mut out = std::path::PathBuf::new();
    for part in path.split('/').filter(|p| !p.is_empty()) {
        if part == "." || part == ".." || part.contains('\\') || part.contains(':') || part.contains('\0') {
            return None;
        }
        out.push(part);
    }
    Some(out)
}

fn content_type(path: &std::path::Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()).unwrap_or("") {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "ico" => "image/x-icon",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        _ => "application/octet-stream",
    }
}

async fn static_file(State(st): State<WebState>, uri: axum::http::Uri) -> Response {
    let path = uri.path();
    if path.starts_with("/api/") || path.starts_with("/auth/") {
        return ApiError(StatusCode::NOT_FOUND, "not_found").into_response();
    }
    let Some(rel) = safe_relative(path) else { return ApiError(StatusCode::NOT_FOUND, "not_found").into_response() };
    let mut file = st.0.web_root.join(&rel);
    // Rota do SPA (sem arquivo correspondente) cai no index.html.
    if rel.as_os_str().is_empty() || !tokio::fs::metadata(&file).await.map(|m| m.is_file()).unwrap_or(false) {
        file = st.0.web_root.join("index.html");
    }
    match tokio::fs::read(&file).await {
        Ok(bytes) => ([(header::CONTENT_TYPE, content_type(&file))], bytes).into_response(),
        Err(_) => (StatusCode::NOT_FOUND, "web panel not installed").into_response(),
    }
}

/// Tempo de vida de uma conexão SSE. O `EventSource` reconecta sozinho, e a
/// reconexão passa de novo pela sessão e pela allowlist: tirar alguém da lista
/// corta também os eventos, no máximo neste prazo.
const SSE_LIFETIME: Duration = Duration::from_secs(300);

async fn events_stream(user: User) -> axum::response::sse::Sse<impl futures_util::Stream<Item = Result<axum::response::sse::Event, std::convert::Infallible>>> {
    use futures_util::StreamExt;
    let scopes = user.scopes;
    let stream = tokio_stream::wrappers::BroadcastStream::new(crate::events::subscribe())
        // Lagged (assinante lento) só perde linhas; não derruba a conexão.
        .filter_map(move |r| {
            let ev = r.ok().filter(|e| scopes.contains(crate::events::scope(e.name)));
            async move { ev.map(|e| Ok(axum::response::sse::Event::default().event(e.name).data(e.payload.to_string()))) }
        })
        .take_until(tokio::time::sleep(SSE_LIFETIME));
    axum::response::sse::Sse::new(stream).keep_alive(axum::response::sse::KeepAlive::default())
}
