//! O serviço atendendo quem está na mesma máquina, pelo canal local.
//!
//! Sem porta de rede, sem cookie e sem CSRF: quem está do outro lado é a conta
//! que o Windows informa a cada conexão (`kyrios_local`), e o que ela pode vem
//! de `kyrios_core::local_access`, relido a cada pedido. Hoje atende a CLI; a
//! janela ainda abre o banco (issue #14).

use std::convert::Infallible;
use std::time::Duration;

use axum::body::Body;
use axum::extract::connect_info::Connected;
use axum::extract::{ConnectInfo, DefaultBodyLimit, State};
use axum::response::Response;
use axum::routing::{get, post};
use axum::serve::IncomingStream;
use axum::{Json, Router};
use kyrios_core::local_access::{self, Rights};
use kyrios_local::Peer;
use libsql::Connection;
use serde_json::json;

use crate::error::ApiResult;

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

async fn cli(State(conn): State<Connection>, ConnectInfo(Caller(peer)): ConnectInfo<Caller>, Json(req): Json<kyrios_cli::remote::Request>) -> ApiResult<Response> {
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

fn router(conn: Connection) -> Router {
    Router::new()
        .route("/local/ping", get(|| async { Json(json!({ "ok": true })) }))
        .route(kyrios_cli::remote::PATH, post(cli))
        .layer(DefaultBodyLimit::max(MAX_BODY))
        .with_state(conn)
}

/// Atende até `stop`. Nome ocupado (o serviço antigo ainda saindo, um
/// `console` aberto) tenta de novo: o agendador não depende do canal.
pub async fn serve(conn: Connection, endpoint: String, stop: impl std::future::Future<Output = ()>) {
    let run = async {
        let mut warned = false;
        loop {
            match kyrios_local::Listener::bind(&endpoint) {
                Ok(l) => {
                    tracing::info!(target: "kyrios_local", %endpoint, "canal local atendendo");
                    let app = router(conn.clone()).into_make_service_with_connect_info::<Caller>();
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
