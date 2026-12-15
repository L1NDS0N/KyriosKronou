//! Auditoria no arquivo de log de verdade. Binário próprio: o assinante do
//! tracing é global aqui, sem disputar com os outros testes.

mod common;

use axum::http::{Method, StatusCode};
use common::*;
use kyrios_core::logs::{self, LogKind};
use serde_json::json;
use tracing_subscriber::prelude::*;

#[tokio::test]
async fn auditoria_grava_autor_ip_e_resultado() {
    let logdir = tempfile::tempdir().unwrap();
    let subscriber = tracing_subscriber::registry().with(kyrios_core::logs::FileLayer::new(logdir.path().to_path_buf(), "service"));
    tracing::subscriber::set_global_default(subscriber).unwrap();

    let ctx = Ctx::new(&["tasks", "services:view", "network"]).await;
    let task = json!({ "name": "limpeza", "cronExpression": "0 3 * * *", "scriptPath": "/bin/true" });
    let (s, _, created) = ctx.write(Method::POST, "/api/tasks", task).await;
    assert_eq!(s, StatusCode::OK);
    let id = created["id"].as_str().unwrap().to_string();
    assert_eq!(ctx.write(Method::DELETE, &format!("/api/tasks/{id}"), json!({})).await.0, StatusCode::OK);
    // Recusas também ficam registradas: escopo faltando e o que só a janela faz.
    assert_eq!(ctx.get("/api/backups").await.0, StatusCode::FORBIDDEN);
    assert_eq!(ctx.write(Method::POST, "/api/services/apply", json!({})).await.2["code"], "web.desktopOnly");
    // Rotas da Rede fase 2: falha (sem Syncthing aqui) também é rastro.
    assert_ne!(ctx.write(Method::POST, "/api/network/instances", json!({ "name": "extra" })).await.0, StatusCode::OK);

    let audit = logs::read(logdir.path(), LogKind::Audit, 1, 100, chrono::Local::now().date_naive());
    let find = |action: &str| audit.iter().find(|e| e.fields.get("action").map(String::as_str) == Some(action)).unwrap_or_else(|| panic!("sem {action} em {audit:#?}")).clone();
    for (action, result) in [("web.login", None), ("web.task.create", Some("success")), ("web.task.delete", Some("success")), ("web.forbidden", Some("denied")), ("web.desktopOnly", Some("denied")), ("web.network.createInstance", Some("failure"))] {
        let e = find(action);
        assert_eq!(e.fields["actor"], "carol#42", "{action}");
        assert_eq!(e.fields["ip"], "10.0.0.5", "{action}");
        assert_eq!(e.fields.get("result").map(String::as_str), result, "{action}");
    }
    assert!(find("web.task.create").fields["detail"].contains("limpeza"));
    assert!(find("web.forbidden").fields["detail"].contains("backups:view"));
    drop(ctx.db);
}

