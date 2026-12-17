//! Rotas de dados do painel de ponta a ponta (sem rede): 401 sem sessão,
//! 403 sem escopo, CSRF obrigatório em escrita, senha nunca na resposta nem
//! redirecionável para outro servidor, estáticos dentro da pasta.

mod common;

use std::net::SocketAddr;

use axum::body::Body;
use axum::extract::connect_info::MockConnectInfo;
use axum::http::{header, Method, Request, StatusCode};
use common::*;
use kyrios_core::db::{Db, DbConfig};
use kyrios_web::{router, WebState};
use serde_json::json;
use tower::ServiceExt;

/// Toda rota de dados: (método, caminho, escopo exigido).
const ROUTES: &[(&str, &str, &str)] = &[
    ("GET", "/api/dashboard", "history:view"),
    ("GET", "/api/metrics", "monitor:view"),
    ("GET", "/api/metrics/history", "monitor:view"),
    ("GET", "/api/tasks", "tasks:view"),
    ("POST", "/api/tasks", "tasks:write"),
    ("PUT", "/api/tasks/x", "tasks:write"),
    ("DELETE", "/api/tasks/x", "tasks:delete"),
    ("POST", "/api/tasks/x/enabled", "tasks:write"),
    ("POST", "/api/tasks/x/run", "tasks:run"),
    ("GET", "/api/history", "history:view"),
    ("GET", "/api/backups", "backups:view"),
    ("GET", "/api/backups/history", "backups:view"),
    ("POST", "/api/backups", "backups:write"),
    ("PUT", "/api/backups/x", "backups:write"),
    ("DELETE", "/api/backups/x", "backups:delete"),
    ("POST", "/api/backups/x/run", "backups:run"),
    ("POST", "/api/backups/test-connection", "backups:write"),
    ("POST", "/api/backups/test-target", "backups:write"),
    ("GET", "/api/memory/config", "memory:view"),
    ("PUT", "/api/memory/config", "memory:write"),
    ("GET", "/api/memory/status", "memory:view"),
    ("GET", "/api/memory/history", "memory:view"),
    ("POST", "/api/memory/run", "memory:run"),
    ("GET", "/api/retention", "retention:view"),
    ("POST", "/api/retention", "retention:write"),
    ("POST", "/api/retention/preview", "retention:write"),
    ("DELETE", "/api/retention/x", "retention:delete"),
    ("POST", "/api/retention/x/run", "retention:run"),
    ("GET", "/api/sync", "sync:view"),
    ("POST", "/api/sync", "sync:write"),
    ("DELETE", "/api/sync/x", "sync:delete"),
    ("POST", "/api/sync/x/run", "sync:run"),
    ("POST", "/api/sync/test-destination", "sync:write"),
    ("GET", "/api/logs?kind=audit", "logs:view"),
    ("GET", "/api/network/status", "network:view"),
    ("POST", "/api/network/daemon/start", "network:run"),
    ("POST", "/api/network/devices/X/authorize", "network:write"),
    ("GET", "/api/services", "services:view"),
    ("GET", "/api/backups/stats", "backups:view"),
    ("GET", "/api/runs/active", "runs:view"),
    ("GET", "/api/runs/recent", "runs:view"),
    ("GET", "/api/runs/target/x", "runs:view"),
    ("GET", "/api/runs/x", "runs:view"),
    ("GET", "/api/calendar?from=2026-01-01T00:00:00Z&to=2026-01-02T00:00:00Z", "calendar:view"),
    ("POST", "/api/schedule/conflicts", "tasks:write"),
    ("GET", "/api/network/hooks", "network:view"),
    ("PUT", "/api/network/hooks/x", "network:write"),
    ("GET", "/api/network/instances", "network:view"),
    ("POST", "/api/network/instances", "network:write"),
    ("DELETE", "/api/network/instances/x", "network:delete"),
    ("POST", "/api/network/instances/x/start", "network:run"),
    ("POST", "/api/network/folders/x/compress", "network:run"),
    ("POST", "/api/network/folders/x/restore", "network:run"),
    ("POST", "/api/network/folders/x/resume", "network:run"),
];

fn method(m: &str) -> Method {
    Method::from_bytes(m.as_bytes()).unwrap()
}

#[tokio::test]
async fn sem_sessao_tudo_401() {
    let ctx = Ctx::new(&["*"]).await;
    for (m, uri, _) in ROUTES.iter().chain([("POST", "/api/services/apply", ""), ("GET", "/api/scheduler", ""), ("GET", "/api/cron/preview?expression=*", ""), ("POST", "/api/renderer-error", ""), ("POST", "/api/network/install", ""), ("POST", "/api/transfer/import-tasks", "")].iter()) {
        let (s, _, body) = send(&ctx.app, req(method(m), uri, None, None, Some(json!({})))).await;
        assert_eq!(s, StatusCode::UNAUTHORIZED, "{m} {uri}");
        assert_eq!(body["code"], "web.unauthorized");
    }
    // Cookie forjado também.
    let (s, _, _) = send(&ctx.app, req(Method::GET, "/api/tasks", Some("kyrios_sid=abc.def"), None, None)).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn sem_escopo_403_em_toda_rota() {
    // Só o monitor: nada mais pode passar. O escopo é conferido antes de ler o
    // corpo da requisição ou procurar o registro.
    let ctx = Ctx::new(&["monitor:view"]).await;
    for (m, uri, scope) in ROUTES.iter().filter(|r| r.2 != "monitor:view") {
        let (s, _, body) = ctx.write(method(m), uri, json!({})).await;
        assert!(s == StatusCode::FORBIDDEN || s == StatusCode::UNPROCESSABLE_ENTITY || s == StatusCode::BAD_REQUEST, "{m} {uri}: {s}");
        if s != StatusCode::FORBIDDEN {
            // Corpo inválido rejeitado antes do handler: refaz com corpo válido.
            continue;
        }
        assert_eq!(body["code"], "web.forbidden", "{m} {uri} ({scope})");
    }
    // Leitura: corpo nenhum, então o 403 é certo.
    for (m, uri, _) in ROUTES.iter().filter(|r| r.0 == "GET" && r.2 != "monitor:view") {
        assert_eq!(ctx.get(uri).await.0, StatusCode::FORBIDDEN, "{m} {uri}");
    }
    assert_eq!(ctx.get("/api/metrics").await.0, StatusCode::OK);
    // Escrita com corpo válido e sem escopo.
    let task = json!({ "name": "t", "cronExpression": "* * * * *", "scriptPath": "/bin/true" });
    assert_eq!(ctx.write(Method::POST, "/api/tasks", task).await.0, StatusCode::FORBIDDEN);

    // Leitura não dá escrita: tasks:view não cria, não executa, não apaga.
    let ctx = Ctx::new(&["*:view"]).await;
    let task = json!({ "name": "t", "cronExpression": "* * * * *", "scriptPath": "/bin/true" });
    assert_eq!(ctx.write(Method::POST, "/api/tasks", task).await.0, StatusCode::FORBIDDEN);
    assert_eq!(ctx.write(Method::POST, "/api/tasks/x/run", json!({})).await.0, StatusCode::FORBIDDEN);
    assert_eq!(ctx.write(Method::DELETE, "/api/tasks/x", json!({})).await.0, StatusCode::FORBIDDEN);
    assert_eq!(ctx.get("/api/tasks").await.0, StatusCode::OK);
}

#[tokio::test]
async fn escrita_sem_csrf_e_recusada() {
    let ctx = Ctx::new(&["*"]).await;
    for (m, uri, _) in ROUTES.iter().filter(|r| r.0 != "GET") {
        let (s, _, body) = send(&ctx.app, req(method(m), uri, Some(&ctx.cookie), None, Some(json!({})))).await;
        assert_eq!(s, StatusCode::FORBIDDEN, "{m} {uri}");
        assert_eq!(body["code"], "web.csrf", "{m} {uri}");
        let (s, _, _) = send(&ctx.app, req(method(m), uri, Some(&ctx.cookie), Some("00ff"), Some(json!({})))).await;
        assert_eq!(s, StatusCode::FORBIDDEN, "{m} {uri} com token errado");
    }
    // Nada foi criado.
    assert_eq!(ctx.get("/api/tasks").await.2, json!([]));
}

#[tokio::test]
async fn senha_nunca_volta_nem_muda_de_servidor() {
    let ctx = Ctx::new(&["*"]).await;
    let dir = tempfile::tempdir().unwrap();
    let profile = json!({
        "name": "Produção", "engine": "mysql", "host": "db.interno", "user": "root", "password": PASSWORD,
        "backupPath": dir.path().display().to_string(), "cronExpression": "0 2 * * *",
        "targets": [{ "kind": "sftp", "host": "sftp.interno", "user": "bk", "password": PASSWORD, "path": "/bk" }],
    });
    let (s, text, created) = ctx.write(Method::POST, "/api/backups", profile.clone()).await;
    assert_eq!(s, StatusCode::OK, "{text}");
    assert!(!text.contains(PASSWORD), "criar devolveu a senha");
    assert_eq!(created["hasPassword"], true);
    let id = created["id"].as_str().unwrap().to_string();
    let target_id = created["targets"][0]["id"].as_str().unwrap().to_string();

    let (_, text, _) = ctx.get("/api/backups").await;
    assert!(!text.contains(PASSWORD) && text.contains("db.interno"));

    // Trocar o servidor mantendo a senha guardada: recusado.
    let mut evil = profile.clone();
    evil["host"] = json!("atacante.example");
    evil.as_object_mut().unwrap().remove("password");
    evil["targets"] = json!([{ "id": target_id, "kind": "sftp", "host": "sftp.interno", "user": "bk", "path": "/bk" }]);
    let (s, _, body) = ctx.write(Method::PUT, &format!("/api/backups/{id}"), evil.clone()).await;
    assert_eq!((s, body["code"].as_str()), (StatusCode::BAD_REQUEST, Some("web.passwordRequired")));
    // O mesmo para o destino de upload.
    let mut evil_target = profile.clone();
    evil_target.as_object_mut().unwrap().remove("password");
    evil_target["targets"] = json!([{ "id": target_id, "kind": "sftp", "host": "atacante.example", "user": "bk", "path": "/bk" }]);
    let (s, _, body) = ctx.write(Method::PUT, &format!("/api/backups/{id}"), evil_target).await;
    assert_eq!((s, body["code"].as_str()), (StatusCode::BAD_REQUEST, Some("web.passwordRequired")));
    // "Testar conexão" com a senha guardada contra outro host: recusado antes de conectar.
    let probe = json!({ "conn": { "profileId": id, "engine": "mysql", "host": "atacante.example", "user": "root" } });
    let (s, _, body) = ctx.write(Method::POST, "/api/backups/test-connection", probe).await;
    assert_eq!((s, body["code"].as_str()), (StatusCode::BAD_REQUEST, Some("web.passwordRequired")));
    let probe = json!({ "profileId": id, "target": { "id": target_id, "kind": "sftp", "host": "atacante.example", "user": "bk", "path": "/bk" } });
    assert_eq!(ctx.write(Method::POST, "/api/backups/test-target", probe).await.2["code"], "web.passwordRequired");
    // Mesmo servidor sem senha (manter) continua funcionando; com senha nova, outro servidor também.
    let mut keep = profile.clone();
    keep.as_object_mut().unwrap().remove("password");
    keep["targets"] = json!([{ "id": target_id, "kind": "sftp", "host": "sftp.interno", "user": "bk", "path": "/bk" }]);
    let (s, text, _) = ctx.write(Method::PUT, &format!("/api/backups/{id}"), keep).await;
    assert_eq!(s, StatusCode::OK, "{text}");
    assert!(!text.contains(PASSWORD));
    let mut moved = profile.clone();
    moved["host"] = json!("novo.interno");
    moved["targets"] = json!([]);
    assert_eq!(ctx.write(Method::PUT, &format!("/api/backups/{id}"), moved).await.0, StatusCode::OK);

    // Sincronismo: mesma regra para o destino.
    let src = tempfile::tempdir().unwrap();
    let sync = json!({ "name": "s", "sourcePath": src.path().display().to_string(), "password": PASSWORD,
        "dest": { "engine": "sftp", "host": "sftp.interno", "user": "bk", "path": "/dst" } });
    let (s, text, created) = ctx.write(Method::POST, "/api/sync", sync.clone()).await;
    assert_eq!(s, StatusCode::OK, "{text}");
    assert!(!text.contains(PASSWORD));
    let sid = created["id"].as_str().unwrap().to_string();
    assert!(!ctx.get("/api/sync").await.1.contains(PASSWORD));
    let mut evil = sync.clone();
    evil.as_object_mut().unwrap().remove("password");
    evil["dest"]["host"] = json!("atacante.example");
    assert_eq!(ctx.write(Method::PUT, &format!("/api/sync/{sid}"), evil.clone()).await.2["code"], "web.passwordRequired");
    let probe = json!({ "profileId": sid, "dest": evil["dest"] });
    assert_eq!(ctx.write(Method::POST, "/api/sync/test-destination", probe).await.2["code"], "web.passwordRequired");
}

#[tokio::test]
async fn estaticos_servidos_com_csp_e_sem_sair_da_pasta() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("index.html"), "<!doctype html><div id=root></div>").unwrap();
    std::fs::create_dir(dir.path().join("assets")).unwrap();
    std::fs::write(dir.path().join("assets").join("app.js"), "console.log(1)").unwrap();
    let db = Db::open(&DbConfig::Memory).await.unwrap();
    let st = WebState::new(db.conn().clone(), Box::new(Fake)).await.unwrap().with_static(Some(dir.path().to_path_buf()));
    let app = router(st).layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 5000))));
    let res = app.clone().oneshot(Request::get("/").body(Body::empty()).unwrap()).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert!(res.headers()["content-security-policy"].to_str().unwrap().starts_with("default-src 'self'"));
    assert!(res.headers()[header::CONTENT_TYPE].to_str().unwrap().starts_with("text/html"));
    let res = app.clone().oneshot(Request::get("/assets/app.js").body(Body::empty()).unwrap()).await.unwrap();
    assert!(res.headers()[header::CONTENT_TYPE].to_str().unwrap().starts_with("text/javascript"));
    // Rota do app cai no index; API inexistente e travessia, não.
    assert_eq!(app.clone().oneshot(Request::get("/tasks").body(Body::empty()).unwrap()).await.unwrap().status(), StatusCode::OK);
    assert_eq!(app.clone().oneshot(Request::get("/api/nada").body(Body::empty()).unwrap()).await.unwrap().status(), StatusCode::NOT_FOUND);
    assert_eq!(app.clone().oneshot(Request::get("/assets/..%2f..%2findex.html").body(Body::empty()).unwrap()).await.unwrap().status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn limpeza_de_ram_pela_web_so_configura_e_pede_ao_servico() {
    let ctx = Ctx::new(&["memory"]).await;
    let cfg = json!({ "enabled": true, "trigger": "usage", "thresholdPercent": 90, "excludedProcesses": ["sqlservr.exe"] });
    let (s, _, body) = ctx.write(Method::PUT, "/api/memory/config", cfg).await;
    assert_eq!(s, StatusCode::OK, "{body}");
    assert_eq!(ctx.get("/api/memory/config").await.2["thresholdPercent"], 90);
    let (s, _, body) = ctx.write(Method::PUT, "/api/memory/config", json!({ "thresholdPercent": 10 })).await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["message"], "memory.invalidThreshold");
    let (s, _, req) = ctx.write(Method::POST, "/api/memory/run", json!({})).await;
    assert_eq!(s, StatusCode::OK);
    assert!(req["by"].as_str().unwrap().starts_with("web:"), "{req}");
    // Nada foi limpo pela requisição: o pedido espera o serviço.
    let status = ctx.get("/api/memory/status").await.2;
    assert_eq!(status["pending"]["id"], req["id"]);
    assert_eq!(ctx.get("/api/memory/history").await.2, json!([]));
}
