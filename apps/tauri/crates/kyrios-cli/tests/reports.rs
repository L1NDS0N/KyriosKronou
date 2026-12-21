//! Comandos só de leitura: uso, resumo, listas, histórico e logs.
mod common;

use chrono::{Duration as ChronoDuration, Utc};
use common::{cli, env, write_json};
use kyrios_cli::exit;
use kyrios_core::model::{HistoryEntry, RunStatus};
use kyrios_core::repo::HistoryRepo;
use serde_json::json;

#[tokio::test]
async fn uso_ajuda_e_codigos() {
    let e = env().await;
    assert_eq!(cli(&e.ctx, &["--help"]).await.code, exit::OK);
    let r = cli(&e.ctx, &["inexistente"]).await;
    assert_eq!(r.code, exit::USAGE);
    assert!(!r.err.is_empty());
    let r = cli(&e.ctx, &["tasks", "lixo", "--json"]).await;
    assert_eq!((r.code, r.json()["error"]["code"].as_str()), (exit::USAGE, Some("cli.usage")));
    // Sem subcomando: a ajuda, mas como uso inválido.
    assert_eq!(cli(&e.ctx, &[]).await.code, exit::USAGE);
}

#[tokio::test]
async fn resumo_humano_nos_dois_idiomas_e_json() {
    let e = env().await;
    let pt = cli(&e.ctx, &["summary"]).await;
    assert_eq!(pt.code, exit::OK);
    assert!(pt.out.contains("Κύριος Χρόνος") && pt.out.contains("Tarefas: 0"), "{}", pt.out);
    assert!(pt.out.contains("ninguém executando"));
    let en = cli(&e.ctx, &["summary", "--lang", "en"]).await;
    assert!(en.out.contains("Tasks: 0") && en.out.contains("nobody running"), "{}", en.out);
    let j = cli(&e.ctx, &["summary", "--json"]).await.json();
    assert_eq!(j["dashboard"]["totalTasks"], 0);
    assert_eq!(j["scheduler"]["alive"], false);
    assert_eq!(j["running"], 0);
}

fn entry(task: &str, name: &str, days_ago: i64, status: RunStatus, msg: &str) -> HistoryEntry {
    HistoryEntry {
        id: uuid(),
        task_id: task.into(),
        task_name: name.into(),
        started_at: Utc::now() - ChronoDuration::days(days_ago),
        duration_ms: 1500,
        status,
        exit_code: Some(0),
        message: msg.into(),
        stdout: String::new(),
        stderr: String::new(),
    }
}

fn uuid() -> String {
    format!("{:x}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos())
}

#[tokio::test]
async fn historico_com_filtros_e_exportacao() {
    let e = env().await;
    let h = HistoryRepo(&e.ctx.conn);
    h.insert(&entry("t1", "Relatório", 0, RunStatus::Success, "ok")).await.unwrap();
    h.insert(&entry("t1", "Relatório", 3, RunStatus::Error, "=HYPERLINK(\"x\")")).await.unwrap();
    h.insert(&entry("t2", "Outra", 10, RunStatus::Timeout, "lenta")).await.unwrap();

    let all = cli(&e.ctx, &["history", "--json"]).await.json();
    assert_eq!(all.as_array().unwrap().len(), 3);
    assert_eq!(all[0]["kind"], "task");

    let since = (chrono::Local::now() - ChronoDuration::days(5)).format("%Y-%m-%d").to_string();
    let r = cli(&e.ctx, &["history", "--json", "--since", &since]).await.json();
    assert_eq!(r.as_array().unwrap().len(), 2);
    let r = cli(&e.ctx, &["history", "--json", "--status", "error"]).await.json();
    assert_eq!((r.as_array().unwrap().len(), r[0]["targetName"].as_str()), (1, Some("Relatório")));
    let r = cli(&e.ctx, &["history", "--json", "--target", "outra", "--kind", "tasks"]).await.json();
    assert_eq!(r.as_array().unwrap().len(), 1);
    let r = cli(&e.ctx, &["history", "--json", "--kind", "backups"]).await.json();
    assert!(r.as_array().unwrap().is_empty());
    let until = (chrono::Local::now() - ChronoDuration::days(10)).format("%Y-%m-%d").to_string();
    let r = cli(&e.ctx, &["history", "--json", "--until", &until]).await.json();
    assert_eq!(r.as_array().unwrap().len(), 1, "--until inclui o dia");
    assert_eq!(cli(&e.ctx, &["history", "--since", "ontem"]).await.code, exit::USAGE);

    // CSV com a fórmula neutralizada, na saída e em arquivo.
    let csv = cli(&e.ctx, &["history", "--csv"]).await;
    assert!(csv.out.starts_with("\"kind\",\"runId\""), "{}", csv.out);
    assert!(csv.out.contains("\"'=HYPERLINK(\"\"x\"\")\""), "{}", csv.out);
    let file = e.dir.path().join("h.json");
    let r = cli(&e.ctx, &["history", "--json", "-o", file.to_str().unwrap()]).await;
    assert_eq!(r.code, exit::OK);
    let saved: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!(saved.as_array().unwrap().len(), 3);

    let human = cli(&e.ctx, &["history"]).await.out;
    assert!(human.contains("INÍCIO") && human.contains("Relatório") && human.contains("tarefa"), "{human}");
}

#[tokio::test]
async fn listas_de_todos_os_tipos_sem_senha() {
    let e = env().await;
    let d = e.dir.path();
    let src = d.join("origem");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::create_dir_all(d.join("bk")).unwrap();
    let f = write_json(d, "b.json", &json!({
        "name": "Banco", "engine": "mysql", "host": "127.0.0.1", "user": "root", "password": "segredo-123",
        "backupPath": d.join("bk").display().to_string(), "cronExpression": "0 2 * * *",
        "targets": [{"kind": "ftp", "host": "ftp.local", "user": "u", "password": "segredo-ftp", "path": "/x"}]
    }));
    let r = cli(&e.ctx, &["backups", "create", "--from-file", &f, "--json"]).await;
    assert_eq!(r.code, exit::OK, "{} {}", r.out, r.err);
    let f = write_json(d, "s.json", &json!({
        "name": "Espelho", "sourcePath": src.display().to_string(), "dest": {"engine": "local", "path": d.join("dst").display().to_string()}, "password": "segredo-sync"
    }));
    let r = cli(&e.ctx, &["syncs", "create", "--from-file", &f]).await;
    assert_eq!(r.code, exit::OK, "{} {}", r.out, r.err);
    let f = write_json(d, "r.json", &json!({ "name": "Limpeza", "folderPath": d.join("bk").display().to_string(), "cronExpression": "0 4 * * *" }));
    let r = cli(&e.ctx, &["retention", "create", "--from-file", &f]).await;
    assert_eq!(r.code, exit::OK, "{} {}", r.out, r.err);

    for kind in ["tasks", "backups", "syncs", "retention"] {
        let r = cli(&e.ctx, &[kind, "list", "--json"]).await;
        assert_eq!(r.code, exit::OK);
        assert!(!r.out.contains("segredo"), "{kind}: {}", r.out);
        assert!(!r.out.to_lowercase().contains("\"password\""), "{kind}: {}", r.out);
        let csv = cli(&e.ctx, &[kind, "list", "--csv"]).await.out;
        assert!(csv.starts_with("\"id\",\"name\""));
    }
    let b = cli(&e.ctx, &["backups", "show", "banco", "--json"]).await.json();
    assert_eq!(b["hasPassword"], true);
    let human = cli(&e.ctx, &["backups", "show", "Banco"]).await.out;
    assert!(!human.contains("segredo") && human.contains("0 2 * * *"), "{human}");
    let s = cli(&e.ctx, &["syncs", "list"]).await.out;
    assert!(s.contains("Espelho") && s.contains("NOME"), "{s}");
    assert_eq!(cli(&e.ctx, &["tasks", "list", "--lang", "en"]).await.out.trim(), "(nothing)");
}

#[tokio::test]
async fn logs_lidos_exportados_e_seguidos() {
    use kyrios_core::logs::{file_for, LogEntry};
    let e = env().await;
    let today = chrono::Local::now().date_naive();
    let path = file_for(&e.ctx.log_dir, today);
    let mk = |target: &str, level: &str, msg: &str| {
        serde_json::to_string(&LogEntry { ts: Utc::now(), level: level.into(), target: target.into(), message: msg.into(), source: "service".into(), pid: 1, fields: Default::default() }).unwrap() + "\n"
    };
    std::fs::write(&path, mk("kyrios_core", "INFO", "início") + &mk("audit", "INFO", "=cmd") + &mk("kyrios_core", "ERROR", "falhou")).unwrap();
    let app = cli(&e.ctx, &["logs", "--json"]).await.json();
    assert_eq!(app.as_array().unwrap().len(), 2);
    let errs = cli(&e.ctx, &["logs", "--kind", "errors", "--json"]).await.json();
    assert_eq!(errs[0]["message"], "falhou");
    let csv = cli(&e.ctx, &["logs", "--kind", "audit", "--csv"]).await.out;
    assert!(csv.contains("\"'=cmd\""), "{csv}");

    // --follow: mostra o que já havia e depois só as linhas novas e completas.
    let append = async {
        tokio::time::sleep(std::time::Duration::from_millis(80)).await;
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
        f.write_all(mk("kyrios_core", "INFO", "nova").as_bytes()).unwrap();
        f.write_all(b"{\"meia\":").unwrap();
    };
    let (r, _) = tokio::join!(cli(&e.ctx, &["logs", "--follow", "--json", "--iterations", "5"]), append);
    assert_eq!(r.code, exit::OK);
    let msgs: Vec<String> = r.out.lines().map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap()["message"].as_str().unwrap().to_string()).collect();
    assert_eq!(msgs, vec!["início", "falhou", "nova"]);
}
