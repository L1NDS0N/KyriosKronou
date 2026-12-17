//! Quem hospeda o painel e quando.
//!
//! O painel segue o lease do agendador: hospeda quem executa as tarefas.
//! Com o serviço instalado é o serviço (fica de pé com ninguém logado); sem
//! ele, a janela — como no Electron, onde o painel funcionava sem serviço.
//! Nunca os dois: só um é dono do lease, então só um abre a porta.
//!
//! A configuração (`web_access`) é relida a cada poucos segundos: ligar,
//! desligar, trocar porta ou `bindAll` na tela da janela vale sem reiniciar o
//! serviço. O estado (escutando onde, erro, sessões) vai para `web_status`,
//! que é como a janela enxerga um painel hospedado por outro processo.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use kyrios_core::lease::{Lease, Role};
use kyrios_core::Result;
use libsql::{params, Connection};
use serde::{Deserialize, Serialize};

use crate::access;
use crate::server::{bind_addr, router, GitHub, WebState};
use crate::session::SessionInfo;

const STATUS_KEY: &str = "web_status";
pub const CHECK_EVERY: Duration = Duration::from_secs(3);
/// Mais velho que isto, o processo que hospedava sumiu.
pub const STALE_MS: i64 = 15_000;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct HostStatus {
    pub pid: u32,
    /// `service` ou `gui`.
    pub role: String,
    /// Endereço em que escuta; `None` = desligado ou falhou.
    pub listening: Option<String>,
    /// Código i18n (`web.portInUse`, `web.bindFailed`).
    pub error: Option<String>,
    pub updated_at: i64,
    pub sessions: Vec<SessionInfo>,
}

impl HostStatus {
    pub fn is_fresh(&self, now_ms: i64) -> bool {
        now_ms - self.updated_at <= STALE_MS
    }
}

pub async fn read_status(conn: &Connection) -> Result<Option<HostStatus>> {
    let mut rows = conn.query("SELECT value FROM app_meta WHERE key = ?1", params![STATUS_KEY]).await?;
    Ok(match rows.next().await? {
        Some(r) => serde_json::from_str(&r.get::<String>(0)?).ok(),
        None => None,
    })
}

async fn write_status(conn: &Connection, s: &HostStatus) -> Result<()> {
    conn.execute("INSERT INTO app_meta (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value", params![STATUS_KEY, serde_json::to_string(s)?])
        .await?;
    Ok(())
}

/// `<pasta do executável>\web`, onde o instalador põe o build web. Ao lado do
/// `.exe` em Program Files: só administrador grava ali.
pub fn default_static_dir() -> Option<PathBuf> {
    let dir = std::env::current_exe().ok()?.parent()?.join("web");
    dir.join("index.html").is_file().then_some(dir)
}

struct Running {
    addr: SocketAddr,
    stop: tokio::sync::oneshot::Sender<()>,
    task: tokio::task::JoinHandle<()>,
    state: WebState,
}

impl Running {
    async fn shutdown(self) {
        let _ = self.stop.send(());
        // Uma execução longa pedida pelo painel não segura a parada: a
        // execução em si roda destacada e termina sozinha.
        let mut task = self.task;
        if tokio::time::timeout(Duration::from_secs(5), &mut task).await.is_err() {
            task.abort();
        }
    }
}

fn bind_error(e: &std::io::Error) -> &'static str {
    if e.kind() == std::io::ErrorKind::AddrInUse { "web.portInUse" } else { "web.bindFailed" }
}

/// Laço de hospedagem até `stop`. Erro de banco num ciclo só vai para o log.
pub async fn host(conn: Connection, role: Role, static_dir: Option<PathBuf>, stop: impl std::future::Future<Output = ()>) {
    tokio::pin!(stop);
    let mut running: Option<Running> = None;
    let mut last_error: Option<String> = None;
    loop {
        let lease = Lease::new(&conn, role);
        let owns = matches!(lease.owner().await, Ok(Some(ref o)) if o.pid == lease.pid);
        let acc = access::load(&conn).await.unwrap_or_default();
        let want = (owns && acc.enabled).then(|| bind_addr(&acc));

        let dead = running.as_ref().is_some_and(|r| r.task.is_finished());
        if dead || running.as_ref().map(|r| r.addr) != want {
            if let Some(r) = running.take() {
                r.shutdown().await;
                tracing::info!(target: "kyrios_web", "painel web parado");
            }
            if let Some(addr) = want {
                match start(&conn, addr, static_dir.clone()).await {
                    Ok(r) => {
                        tracing::info!(target: "kyrios_web", %addr, "painel web escutando");
                        last_error = None;
                        running = Some(r);
                    }
                    Err(code) => {
                        if last_error.as_deref() != Some(code) {
                            tracing::error!(target: "kyrios_web", %addr, code, "painel web não abriu a porta");
                        }
                        last_error = Some(code.to_string());
                    }
                }
            } else {
                last_error = None;
            }
        }
        if owns {
            let status = HostStatus {
                pid: lease.pid,
                role: role.as_str().to_string(),
                listening: running.as_ref().map(|r| r.addr.to_string()),
                error: last_error.clone(),
                updated_at: chrono::Utc::now().timestamp_millis(),
                sessions: running.as_ref().map(|r| r.state.sessions().snapshot()).unwrap_or_default(),
            };
            if let Err(e) = write_status(&conn, &status).await {
                tracing::warn!(target: "kyrios_web", "estado do painel não gravado: {e}");
            }
            if let Some(r) = &running {
                r.state.sessions().sweep();
            }
        }
        tokio::select! {
            _ = &mut stop => break,
            _ = tokio::time::sleep(CHECK_EVERY) => {}
        }
    }
    if let Some(r) = running.take() {
        r.shutdown().await;
    }
}

async fn start(conn: &Connection, addr: SocketAddr, static_dir: Option<PathBuf>) -> std::result::Result<Running, &'static str> {
    let listener = tokio::net::TcpListener::bind(addr).await.map_err(|e| bind_error(&e))?;
    let state = WebState::new(conn.clone(), Box::new(GitHub)).await.map_err(|e| {
        tracing::error!(target: "kyrios_web", "estado do painel: {e}");
        "web.bindFailed"
    })?;
    let state = state.with_static(static_dir);
    let (tx, rx) = tokio::sync::oneshot::channel::<()>();
    let app = router(state.clone()).into_make_service_with_connect_info::<SocketAddr>();
    let task = tokio::spawn(async move {
        if let Err(e) = axum::serve(listener, app).with_graceful_shutdown(async move { let _ = rx.await; }).await {
            tracing::error!(target: "kyrios_web", "painel web: {e}");
        }
    });
    Ok(Running { addr, stop: tx, task, state })
}
