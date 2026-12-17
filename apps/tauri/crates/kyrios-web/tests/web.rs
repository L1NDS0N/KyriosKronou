//! Cadeia inteira do painel contra um GitHub dublê: allowlist, cookie, CSRF, escopo.

use std::net::SocketAddr;

use axum::body::Body;
use axum::extract::connect_info::MockConnectInfo;
use axum::http::{header, Request, StatusCode};
use http_body_util::BodyExt;
use kyrios_core::db::{Db, DbConfig};
use kyrios_core::syncthing::auth::Actor;
use kyrios_core::syncthing::github::{DeviceFlow, Poll};
use kyrios_web::access::{self, WebAccess, WebUser};
use kyrios_web::{router, Identity, WebState};
use serde_json::{json, Value};
use tower::ServiceExt;

struct Fake(i64, &'static str);

#[async_trait::async_trait]
impl Identity for Fake {
    async fn start(&self) -> kyrios_core::Result<DeviceFlow> {
        Ok(DeviceFlow { device_code: "segredo-do-servidor".into(), user_code: "ABCD-1234".into(), verification_uri: "https://github.com/login/device".into(), expires_in: 900, interval: 5 })
    }
    async fn poll(&self, code: &str) -> kyrios_core::Result<Poll> {
        assert_eq!(code, "segredo-do-servidor");
        Ok(Poll::Done { actor: Actor { github_id: self.0, github_login: self.1.into(), github_name: String::new(), github_avatar: String::new() } })
    }
}

async fn setup(who: Fake, users: Vec<WebUser>) -> (axum::Router, Db) {
    let db = Db::open(&DbConfig::Memory).await.unwrap();
    access::save(db.conn(), &WebAccess { enabled: true, users, ..Default::default() }).await.unwrap();
    let st = WebState::new(db.conn().clone(), Box::new(who)).await.unwrap();
    (router(st).layer(MockConnectInfo(SocketAddr::from(([10, 0, 0, 5], 5000)))), db)
}

async fn call(app: &axum::Router, req: Request<Body>) -> (StatusCode, Option<String>, Value) {
    let res = app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let cookie = res.headers().get(header::SET_COOKIE).map(|v| v.to_str().unwrap().split(';').next().unwrap().to_string());
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    (status, cookie, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

fn post(uri: &str, body: Value) -> Request<Body> {
    Request::post(uri).header(header::CONTENT_TYPE, "application/json").body(Body::from(body.to_string())).unwrap()
}

async fn login(app: &axum::Router) -> (Value, Option<String>) {
    let (s, _, start) = call(app, post("/auth/device/start", json!({}))).await;
    assert_eq!(s, StatusCode::OK);
    assert!(start.get("deviceCode").is_none() && !start.to_string().contains("segredo"), "device_code não sai do servidor");
    let (_, cookie, poll) = call(app, post("/auth/device/poll", json!({ "handle": start["handle"] }))).await;
    (poll, cookie)
}

#[tokio::test]
async fn fora_da_allowlist_nao_entra() {
    let (app, _db) = setup(Fake(7, "intruso"), vec![WebUser { github_id: Some(1), login: "dona".into(), scopes: vec!["*".into()] }]).await;
    let (poll, cookie) = login(&app).await;
    assert_eq!(poll["status"], "forbidden");
    assert!(cookie.is_none());
    let (s, _, _) = call(&app, Request::get("/api/tasks").body(Body::empty()).unwrap()).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn escopo_csrf_e_revogacao() {
    let (app, db) = setup(Fake(42, "Carol"), vec![WebUser { github_id: None, login: "carol".into(), scopes: vec!["tasks:view".into()] }]).await;
    let (poll, cookie) = login(&app).await;
    assert_eq!(poll["status"], "done");
    let cookie = cookie.unwrap();
    // O primeiro login fixa o id: renomear a conta depois não abre para outra pessoa.
    assert_eq!(access::load(db.conn()).await.unwrap().users[0].github_id, Some(42));

    let get = |uri: &str| Request::get(uri).header(header::COOKIE, &cookie).body(Body::empty()).unwrap();
    let (s, _, me) = call(&app, get("/api/me")).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(me["scopes"], json!(["tasks:view"]));
    assert_eq!(call(&app, get("/api/tasks")).await.0, StatusCode::OK);
    assert_eq!(call(&app, get("/api/history")).await.0, StatusCode::FORBIDDEN);

    // Escrita sem token CSRF, e de outra origem com token: recusadas.
    let csrf = me["csrf"].as_str().unwrap().to_string();
    let logout = |token: &str, origin: &str| {
        Request::post("/auth/logout").header(header::COOKIE, &cookie).header(header::HOST, "127.0.0.1:7600").header(header::ORIGIN, origin).header("x-csrf-token", token).body(Body::empty()).unwrap()
    };
    assert_eq!(call(&app, logout("", "http://127.0.0.1:7600")).await.0, StatusCode::FORBIDDEN);
    assert_eq!(call(&app, logout(&csrf, "http://evil.example")).await.0, StatusCode::FORBIDDEN);

    // Tirar da allowlist derruba a sessão na próxima chamada.
    access::save(db.conn(), &WebAccess { enabled: true, ..Default::default() }).await.unwrap();
    assert_eq!(call(&app, get("/api/tasks")).await.0, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn logout_encerra_e_cabecalhos_de_seguranca() {
    let (app, _db) = setup(Fake(1, "dona"), vec![WebUser { github_id: Some(1), login: "dona".into(), scopes: vec!["*".into()] }]).await;
    let cookie = login(&app).await.1.unwrap();
    let res = app.clone().oneshot(Request::get("/api/me").header(header::COOKIE, &cookie).body(Body::empty()).unwrap()).await.unwrap();
    assert_eq!(res.headers()["x-frame-options"], "DENY");
    assert_eq!(res.headers()[header::CACHE_CONTROL], "no-store");
    let csrf = serde_json::from_slice::<Value>(&res.into_body().collect().await.unwrap().to_bytes()).unwrap()["csrf"].as_str().unwrap().to_string();
    let (s, clear, _) = call(&app, Request::post("/auth/logout").header(header::COOKIE, &cookie).header("x-csrf-token", csrf).body(Body::empty()).unwrap()).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    assert_eq!(clear.as_deref(), Some("kyrios_sid="));
    assert_eq!(call(&app, Request::get("/api/me").header(header::COOKIE, &cookie).body(Body::empty()).unwrap()).await.0, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn painel_desligado_nega_e_escuta_local_por_padrao() {
    let (app, db) = setup(Fake(1, "dona"), vec![WebUser { github_id: Some(1), login: "dona".into(), scopes: vec!["*".into()] }]).await;
    let mut acc = access::load(db.conn()).await.unwrap();
    acc.enabled = false;
    access::save(db.conn(), &acc).await.unwrap();
    assert_eq!(login(&app).await.0["status"], "forbidden");
    assert!(kyrios_web::server::bind_addr(&WebAccess::default()).ip().is_loopback());
}

async fn session(app: &axum::Router) -> (String, String) {
    let cookie = login(app).await.1.unwrap();
    let (_, _, me) = call(app, Request::get("/api/me").header(header::COOKIE, &cookie).body(Body::empty()).unwrap()).await;
    (cookie, me["csrf"].as_str().unwrap().to_string())
}

fn rpc(cmd: &str, cookie: &str, csrf: &str, body: Value) -> Request<Body> {
    Request::post(format!("/api/rpc/{cmd}")).header(header::COOKIE, cookie).header("x-csrf-token", csrf).header(header::CONTENT_TYPE, "application/json").body(Body::from(body.to_string())).unwrap()
}

#[tokio::test]
async fn rpc_respeita_escopo_e_nao_devolve_senha() {
    let (app, db) = setup(Fake(1, "dona"), vec![WebUser { github_id: Some(1), login: "dona".into(), scopes: vec!["backups".into(), "tasks:view".into()] }]).await;
    let (cookie, csrf) = session(&app).await;

    let input = json!({ "input": { "name": "Prod", "engine": "mysql", "host": "db", "user": "root", "password": "senha-ultra-secreta", "backupPath": "/tmp/bk", "cronExpression": "0 2 * * *" } });
    let (s, _, created) = call(&app, rpc("create_backup_profile", &cookie, &csrf, input)).await;
    assert_eq!(s, StatusCode::OK, "{created}");
    assert_eq!(created["hasPassword"], true);
    let (_, _, list) = call(&app, rpc("list_backup_profiles", &cookie, &csrf, json!({}))).await;
    assert!(!list.to_string().contains("senha-ultra-secreta") && !created.to_string().contains("senha-ultra"));
    // Nem cifrada ela sai.
    let stored: String = db.conn().query("SELECT password FROM backup_profiles", ()).await.unwrap().next().await.unwrap().unwrap().get(0).unwrap();
    assert!(!list.to_string().contains(&stored));

    assert_eq!(call(&app, rpc("list_tasks", &cookie, &csrf, json!({}))).await.0, StatusCode::OK);
    assert_eq!(call(&app, rpc("create_task", &cookie, &csrf, json!({}))).await.0, StatusCode::FORBIDDEN);
    assert_eq!(call(&app, rpc("update_install", &cookie, &csrf, json!({}))).await.0, StatusCode::NOT_FOUND);
    assert_eq!(call(&app, rpc("list_tasks", &cookie, "", json!({}))).await.0, StatusCode::FORBIDDEN);
    // Erro de validação volta como {code, message}, igual ao app.
    let (s, _, err) = call(&app, rpc("update_backup_profile", &cookie, &csrf, json!({ "id": "nao-existe", "input": {} }))).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    assert!(err["code"].as_str().unwrap().starts_with("error."), "{err}");
}

#[test]
fn caminho_estatico_nao_sai_da_raiz() {
    use kyrios_web::server::safe_relative;
    assert_eq!(safe_relative("/assets/app.js").unwrap(), std::path::PathBuf::from("assets/app.js"));
    assert!(safe_relative("/").unwrap().as_os_str().is_empty());
    for bad in ["/../etc/passwd", "/assets/../../x", "/a/./b", "/C:/Windows", "/a\\..\\b"] {
        assert!(safe_relative(bad).is_none(), "{bad}");
    }
}

#[tokio::test]
async fn rede_usa_a_conta_da_sessao_e_servicos_exigem_escopo() {
    let (app, _db) = setup(Fake(9, "carol"), vec![WebUser { github_id: Some(9), login: "carol".into(), scopes: vec!["network:view".into()] }]).await;
    let (cookie, csrf) = session(&app).await;
    let (s, _, who) = call(&app, rpc("network_identity", &cookie, &csrf, json!({}))).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!((who["githubId"].as_i64(), who["githubLogin"].as_str()), (Some(9), Some("carol")));
    // Sem network:write não autoriza dispositivo; sem services:* não vê nem mexe em serviço.
    assert_eq!(call(&app, rpc("network_authorize", &cookie, &csrf, json!({ "deviceId": "X", "name": "n" }))).await.0, StatusCode::FORBIDDEN);
    assert_eq!(call(&app, rpc("nssm_list", &cookie, &csrf, json!({}))).await.0, StatusCode::FORBIDDEN);
    assert_eq!(call(&app, rpc("nssm_apply", &cookie, &csrf, json!({}))).await.0, StatusCode::FORBIDDEN);
    // O login da rede do app não existe no painel.
    assert_eq!(call(&app, rpc("network_login_start", &cookie, &csrf, json!({}))).await.0, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn eventos_ao_vivo_filtrados_pelo_escopo() {
    let (app, _db) = setup(Fake(3, "op"), vec![WebUser { github_id: Some(3), login: "op".into(), scopes: vec!["tasks:view".into()] }]).await;
    let (cookie, _) = session(&app).await;
    assert_eq!(call(&app, Request::get("/api/events").body(Body::empty()).unwrap()).await.0, StatusCode::UNAUTHORIZED);
    let res = app.clone().oneshot(Request::get("/api/events").header(header::COOKIE, &cookie).body(Body::empty()).unwrap()).await.unwrap();
    assert_eq!(res.headers()[header::CONTENT_TYPE], "text/event-stream");
    let mut body = res.into_body();
    // Assinante registrado ao abrir o stream: publica depois.
    tokio::spawn(async {
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        kyrios_web::events::publish("backup://step", json!({ "profileId": "p", "database": "segredo-de-backup" }));
        kyrios_web::events::publish("run://output", json!({ "taskId": "t1", "stream": "stdout", "line": "olá" }));
    });
    let mut seen = String::new();
    while !seen.contains("run://output") {
        let frame = tokio::time::timeout(std::time::Duration::from_secs(5), body.frame()).await.expect("evento chegou").unwrap().unwrap();
        if let Ok(d) = frame.into_data() {
            seen.push_str(&String::from_utf8_lossy(&d));
        }
    }
    assert!(seen.contains("event: run://output") && seen.contains("olá"), "{seen}");
    assert!(!seen.contains("segredo-de-backup"), "sem backups:view não recebe evento de backup");
}
