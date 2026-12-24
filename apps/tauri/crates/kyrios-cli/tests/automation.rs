//! Mutações auditadas, "executar agora" pelo dono do lease e acompanhamento.
mod common;

use std::sync::Arc;
use std::time::Duration;

use common::{audit_lines, capture_audit, cli, env, write_json, Res};
use kyrios_cli::{exit, Ctx};
use kyrios_core::lease::Role;
use kyrios_core::scheduler::{Scheduler, SchedulerHooks};
use serde_json::json;

struct Quiet;
impl kyrios_core::executor::RunObserver for Quiet {}
impl kyrios_core::backup::BackupObserver for Quiet {}
impl kyrios_core::sync::run::SyncObserver for Quiet {}
impl SchedulerHooks for Quiet {}

/// Tarefa que imprime e sai com `code`. Cron que nunca vence no teste.
fn task_json(name: &str, code: i32) -> serde_json::Value {
    let (exe, args) = if cfg!(windows) {
        ("cmd".to_string(), vec!["/C".to_string(), format!("echo ola-cli & exit /b {code}")])
    } else {
        ("/bin/sh".to_string(), vec!["-c".to_string(), format!("echo ola-cli; exit {code}")])
    };
    json!({ "name": name, "cronExpression": "0 0 1 1 *", "scriptPath": exe, "scriptKind": "exe", "arguments": args, "timeoutSecs": 30 })
}

#[tokio::test]
async fn crud_por_json_com_auditoria_e_codigos() {
    let e = env().await;
    let _audit = capture_audit(&e.ctx);
    let d = e.dir.path();
    let f = write_json(d, "t.json", &task_json("Eco", 0));
    let r = cli(&e.ctx, &["tasks", "create", "--from-file", &f, "--json"]).await;
    assert_eq!(r.code, exit::OK, "{}", r.out);
    let id = r.json()["id"].as_str().unwrap().to_string();

    let r = cli(&e.ctx, &["tasks", "disable", "eco"]).await;
    assert!(r.out.contains("Desativação concluída: tarefa \"Eco\""), "{}", r.out);
    assert_eq!(cli(&e.ctx, &["tasks", "show", &id, "--json"]).await.json()["enabled"], false);
    assert_eq!(cli(&e.ctx, &["tasks", "enable", &id, "--json"]).await.json()["enabled"], true);

    let mut changed = task_json("Eco 2", 0);
    changed["cronExpression"] = json!("*/5 * * * *");
    let f2 = write_json(d, "t2.json", &changed);
    let r = cli(&e.ctx, &["tasks", "update", "Eco", "--from-file", &f2, "--json"]).await;
    assert_eq!((r.code, r.json()["cronExpression"].as_str()), (exit::OK, Some("*/5 * * * *")));

    // Erros com código estável.
    let bad = write_json(d, "bad.json", &json!({ "name": "x" }));
    assert_eq!(cli(&e.ctx, &["tasks", "create", "--from-file", &bad]).await.code, exit::USAGE);
    let mut cron = task_json("x", 0);
    cron["cronExpression"] = json!("61 * * * *");
    let cron = write_json(d, "cron.json", &cron);
    let r = cli(&e.ctx, &["tasks", "create", "--from-file", &cron, "--json"]).await;
    assert_eq!((r.code, r.json()["error"]["code"].as_str()), (exit::USAGE, Some("error.invalidCron")));
    assert_eq!(cli(&e.ctx, &["tasks", "create", "--from-file", "/nao/existe.json"]).await.code, exit::USAGE);
    let r = cli(&e.ctx, &["tasks", "show", "nenhuma", "--json"]).await;
    assert_eq!((r.code, r.json()["error"]["code"].as_str()), (exit::NOT_FOUND, Some("cli.notFound")));
    let src = d.join("origem");
    std::fs::create_dir_all(&src).unwrap();
    let inside = write_json(d, "s.json", &json!({ "name": "Loop", "sourcePath": src.display().to_string(), "dest": {"engine": "local", "path": src.join("dentro").display().to_string()} }));
    assert_eq!(cli(&e.ctx, &["syncs", "create", "--from-file", &inside]).await.code, exit::REFUSED);

    // Dois com o mesmo nome: só pelo ID.
    cli(&e.ctx, &["tasks", "create", "--from-file", &write_json(d, "a.json", &task_json("Dup", 0))]).await;
    cli(&e.ctx, &["tasks", "create", "--from-file", &write_json(d, "b.json", &task_json("dup", 0))]).await;
    assert_eq!(cli(&e.ctx, &["tasks", "show", "DUP"]).await.code, exit::USAGE);

    let r = cli(&e.ctx, &["tasks", "delete", &id]).await;
    assert_eq!(r.code, exit::REFUSED, "remover exige --yes");
    assert!(r.err.contains("--yes"));
    assert_eq!(cli(&e.ctx, &["tasks", "delete", &id, "--yes"]).await.code, exit::OK);
    assert_eq!(cli(&e.ctx, &["tasks", "show", &id]).await.code, exit::NOT_FOUND);

    let audit = audit_lines(&e.ctx);
    let actions: Vec<(&str, &str)> = audit.iter().map(|a| (a.fields["action"].as_str(), a.fields["result"].as_str())).collect();
    for want in [("cli.task.create", "success"), ("cli.task.enabled", "success"), ("cli.task.update", "success"), ("cli.task.delete", "success"), ("cli.task.create", "failure"), ("cli.sync.create", "failure")] {
        assert!(actions.contains(&want), "{want:?} em {actions:?}");
    }
    assert!(audit.iter().all(|a| a.fields["via"] == "cli" && a.fields["actor"] == "ana" && a.source == "cli"));
    // O corpo da entrada nunca vai para a auditoria.
    assert!(audit.iter().all(|a| !a.fields["detail"].contains("ola-cli")));
}

#[tokio::test]
async fn senha_do_backup_nunca_sai_nem_na_auditoria() {
    let e = env().await;
    let _audit = capture_audit(&e.ctx);
    let f = write_json(e.dir.path(), "b.json", &json!({
        "name": "Banco", "engine": "mysql", "host": "db", "user": "root", "password": "segredo-123",
        "backupPath": e.dir.path().display().to_string(), "cronExpression": "0 2 * * *"
    }));
    let r = cli(&e.ctx, &["backups", "create", "--from-file", &f, "--json"]).await;
    assert_eq!(r.code, exit::OK);
    assert!(!r.out.contains("segredo") && r.json()["hasPassword"] == true);
    let r = cli(&e.ctx, &["backups", "update", "Banco", "--from-file", &f]).await;
    assert!(!r.out.contains("segredo"));
    assert!(audit_lines(&e.ctx).iter().all(|a| !format!("{:?}", a.fields).contains("segredo")));
}

/// A CLI como dono do lease vê: um `Scheduler` da "janela" neste processo,
/// tiquetaqueando enquanto o comando espera.
async fn with_owner(ctx: &Ctx, sched: &mut Scheduler<Quiet>, args: &[&str]) -> Res {
    let fut = cli(ctx, args);
    tokio::pin!(fut);
    loop {
        tokio::select! {
            r = &mut fut => return r,
            _ = tokio::time::sleep(Duration::from_millis(40)) => { sched.tick().await.unwrap(); }
        }
    }
}

#[tokio::test]
async fn executar_agora_e_pedido_ao_dono_do_lease() {
    let e = env().await;
    let _audit = capture_audit(&e.ctx);
    let d = e.dir.path();
    cli(&e.ctx, &["tasks", "create", "--from-file", &write_json(d, "ok.json", &task_json("Eco", 0))]).await;
    cli(&e.ctx, &["tasks", "create", "--from-file", &write_json(d, "bad.json", &task_json("Falha", 3))]).await;

    // Sem agendador vivo a CLI recusa: nunca executa por conta própria.
    let r = cli(&e.ctx, &["tasks", "run", "Eco", "--json"]).await;
    assert_eq!((r.code, r.json()["error"]["code"].as_str()), (exit::REFUSED, Some("cli.noScheduler")));
    assert!(kyrios_core::requests::list(&e.ctx.conn, 10).await.unwrap().is_empty());
    let s = cli(&e.ctx, &["scheduler", "--json"]).await.json();
    assert_eq!(s["alive"], false);

    let mut sched = Scheduler::new(e.ctx.conn.clone(), Role::Gui, Arc::new(Quiet));
    assert!(sched.tick().await.unwrap());
    let s = cli(&e.ctx, &["scheduler", "--json"]).await.json();
    assert_eq!((s["alive"].as_bool(), s["owner"]["role"].as_str()), (Some(true), Some("gui")));
    assert!(cli(&e.ctx, &["scheduler"]).await.out.contains("Agendador: janela"));

    // Sem --wait: só o pedido; a CLI não muda o dono do lease.
    let r = cli(&e.ctx, &["tasks", "run", "Eco", "--json"]).await;
    assert_eq!((r.code, r.json()["status"].as_str()), (exit::OK, Some("pending")));
    let pending = cli(&e.ctx, &["requests", "--json"]).await.json();
    assert_eq!(pending[0]["requestedBy"], "cli:ana");
    let again = cli(&e.ctx, &["tasks", "run", "Eco", "--json"]).await.json();
    assert_eq!(again["id"], r.json()["id"], "dois pedidos seguidos = uma execução");

    // --wait: o dono consome e o código de saída diz o resultado.
    let r = with_owner(&e.ctx, &mut sched, &["tasks", "run", "Eco", "--wait", "--json", "--timeout", "30"]).await;
    assert_eq!(r.code, exit::OK, "{}", r.out);
    assert_eq!((r.json()["status"].as_str(), r.json()["runStatus"].as_str(), r.json()["takenBy"].as_str().and_then(|t| t.split(':').next().map(String::from)).as_deref()), (Some("done"), Some("success"), Some("gui")));
    let r = with_owner(&e.ctx, &mut sched, &["tasks", "run", "Falha", "--wait", "--json"]).await;
    assert_eq!((r.code, r.json()["data"]["runStatus"].as_str()), (exit::RUN_FAILED, Some("error")));

    // --follow mostra a saída ao vivo da execução que o pedido gerou.
    let r = with_owner(&e.ctx, &mut sched, &["tasks", "run", "Eco", "--follow"]).await;
    assert_eq!(r.code, exit::OK);
    assert!(r.out.contains("ola-cli") && r.out.contains("Terminou: success"), "{}", r.out);

    // Alvo já rodando: recusa sem pedir.
    let task_id = cli(&e.ctx, &["tasks", "show", "Eco", "--json"]).await.json()["id"].as_str().unwrap().to_string();
    let live = kyrios_core::runs::start(&e.ctx.conn, kyrios_core::runs::RunKind::Task, &task_id, "Eco").await;
    let r = cli(&e.ctx, &["tasks", "run", "Eco", "--json"]).await;
    assert_eq!((r.code, r.json()["error"]["code"].as_str()), (exit::REFUSED, Some("cli.busy")));
    live.finish(kyrios_core::runs::LiveStatus::Success, "").await;

    // Tempo esgotado: ninguém tiquetaqueando.
    let r = cli(&e.ctx, &["tasks", "run", "Eco", "--wait", "--timeout", "0", "--json"]).await;
    assert_eq!((r.code, r.json()["error"]["code"].as_str()), (exit::TIMEOUT, Some("cli.waitTimeout")));

    let audit = audit_lines(&e.ctx);
    let runs: Vec<&str> = audit.iter().filter(|a| a.fields["action"] == "cli.task.run").map(|a| a.fields["result"].as_str()).collect();
    assert!(runs.contains(&"denied") && runs.contains(&"success"), "{runs:?}");
}

#[tokio::test]
async fn runs_e_watch_seguem_a_execucao() {
    let e = env().await;
    let d = e.dir.path();
    cli(&e.ctx, &["tasks", "create", "--from-file", &write_json(d, "ok.json", &task_json("Eco", 0))]).await;
    let mut sched = Scheduler::new(e.ctx.conn.clone(), Role::Gui, Arc::new(Quiet));
    sched.tick().await.unwrap();
    assert_eq!(with_owner(&e.ctx, &mut sched, &["tasks", "run", "Eco", "--wait"]).await.code, exit::OK);

    let runs = cli(&e.ctx, &["runs", "--json"]).await.json();
    let run_id = runs[0]["runId"].as_str().unwrap().to_string();
    assert_eq!(runs[0]["status"], "success");
    let human = cli(&e.ctx, &["runs"]).await.out;
    assert!(human.contains("Eco") && human.contains("100%"), "{human}");

    let r = cli(&e.ctx, &["watch", &run_id, "--json", "--iterations", "3"]).await;
    let events: Vec<serde_json::Value> = r.out.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    // O `echo` do cmd guarda o espaço antes do `&`.
    assert!(events.iter().any(|v| v["text"].as_str().is_some_and(|t| t.trim() == "ola-cli")), "{}", r.out);
    assert_eq!(events.last().unwrap()["summary"]["status"], "success");
    assert_eq!(cli(&e.ctx, &["watch", "nao-existe"]).await.code, exit::NOT_FOUND);

    let r = cli(&e.ctx, &["watch", "--iterations", "1"]).await;
    assert!(r.out.contains("Nenhuma execução em andamento"), "{}", r.out);
    let r = cli(&e.ctx, &["watch", "--iterations", "2", "--json"]).await;
    assert_eq!(r.out.lines().count(), 2);
    assert!(r.out.lines().all(|l| serde_json::from_str::<serde_json::Value>(l).unwrap()["runs"].is_array()));
}

#[tokio::test]
async fn servicos_nssm_so_leitura_sem_parametros() {
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut e = env().await;
    let r = cli(&e.ctx, &["services", "list", "--json"]).await;
    assert_eq!((r.code, r.json()["error"]["code"].as_str()), (exit::REFUSED, Some("services.nssmNotFound")));
    #[cfg(unix)]
    {
        // nssm falso respondendo em UTF-16, como no Windows (ver nssm.rs).
        let exe = e.dir.path().join("nssm");
        std::fs::write(&exe, r#"#!/bin/sh
out() { printf '%s' "$1" | iconv -f utf-8 -t utf-16le; }
case "$1" in
  list) out "nginx" ;;
  status) [ "$2" = nginx ] || { out "Can't open service!"; exit 1; }; out SERVICE_RUNNING ;;
  get) case "$3" in Start) out SERVICE_AUTO_START ;; AppParameters) out "--senha=segredo-app" ;; *) out "C:\x\$3" ;; esac ;;
esac
exit 0
"#).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        e.ctx.nssm = Some(exe);
        let r = cli(&e.ctx, &["services", "list", "--json"]).await;
        assert_eq!(r.code, exit::OK, "{}", r.out);
        assert!(!r.out.contains("segredo"), "{}", r.out);
        let v = r.json();
        assert_eq!((v[0]["name"].as_str(), v[0]["state"].as_str(), v[0]["hasParameters"].as_bool()), (Some("nginx"), Some("running"), Some(true)));
        assert!(cli(&e.ctx, &["services", "list"]).await.out.contains("nginx"));
        assert_eq!(cli(&e.ctx, &["services", "show", "nginx", "--json"]).await.json()["name"], "nginx");
        assert_eq!(cli(&e.ctx, &["services", "show", "outro"]).await.code, exit::NOT_FOUND);
        assert_eq!(cli(&e.ctx, &["services", "show", "a;b"]).await.code, exit::REFUSED);
    }
}
