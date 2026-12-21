//! Execuções ao vivo, calendário, conflito de agenda, pré/pós da rede e o que
//! ficou só na janela — de ponta a ponta, sem rede. O ponto central: cada
//! item só aparece para quem pode ver a tela do tipo dele.

mod common;

use axum::http::{Method, StatusCode};
use common::*;
use kyrios_core::model::TaskInput;
use kyrios_core::repo::TaskRepo;
use kyrios_core::retention::repo::{RetentionInput, RetentionRepo};
use kyrios_core::executor::Stream;
use kyrios_core::runs::{self, LiveStatus, RunKind};
use serde_json::{json, Value};

fn task(name: &str, cron: &str) -> TaskInput {
    serde_json::from_value(json!({ "name": name, "cronExpression": cron, "scriptPath": "/bin/true" })).unwrap()
}

#[tokio::test]
async fn execucoes_filtradas_pelo_tipo() {
    let ctx = Ctx::new(&["runs:view", "tasks:view"]).await;
    let conn = ctx.db.conn();
    let t = runs::start(conn, RunKind::Task, "t1", "limpeza").await;
    let b = runs::start(conn, RunKind::Backup, "b1", "erp-prod").await;
    b.output(Stream::Stdout, "dump de erp_financeiro em 10.0.0.9");
    t.output(Stream::Stdout, "ok");
    tokio::time::sleep(std::time::Duration::from_millis(700)).await;
    let (tid, bid) = (t.id().unwrap().to_string(), b.id().unwrap().to_string());

    let (s, text, list) = ctx.get("/api/runs/active").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(list.as_array().unwrap().len(), 1, "{list}");
    assert_eq!(list[0]["targetId"], "t1");
    assert!(!text.contains("erp"), "backup vazou na lista: {text}");

    let (s, _, d) = ctx.get(&format!("/api/runs/{tid}?since=0")).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(d["lines"][0]["text"], "ok");
    // Saída de backup: 403, mesmo sabendo o id.
    let (s, text, _) = ctx.get(&format!("/api/runs/{bid}")).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    assert!(!text.contains("erp"));
    assert_eq!(ctx.get("/api/runs/target/b1").await.2, Value::Null);
    assert_eq!(ctx.get("/api/runs/target/t1").await.2["name"], "limpeza");
    assert_eq!(ctx.get("/api/runs/nao-existe").await.2, Value::Null);

    t.finish(LiveStatus::Success, "").await;
    let recent = ctx.get("/api/runs/recent").await.2;
    assert!(recent.as_array().unwrap().iter().all(|r| r["kind"] == "task"), "{recent}");
    b.finish(LiveStatus::Success, "").await;

    // Sem runs:view a barra não abre, nem com a tela do tipo.
    let ctx = Ctx::new(&["tasks:view", "backups:view"]).await;
    for uri in ["/api/runs/active", "/api/runs/recent", "/api/runs/target/t1", "/api/runs/x"] {
        assert_eq!(ctx.get(uri).await.0, StatusCode::FORBIDDEN, "{uri}");
    }
}

#[tokio::test]
async fn calendario_so_com_os_tipos_visiveis() {
    let ctx = Ctx::new(&["calendar:view", "tasks:view"]).await;
    let dir = tempfile::tempdir().unwrap();
    TaskRepo(ctx.db.conn()).create(task("limpeza", "0 3 * * *")).await.unwrap();
    let input: RetentionInput = serde_json::from_value(json!({ "name": "apagar-backups-erp", "folderPath": dir.path(), "cronExpression": "0 4 * * *" })).unwrap();
    RetentionRepo(ctx.db.conn()).create(input).await.unwrap();

    let from = chrono::Utc::now();
    let to = from + chrono::Duration::days(3);
    let uri = format!("/api/calendar?from={}&to={}", from.to_rfc3339_opts(chrono::SecondsFormat::Secs, true), to.to_rfc3339_opts(chrono::SecondsFormat::Secs, true));
    let (s, text, cal) = ctx.get(&uri).await;
    assert_eq!(s, StatusCode::OK, "{text}");
    assert!(text.contains("limpeza"));
    assert!(!text.contains("apagar-backups-erp"), "retenção vazou: {text}");
    assert_eq!(cal["totals"]["sources"], 1);

    // Ver tarefas não dá o calendário.
    let ctx = Ctx::new(&["*:view"]).await;
    assert_eq!(ctx.get(&uri).await.0, StatusCode::OK);
    let ctx = Ctx::new(&["tasks:view"]).await;
    assert_eq!(ctx.get(&uri).await.0, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn conflito_avisa_sem_dizer_o_que_a_conta_nao_ve() {
    let ctx = Ctx::new(&["tasks:write"]).await;
    let dir = tempfile::tempdir().unwrap();
    TaskRepo(ctx.db.conn()).create(task("limpeza", "0 3 * * *")).await.unwrap();
    let input: RetentionInput = serde_json::from_value(json!({ "name": "apagar-backups-erp", "folderPath": dir.path(), "cronExpression": "0 3 * * *" })).unwrap();
    RetentionRepo(ctx.db.conn()).create(input).await.unwrap();

    let (s, text, advice) = ctx.write(Method::POST, "/api/schedule/conflicts", json!({ "expression": "0 3 * * *" })).await;
    assert_eq!(s, StatusCode::OK, "{text}");
    assert_eq!(advice["totalConflicts"], 2);
    assert!(advice["suggestion"].is_object());
    assert!(!text.contains("apagar-backups-erp"), "{text}");
    let hidden = advice["conflicts"].as_array().unwrap().iter().find(|c| c["kind"] == "retention").unwrap();
    assert_eq!(hidden["name"], "");
    assert_eq!(hidden["id"], "");
    // Só leitura não usa a ajuda do formulário; e é POST: sem CSRF, nada.
    let ro = Ctx::new(&["*:view"]).await;
    assert_eq!(ro.write(Method::POST, "/api/schedule/conflicts", json!({ "expression": "0 3 * * *" })).await.0, StatusCode::FORBIDDEN);
    let (s, _, body) = send(&ctx.app, req(Method::POST, "/api/schedule/conflicts", Some(&ctx.cookie), None, Some(json!({ "expression": "0 3 * * *" })))).await;
    assert_eq!((s, body["code"].as_str()), (StatusCode::FORBIDDEN, Some("web.csrf")));
}

#[tokio::test]
async fn pre_pos_da_rede_trocar_tarefa_pede_tasks_run() {
    // Sem Syncthing aqui: a recusa vem antes de falar com o daemon.
    let ctx = Ctx::new(&["network:write"]).await;
    let hooks = json!({ "hooks": { "preTaskId": "t1", "preBlocks": true, "postTaskId": "", "compression": { "mode": "none", "level": 5, "archivePath": "", "extensions": [], "excludes": [], "minSizeBytes": 0 } } });
    let (s, _, body) = ctx.write(Method::PUT, "/api/network/hooks/pasta", hooks.clone()).await;
    assert_eq!((s, body["code"].as_str()), (StatusCode::FORBIDDEN, Some("web.forbidden")));
    // Com tasks:run passa da permissão (e cai no daemon ausente, não em 403).
    let ctx = Ctx::new(&["network:write", "tasks:run"]).await;
    assert_ne!(ctx.write(Method::PUT, "/api/network/hooks/pasta", hooks).await.0, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn escopos_das_rotas_da_rede_e_estatisticas() {
    let ro = Ctx::new(&["network:view", "backups:view"]).await;
    assert_eq!(ro.get("/api/network/hooks").await.0, StatusCode::OK);
    assert_eq!(ro.get("/api/backups/stats").await.0, StatusCode::OK);
    for (m, uri) in [
        (Method::POST, "/api/network/instances"),
        (Method::DELETE, "/api/network/instances/x"),
        (Method::POST, "/api/network/instances/x/start"),
        (Method::POST, "/api/network/folders/x/compress"),
        (Method::POST, "/api/network/folders/x/restore"),
        (Method::POST, "/api/network/folders/x/resume"),
    ] {
        let (s, _, body) = ro.write(m.clone(), uri, json!({ "name": "extra" })).await;
        assert_eq!((s, body["code"].as_str()), (StatusCode::FORBIDDEN, Some("web.forbidden")), "{m} {uri}");
    }
    // Remover instância é exclusão: `network:write` não basta.
    let w = Ctx::new(&["network:write", "network:run"]).await;
    assert_eq!(w.write(Method::DELETE, "/api/network/instances/x", json!({})).await.0, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn o_que_e_da_janela_continua_recusado() {
    let ctx = Ctx::new(&["*"]).await;
    for uri in ["/api/network/install", "/api/backups/tool-config", "/api/transfer/import-tasks", "/api/transfer/export-history", "/api/logs/export", "/api/services/apply"] {
        let (s, _, body) = ctx.write(Method::POST, uri, json!({})).await;
        assert_eq!((s, body["code"].as_str()), (StatusCode::NOT_IMPLEMENTED, Some("web.desktopOnly")), "{uri}");
    }
    // Erro do navegador: qualquer conta logada registra, mas com CSRF.
    assert_eq!(ctx.write(Method::POST, "/api/renderer-error", json!({ "message": "boom" })).await.0, StatusCode::OK);
    let none = Ctx::new(&[]).await;
    assert_eq!(none.write(Method::POST, "/api/renderer-error", json!({ "message": "boom" })).await.0, StatusCode::OK);
    let (s, _, _) = send(&none.app, req(Method::POST, "/api/renderer-error", Some(&none.cookie), None, Some(json!({ "message": "x" })))).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, _, _) = send(&none.app, req(Method::POST, "/api/renderer-error", None, None, Some(json!({ "message": "x" })))).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
}
