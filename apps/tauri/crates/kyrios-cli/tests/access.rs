//! O que cada conta pode, e a CLI rodando para outro processo.

mod common;

use common::*;
use kyrios_cli::remote::{self, Request};
use kyrios_cli::{Ctx, Lang};
use kyrios_core::local_access::{self, Rights};
use serde_json::{json, Value};

fn only(ctx: &Ctx, scopes: &[&str]) -> Ctx {
    Ctx {
        conn: ctx.conn.clone(),
        log_dir: ctx.log_dir.clone(),
        user: r"LOJA\bia".into(),
        lang: Lang::Pt,
        nssm: None,
        poll: ctx.poll,
        rights: Rights { admin: false, scopes: kyrios_core::perms::expand(scopes) },
        remote: None,
    }
}

fn task(name: &str) -> Value {
    json!({ "name": name, "scriptPath": "/s/x.ps1", "scriptType": "powershell", "cronExpression": "0 3 * * *" })
}

#[tokio::test]
async fn conta_faz_so_o_que_foi_liberado() {
    let e = env().await;
    let _g = capture_audit(&e.ctx);
    let f = write_json(e.dir.path(), "t.json", &task("Lim"));
    assert_eq!(cli(&e.ctx, &["tasks", "create", "--from-file", &f]).await.code, 0);

    let bia = only(&e.ctx, &["tasks:view", "tasks:run", "logs:view"]);
    assert_eq!(cli(&bia, &["tasks", "list"]).await.code, 0);
    for args in [
        &["tasks", "disable", "Lim"][..],
        &["tasks", "create", "--from-file", &f],
        &["tasks", "update", "Lim", "--from-file", &f],
        &["tasks", "delete", "Lim", "--yes"],
        &["tasks", "run", "Lim", "--follow"],
        &["backups", "list"],
        &["syncs", "show", "x"],
        &["retention", "list"],
        &["services", "list"],
        &["summary"],
        &["history", "--kind", "backups"],
        &["history"],
        &["runs"],
        &["watch", "--iterations", "1"],
        &["requests"],
    ] {
        let r = cli(&bia, args).await;
        assert_eq!(r.code, 4, "{args:?}: {} {}", r.out, r.err);
        assert!(r.err.contains("cli.forbidden") && r.out.is_empty(), "{args:?}: {} {}", r.out, r.err);
    }
    assert_eq!(cli(&bia, &["logs"]).await.code, 0);
    let denied = audit_lines(&e.ctx).into_iter().filter(|l| l.fields.get("result").is_some_and(|r| r == "denied")).count();
    assert_eq!(denied, 15, "toda recusa deixa rastro com a conta");

    let none = only(&e.ctx, &[]);
    for args in [&["scheduler"][..], &["tasks", "list"], &["access", "list"]] {
        assert!(cli(&none, args).await.err.contains("cli.notAllowed"), "{args:?}");
    }
}

#[tokio::test]
async fn so_administrador_libera_contas() {
    let e = env().await;
    let everything = only(&e.ctx, &["*"]);
    for args in [&["access", "list"][..], &["access", "grant", "uid:7", "--scopes", "*"], &["access", "revoke", "uid:7"]] {
        let r = cli(&everything, args).await;
        assert!(r.code == 4 && r.err.contains("cli.adminOnly"), "{args:?}: {}", r.err);
    }
    assert!(cli(&e.ctx, &["access", "grant", "Todos"]).await.err.contains("cli.accountNotFound"));
    #[cfg(unix)]
    {
        let r = cli(&e.ctx, &["access", "grant", "uid:7", "--scopes", "tasks:vew"]).await;
        assert!(r.code == 2 && r.err.contains("tasks:vew"), "{}", r.err);
        let r = cli(&e.ctx, &["access", "grant", "uid:7", "--scopes", "tasks,logs:view"]).await;
        assert!(r.code == 0 && r.out.contains("SYSTEM"), "avisa o que tasks:write significa: {}", r.out);
        let r = cli(&e.ctx, &["access", "grant", "uid:7"]).await;
        assert!(r.code == 0 && !r.out.contains("SYSTEM"), "sem --scopes, só leitura: {}", r.out);
        assert_eq!(local_access::load(&e.ctx.conn).await.unwrap()[0].scopes, ["*:view"]);
        assert_eq!(cli(&e.ctx, &["access", "revoke", "uid:7"]).await.code, 0);
        assert_eq!(cli(&e.ctx, &["access", "revoke", "uid:7"]).await.code, 3);
    }
}

/// Mesma regra do painel web: quem só edita perfis não descobre a senha
/// guardada apontando o perfil para o servidor dele.
#[tokio::test]
async fn senha_guardada_nao_muda_de_servidor() {
    let e = env().await;
    let p = json!({ "name": "Banco", "engine": "mysql", "host": "db.lan", "user": "root", "password": "s3nha", "cronExpression": "0 3 * * *", "backupPath": e.dir.path().join("bk"), "databases": ["a"] });
    let f = write_json(e.dir.path(), "b.json", &p);
    let r = cli(&e.ctx, &["backups", "create", "--from-file", &f]).await;
    assert_eq!(r.code, 0, "{}", r.err);
    let mut evil = p.clone();
    evil["host"] = json!("evil.lan");
    evil.as_object_mut().unwrap().remove("password");
    let f = write_json(e.dir.path(), "b2.json", &evil);
    let bia = only(&e.ctx, &["backups"]);
    let r = cli(&bia, &["backups", "update", "Banco", "--from-file", &f]).await;
    assert!(r.code == 4 && r.err.contains("cli.passwordRequired"), "{}", r.err);
    assert_eq!(cli(&e.ctx, &["backups", "update", "Banco", "--from-file", &f]).await.code, 0, "quem pode tudo já tem a senha");
}

async fn frames(req: Request, ctx: Ctx) -> Vec<Value> {
    let mut o = remote::serve(req, ctx);
    let mut out = vec![];
    while let Some(l) = o.next().await {
        out.push(serde_json::from_slice(&l).unwrap());
    }
    out
}

/// O serviço é SYSTEM: não lê nem grava o caminho que o cliente mandou.
#[tokio::test]
async fn dentro_do_servico_nenhum_arquivo_do_cliente_e_aberto() {
    let e = env().await;
    let all = || only(&e.ctx, &["*"]);
    let secret = write_json(e.dir.path(), "segredo.json", &task("Lida do disco"));
    let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let create = args(&["tasks", "create", "--from-file", &secret]);
    let f = frames(Request { args: create.clone(), lang: Lang::En, input: None }, all()).await;
    assert_eq!(f.last().unwrap(), &json!({ "exit": 2 }), "{f:?}");
    let f = frames(Request { args: create, lang: Lang::En, input: Some(task("Mandada").to_string()) }, all()).await;
    assert_eq!(f.last().unwrap(), &json!({ "exit": 0 }), "{f:?}");
    assert!(f[0]["out"].as_str().unwrap().contains("Mandada"));

    let target = e.dir.path().join("saida.csv");
    let f = frames(Request { args: args(&["tasks", "list", "--csv", "-o", target.to_str().unwrap()]), lang: Lang::En, input: None }, all()).await;
    assert!(f[0]["file"].as_str().unwrap().contains("Mandada"), "{f:?}");
    assert!(!target.exists());
}

/// `watch` de quem fechou o terminal não fica rodando no serviço.
#[tokio::test]
async fn cliente_que_sai_encerra_o_acompanhamento() {
    let e = env().await;
    let ctx = only(&e.ctx, &["*"]);
    let _g = capture_audit(&e.ctx);
    let mut o = remote::serve(Request { args: vec!["logs".into(), "--follow".into(), "--kind".into(), "audit".into()], lang: Lang::En, input: None }, ctx);
    assert!(tokio::time::timeout(std::time::Duration::from_millis(200), o.next()).await.is_err(), "ficaria esperando");
    let tasks = tokio::runtime::Handle::current().metrics().num_alive_tasks();
    drop(o);
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    assert!(tokio::runtime::Handle::current().metrics().num_alive_tasks() < tasks);
}
