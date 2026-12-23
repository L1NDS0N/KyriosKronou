//! O caminho inteiro da CLI pelo canal local: conexão, conta, pedido, saída.
#![cfg(unix)]

use kyrios_cli::{remote, Lang};
use kyrios_core::db::{Db, DbConfig};
use kyrios_local::{Client, Error, Listener};
use serde_json::{json, Value};

struct Srv {
    dir: tempfile::TempDir,
    client: Client,
    stop: tokio::sync::oneshot::Sender<()>,
    task: tokio::task::JoinHandle<()>,
    db: Db,
}

async fn srv() -> Srv {
    let dir = tempfile::tempdir().unwrap();
    let db = Db::open(&DbConfig::Local { path: dir.path().join("k.db") }).await.unwrap();
    let endpoint = dir.path().join("k.sock").display().to_string();
    let (stop, rx) = tokio::sync::oneshot::channel::<()>();
    let task = tokio::spawn(kyrios_web::local::serve(db.conn().clone(), endpoint.clone(), async move {
        let _ = rx.await;
    }));
    let client = Client::new(endpoint);
    for _ in 0..50 {
        if client.reachable().await {
            return Srv { dir, client, stop, task, db };
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    panic!("canal não abriu");
}

async fn cli(s: &Srv, args: &[&str]) -> (i32, String, String) {
    let (mut out, mut err) = (vec![], vec![]);
    let code = remote::run(&s.client, args.iter().map(|a| a.to_string()).collect(), Lang::Pt, &mut out, &mut err).await;
    (code, String::from_utf8(out).unwrap(), String::from_utf8(err).unwrap())
}

#[tokio::test]
async fn comandos_leem_e_gravam_os_arquivos_de_quem_digitou() {
    let s = srv().await;
    let from = s.dir.path().join("t.json");
    std::fs::write(&from, json!({ "name": "Limpeza é", "scriptPath": "/s/x.ps1", "scriptType": "powershell", "cronExpression": "0 3 * * *" }).to_string()).unwrap();
    let (code, out, err) = cli(&s, &["tasks", "create", "--from-file", from.to_str().unwrap()]).await;
    assert_eq!((code, err.as_str()), (0, ""), "{out}");
    assert!(out.contains("Limpeza é"));

    let csv = s.dir.path().join("x.csv");
    let (code, out, _) = cli(&s, &["tasks", "list", "--csv", "-o", csv.to_str().unwrap()]).await;
    assert!(code == 0 && out.contains("Exportado"), "{out}");
    assert!(std::fs::read_to_string(&csv).unwrap().contains("Limpeza é"));

    let bad = s.dir.path().join("nao/existe.csv");
    let (code, out, err) = cli(&s, &["tasks", "list", "--csv", "-o", bad.to_str().unwrap()]).await;
    assert!(code == 1 && out.is_empty() && err.contains("error.io"), "{out} {err}");

    // Mesmos códigos de saída e o mesmo JSON de sempre.
    let (code, out, _) = cli(&s, &["tasks", "show", "nada", "--json"]).await;
    let v: Value = serde_json::from_str(&out).unwrap();
    assert_eq!((code, v["error"]["code"].as_str()), (3, Some("cli.notFound")));
    assert_eq!(cli(&s, &["tasks", "create", "--from-file", "/nao/existe"]).await.0, 2);
    assert_eq!(cli(&s, &["nada"]).await.0, 2);
    assert_eq!(cli(&s, &["--help"]).await.0, 0);
}

/// Listar milhares de linhas atravessa vários pedaços do HTTP.
#[tokio::test]
async fn saida_grande_chega_inteira() {
    let s = srv().await;
    for i in 0..300 {
        s.db.conn().execute("INSERT INTO app_meta (key, value) VALUES (?1, '')", libsql::params![format!("x{i}")]).await.unwrap();
    }
    let grants: Vec<Value> = (0..3000).map(|i| json!({ "sid": format!("uid:{i}"), "name": format!("çonta {i}"), "scopes": ["*:view"] })).collect();
    s.db.conn().execute("INSERT INTO app_meta (key, value) VALUES ('local_access', ?1)", libsql::params![json!(grants).to_string()]).await.unwrap();
    let (code, out, _) = cli(&s, &["access", "list", "--json"]).await;
    assert_eq!((code, serde_json::from_str::<Vec<Value>>(&out).unwrap().len()), (0, 3000));
}

#[tokio::test]
async fn servico_parado_no_meio_nao_parece_sucesso() {
    let s = srv().await;
    let client = s.client.clone();
    let _ = s.stop.send(());
    s.task.await.unwrap();
    assert!(matches!(client.request("GET", "/local/ping", None).await, Err(Error::Offline(_))));
    let (mut out, mut err) = (vec![], vec![]);
    let code = remote::run(&client, vec!["tasks".into(), "list".into()], Lang::Pt, &mut out, &mut err).await;
    assert!(code == 1 && String::from_utf8(err).unwrap().contains("service.offline"));
}

/// Quem conecta e não fala, ou fala outra coisa, não chega ao HTTP nem trava
/// os outros.
#[tokio::test]
async fn conexao_muda_nao_segura_o_canal() {
    use tokio::io::AsyncWriteExt;
    let s = srv().await;
    let path = s.dir.path().join("k.sock");
    let _quiet = tokio::net::UnixStream::connect(&path).await.unwrap();
    let mut other = tokio::net::UnixStream::connect(&path).await.unwrap();
    other.write_all(b"GET / HT").await.unwrap();
    let t = std::time::Instant::now();
    assert!(s.client.reachable().await);
    assert!(t.elapsed() < std::time::Duration::from_secs(2), "{:?}", t.elapsed());
    assert!(Listener::bind(path.to_str().unwrap()).is_err(), "canal vivo não é tomado");
}

/// Terminal fechado no meio de um `logs --follow` sem nada novo para mostrar:
/// o serviço percebe pela conexão, não pela próxima linha.
#[tokio::test]
async fn cliente_fechado_encerra_o_comando_no_servico() {
    let s = srv().await;
    let alive = || tokio::runtime::Handle::current().metrics().num_alive_tasks();
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    let before = alive();
    let req = json!({ "args": ["logs", "--follow", "--limit", "0"], "lang": "Pt" });
    let (status, body) = s.client.open("POST", remote::PATH, Some(&req)).await.unwrap();
    assert_eq!(status, 200);
    assert!(alive() > before);
    drop(body);
    for _ in 0..50 {
        if alive() <= before {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    panic!("{} tarefas, eram {before}", alive());
}
