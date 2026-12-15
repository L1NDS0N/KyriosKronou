//! Sessão de teste contra um GitHub dublê.
#![allow(dead_code)]

use std::net::SocketAddr;

use axum::body::Body;
use axum::extract::connect_info::MockConnectInfo;
use axum::http::{header, Method, Request, StatusCode};
use http_body_util::BodyExt;
use kyrios_core::db::{Db, DbConfig};
use kyrios_core::syncthing::auth::Actor;
use kyrios_core::syncthing::github::{DeviceFlow, Poll};
use kyrios_web::access::{self, WebAccess, WebUser};
use kyrios_web::{router, Identity, WebState};
use serde_json::{json, Value};
use tower::ServiceExt;

pub struct Fake;

#[async_trait::async_trait]
impl Identity for Fake {
    async fn start(&self) -> kyrios_core::Result<DeviceFlow> {
        Ok(DeviceFlow { device_code: "dc".into(), user_code: "AAAA-0000".into(), verification_uri: "https://github.com/login/device".into(), expires_in: 900, interval: 5 })
    }
    async fn poll(&self, _: &str) -> kyrios_core::Result<Poll> {
        Ok(Poll::Done { actor: Actor { github_id: 42, github_login: "carol".into(), github_name: String::new(), github_avatar: String::new() } })
    }
}

pub const PASSWORD: &str = "Senh@-Que-Nao-Pode-Sair-123";

pub struct Ctx {
    pub app: axum::Router,
    pub db: Db,
    pub cookie: String,
    pub csrf: String,
}

impl Ctx {
    pub async fn new(scopes: &[&str]) -> Self {
        let db = Db::open(&DbConfig::Memory).await.unwrap();
        let users = vec![WebUser { github_id: Some(42), login: "carol".into(), scopes: scopes.iter().map(|s| s.to_string()).collect() }];
        access::save(db.conn(), &WebAccess { enabled: true, users, ..Default::default() }).await.unwrap();
        let st = WebState::new(db.conn().clone(), Box::new(Fake)).await.unwrap();
        let app = router(st).layer(MockConnectInfo(SocketAddr::from(([10, 0, 0, 5], 5000))));
        let (_, _, start) = send(&app, req(Method::POST, "/auth/device/start", None, None, Some(json!({})))).await;
        let res = app.clone().oneshot(req(Method::POST, "/auth/device/poll", None, None, Some(json!({ "handle": start["handle"] })))).await.unwrap();
        let cookie = res.headers()[header::SET_COOKIE].to_str().unwrap().split(';').next().unwrap().to_string();
        let (_, _, me) = send(&app, req(Method::GET, "/api/me", Some(&cookie), None, None)).await;
        Self { app, db, cookie, csrf: me["csrf"].as_str().unwrap().to_string() }
    }

    pub async fn get(&self, uri: &str) -> (StatusCode, String, Value) {
        send(&self.app, req(Method::GET, uri, Some(&self.cookie), None, None)).await
    }

    pub async fn write(&self, method: Method, uri: &str, body: Value) -> (StatusCode, String, Value) {
        send(&self.app, req(method, uri, Some(&self.cookie), Some(&self.csrf), Some(body))).await
    }
}

pub fn req(method: Method, uri: &str, cookie: Option<&str>, csrf: Option<&str>, body: Option<Value>) -> Request<Body> {
    let mut b = Request::builder().method(method).uri(uri).header(header::HOST, "127.0.0.1:7600").header(header::ORIGIN, "http://127.0.0.1:7600");
    if let Some(c) = cookie {
        b = b.header(header::COOKIE, c);
    }
    if let Some(t) = csrf {
        b = b.header("x-csrf-token", t);
    }
    match body {
        Some(v) => b.header(header::CONTENT_TYPE, "application/json").body(Body::from(v.to_string())).unwrap(),
        None => b.body(Body::empty()).unwrap(),
    }
}

pub async fn send(app: &axum::Router, r: Request<Body>) -> (StatusCode, String, Value) {
    let res = app.clone().oneshot(r).await.unwrap();
    let status = res.status();
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    let text = String::from_utf8_lossy(&bytes).to_string();
    (status, text.clone(), serde_json::from_str(&text).unwrap_or(Value::Null))
}

