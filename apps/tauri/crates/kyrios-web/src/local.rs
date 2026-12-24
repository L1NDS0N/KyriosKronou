//! O serviço atendendo quem está na mesma máquina, pelo canal local.
//!
//! Sem porta de rede, sem cookie e sem CSRF: quem está do outro lado é a conta
//! que o Windows informa a cada conexão (`kyrios_local`), e o que ela pode vem
//! de `kyrios_core::local_access`, relido a cada pedido. Atende a CLI e a
//! janela: esta usa as rotas do painel web (`api`) mais as que só fazem
//! sentido na máquina (`window`).

use std::convert::Infallible;
use std::time::Duration;

use axum::body::Body;
use axum::extract::connect_info::Connected;
use axum::extract::{ConnectInfo, DefaultBodyLimit, Request, State};
use axum::http::StatusCode;
use axum::middleware::{self, Next};
use axum::response::Response;
use axum::routing::{get, post};
use axum::serve::IncomingStream;
use axum::{Json, Router};
use kyrios_core::local_access::{self, Rights};
use kyrios_local::Peer;
use libsql::Connection;
use serde_json::json;

use crate::error::{ApiError, ApiResult};
use crate::server::{GitHub, User, Via, WebState};

/// JSON de `--from-file` com folga (o importador da janela aceita 5 MB).
const MAX_BODY: usize = 8 * 1024 * 1024;
const RETRY: Duration = Duration::from_secs(5);

struct Channel(kyrios_local::Listener);

impl axum::serve::Listener for Channel {
    type Io = kyrios_local::Stream;
    type Addr = Peer;

    async fn accept(&mut self) -> (Self::Io, Peer) {
        loop {
            match self.0.accept().await {
                Ok(c) => return c,
                Err(e) => {
                    tracing::warn!(target: "kyrios_local", "canal local: {e}");
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
            }
        }
    }

    fn local_addr(&self) -> std::io::Result<Peer> {
        Err(std::io::ErrorKind::Unsupported.into())
    }
}

#[derive(Clone)]
struct Caller(Peer);

impl Connected<IncomingStream<'_, Channel>> for Caller {
    fn connect_info(s: IncomingStream<'_, Channel>) -> Self {
        Self(s.remote_addr().clone())
    }
}

async fn rights_of(conn: &Connection, p: &Peer) -> ApiResult<Rights> {
    let list = local_access::load(conn).await?;
    Ok(local_access::rights(p.admin, &p.sid, &local_access::folder_accounts(), &list))
}

/// Quem está do outro lado, para as rotas da janela. Conta que ninguém
/// liberou para aqui: nem o estado do agendador ela vê.
async fn identify(State(st): State<WebState>, ConnectInfo(Caller(peer)): ConnectInfo<Caller>, mut req: Request, next: Next) -> ApiResult<Response> {
    let rights = rights_of(st.conn(), &peer).await?;
    let user = User {
        actor: st.accounts().get(&peer.sid).cloned(),
        name: peer.name,
        full: rights.is_full(),
        scopes: rights.scopes,
        sid: peer.sid,
        ip: None,
        via: Via::Window,
    };
    if user.scopes.is_empty() {
        user.audit("web.forbidden", serde_json::Value::Null, "denied");
        return Err(ApiError::local(StatusCode::FORBIDDEN, "notAllowed"));
    }
    req.extensions_mut().insert(user);
    Ok(next.run(req).await)
}

async fn cli(State(st): State<WebState>, ConnectInfo(Caller(peer)): ConnectInfo<Caller>, Json(req): Json<kyrios_cli::remote::Request>) -> ApiResult<Response> {
    let conn = st.conn().clone();
    let ctx = kyrios_cli::Ctx {
        rights: rights_of(&conn, &peer).await?,
        conn,
        log_dir: kyrios_core::logs::log_dir(),
        user: peer.name,
        lang: req.lang,
        // Aqui quem executa é o SYSTEM: só o nssm que nenhuma conta comum
        // pode ter plantado.
        nssm: kyrios_core::nssm::find_trusted().ok(),
        poll: Duration::from_secs(1),
        remote: None,
    };
    let out = kyrios_cli::remote::serve(req, ctx);
    let frames = futures_util::stream::unfold(out, |mut o| async move { o.next().await.map(|l| (Ok::<_, Infallible>(l), o)) });
    Ok(Response::new(Body::from_stream(frames)))
}

fn router(st: WebState) -> Router {
    let screens = crate::api::routes().merge(crate::window::routes()).layer(middleware::from_fn_with_state(st.clone(), identify));
    Router::new()
        .merge(screens)
        .route("/local/ping", get(|| async { Json(json!({ "ok": true })) }))
        .route(kyrios_cli::remote::PATH, post(cli))
        .layer(DefaultBodyLimit::max(MAX_BODY))
        .with_state(st)
}

/// Atende até `stop`. Nome ocupado (o serviço antigo ainda saindo, um
/// `console` aberto) tenta de novo: o agendador não depende do canal.
pub async fn serve(conn: Connection, endpoint: String, stop: impl std::future::Future<Output = ()>) {
    let run = async {
        let st = loop {
            match WebState::new(conn.clone(), Box::new(GitHub)).await {
                Ok(st) => break st,
                Err(e) => tracing::error!(target: "kyrios_local", "canal local: {e}"),
            }
            tokio::time::sleep(RETRY).await;
        };
        let mut warned = false;
        loop {
            match kyrios_local::Listener::bind(&endpoint) {
                Ok(l) => {
                    tracing::info!(target: "kyrios_local", %endpoint, "canal local atendendo");
                    let app = router(st.clone()).into_make_service_with_connect_info::<Caller>();
                    let _ = axum::serve(Channel(l), app).await;
                    return;
                }
                Err(e) if !warned => {
                    warned = true;
                    tracing::error!(target: "kyrios_local", %endpoint, "canal local não abriu, tentando de novo: {e}");
                }
                Err(_) => {}
            }
            tokio::time::sleep(RETRY).await;
        }
    };
    tokio::select! {
        _ = run => {}
        _ = stop => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::extract::connect_info::MockConnectInfo;
    use http_body_util::BodyExt;
    use kyrios_core::db::{Db, DbConfig};
    use kyrios_core::local_access::Grant;
    use serde_json::Value;
    use tower::ServiceExt;

    struct Srv {
        db: Db,
        st: WebState,
    }

    async fn srv(scopes: &[&str]) -> Srv {
        let db = Db::open(&DbConfig::Memory).await.unwrap();
        local_access::grant(db.conn(), Grant { sid: "S-ana".into(), name: "ana".into(), scopes: scopes.iter().map(|s| s.to_string()).collect() }).await.unwrap();
        let st = WebState::new(db.conn().clone(), Box::new(GitHub)).await.unwrap();
        Srv { db, st }
    }

    impl Srv {
        async fn call(&self, who: &str, admin: bool, method: &str, path: &str, body: Value) -> (u16, Value) {
            let app = router(self.st.clone()).layer(MockConnectInfo(Caller(Peer { sid: format!("S-{who}"), name: format!(r"LOJA\{who}"), admin })));
            let req = Request::builder().method(method).uri(path).header("content-type", "application/json").body(Body::from(body.to_string())).unwrap();
            let res = app.oneshot(req).await.unwrap();
            let status = res.status().as_u16();
            let bytes = res.into_body().collect().await.unwrap().to_bytes();
            (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
        }
    }

    fn task(name: &str) -> Value {
        json!({ "name": name, "scriptPath": "/s/x.ps1", "cronExpression": "0 3 * * *" })
    }

    /// As telas usam as rotas do painel, sem cookie nem CSRF, com a conta do
    /// Windows e os escopos dela.
    #[tokio::test]
    async fn janela_usa_as_rotas_do_painel_com_a_conta_do_windows() {
        let s = srv(&["tasks:view", "tasks:write"]).await;
        assert_eq!(s.call("ana", false, "POST", "/api/tasks", task("A")).await.0, 200);
        let (st, list) = s.call("ana", false, "GET", "/api/tasks", Value::Null).await;
        assert_eq!((st, list[0]["name"].as_str()), (200, Some("A")));
        let id = list[0]["id"].as_str().unwrap().to_string();
        let (st, e) = s.call("ana", false, "DELETE", &format!("/api/tasks/{id}"), Value::Null).await;
        assert_eq!((st, e["code"].as_str()), (403, Some("service.forbidden")));
        let (st, me) = s.call("ana", false, "GET", "/local/me", Value::Null).await;
        assert_eq!((st, &me["name"], &me["full"]), (200, &json!(r"LOJA\ana"), &json!(false)));

        for path in ["/api/tasks", "/local/me", "/api/scheduler", "/local/busy"] {
            let (st, e) = s.call("bia", false, "GET", path, Value::Null).await;
            assert_eq!((st, e["code"].as_str()), (403, Some("service.notAllowed")), "{path}");
        }
        assert_eq!(s.call("bia", false, "GET", "/local/ping", Value::Null).await.0, 200);
    }

    /// O que muda o que o SYSTEM executa, ou quem entra no painel, não sai com
    /// escopos: nem com todos os de backup.
    #[tokio::test]
    async fn so_acesso_total_mexe_em_ferramentas_e_no_acesso_web() {
        let s = srv(&["backups", "network", "scripts:view"]).await;
        for (m, p, b) in [
            ("PUT", "/local/tool-config", json!({ "mysqldump": "/x/mysqldump" })),
            ("GET", "/local/web-access", Value::Null),
            ("PUT", "/local/web-access", json!({ "enabled": true, "port": 7600, "bindAll": true })),
            ("POST", "/local/web-access/users", json!({ "login": "mallory" })),
            ("POST", "/local/scripts", json!({ "name": "x", "scriptType": "bat", "content": "echo" })),
            ("POST", "/local/transfer/tasks/import", json!({ "text": "{}" })),
            ("POST", "/local/logs/export", json!({ "kind": "audit", "format": "csv" })),
        ] {
            let (st, e) = s.call("ana", false, m, p, b).await;
            assert_eq!((st, e["code"].as_str()), (403, Some("service.forbidden")), "{m} {p}");
        }
        assert_eq!(s.call("ana", false, "GET", "/local/tool-config", Value::Null).await.0, 200);
        let (st, v) = s.call("root", true, "POST", "/local/web-access/users", json!({ "login": "carol" })).await;
        assert_eq!((st, v["access"]["users"][0]["login"].as_str()), (200, Some("carol")));
        let (st, v) = s.call("root", true, "PUT", "/local/web-access/users/carol", json!({ "scopes": ["tasks:view"] })).await;
        assert_eq!((st, &v["access"]["users"][0]["scopes"]), (200, &json!(["tasks:view"])));
        assert_eq!(s.call("root", true, "DELETE", "/local/web-access/users/carol", Value::Null).await.0, 200);
    }

    /// O serviço lê qualquer arquivo; por aqui só saem os da pasta de scripts.
    #[tokio::test]
    async fn script_de_fora_da_pasta_nao_e_lido_pelo_servico() {
        let s = srv(&["scripts:view"]).await;
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("segredo.bat");
        std::fs::write(&f, "set SENHA=1").unwrap();
        let (st, e) = s.call("root", true, "POST", "/local/scripts/read", json!({ "path": f })).await;
        assert_eq!((st, e["message"].as_str()), (400, Some("script.elsewhere")));
    }

    #[tokio::test]
    async fn exporta_e_importa_pelo_conteudo() {
        let s = srv(&["tasks"]).await;
        s.call("ana", false, "POST", "/api/tasks", task("Lá")).await;
        let (st, v) = s.call("ana", false, "POST", "/local/transfer/tasks/export", json!({})).await;
        assert_eq!((st, &v["count"]), (200, &json!(1)));
        let (st, v) = s.call("ana", false, "POST", "/local/transfer/tasks/import", json!({ "text": v["text"] })).await;
        assert_eq!((st, v["imported"].as_array().unwrap().len()), (200, 1), "{v}");
        assert_eq!(kyrios_core::repo::TaskRepo(s.db.conn()).list().await.unwrap().len(), 2);
    }

    /// Só quem pode tudo troca o servidor mantendo a senha guardada.
    #[tokio::test]
    async fn senha_guardada_segue_a_regra_do_acesso_total() {
        let s = srv(&["backups"]).await;
        let mut p = json!({ "name": "B", "engine": "mysql", "host": "db.lan", "user": "u", "password": "x", "databases": ["a"], "backupPath": std::env::temp_dir(), "cronExpression": "0 3 * * *" });
        let (_, b) = s.call("root", true, "POST", "/api/backups", p.clone()).await;
        p["host"] = json!("outro.lan");
        p.as_object_mut().unwrap().remove("password");
        let path = format!("/api/backups/{}", b["id"].as_str().unwrap());
        assert_eq!(s.call("ana", false, "PUT", &path, p.clone()).await.1["code"], "web.passwordRequired");
        assert_eq!(s.call("root", true, "PUT", &path, p).await.0, 200);
    }

    /// Autorizar um dispositivo continua exigindo o login do GitHub.
    #[tokio::test]
    async fn conta_do_windows_nao_vale_como_conta_github() {
        let s = srv(&["network"]).await;
        assert_eq!(s.call("ana", false, "GET", "/api/network/identity", Value::Null).await, (200, Value::Null));
        let (st, e) = s.call("ana", false, "POST", "/api/network/devices/X/authorize", json!({ "name": "pc" })).await;
        assert_eq!((st, e["message"].as_str()), (400, Some("network.loginRequired")));
    }
}
