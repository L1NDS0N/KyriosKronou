//! Hospedagem: só o dono do lease abre a porta, e ligar/desligar na
//! configuração vale sem reiniciar o processo.

use std::time::Duration;

use kyrios_core::db::{Db, DbConfig};
use kyrios_core::lease::{Lease, Role};
use kyrios_web::access::{self, WebAccess};
use kyrios_web::host::{self, read_status};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

async fn wait_status(db: &Db, want_listening: bool) -> host::HostStatus {
    for _ in 0..40 {
        if let Some(s) = read_status(db.conn()).await.unwrap() {
            if s.listening.is_some() == want_listening {
                return s;
            }
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    panic!("painel não chegou a listening={want_listening}");
}

async fn health(port: u16) -> String {
    let mut s = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    s.write_all(b"GET /api/health HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n").await.unwrap();
    let mut out = String::new();
    s.read_to_string(&mut out).await.unwrap();
    out
}

#[tokio::test(flavor = "multi_thread")]
async fn segue_o_lease_e_a_configuracao() {
    let db = Db::open(&DbConfig::Memory).await.unwrap();
    let port = free_port();
    access::save(db.conn(), &WebAccess { enabled: true, port, ..Default::default() }).await.unwrap();
    let (tx, rx) = tokio::sync::oneshot::channel::<()>();
    let h = tokio::spawn(host::host(db.conn().clone(), Role::Service, None, async move {
        let _ = rx.await;
    }));

    // Sem o lease, nada de porta nem de estado.
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(read_status(db.conn()).await.unwrap().is_none());
    assert!(tokio::net::TcpStream::connect(("127.0.0.1", port)).await.is_err());

    assert!(Lease::new(db.conn(), Role::Service).refresh().await.unwrap());
    let s = wait_status(&db, true).await;
    assert_eq!(s.listening.as_deref(), Some(format!("127.0.0.1:{port}").as_str()), "loopback por padrão");
    assert_eq!(s.role, "service");
    let res = health(port).await;
    assert!(res.starts_with("HTTP/1.1 200") && res.to_ascii_lowercase().contains("content-security-policy"), "{res}");

    // Desligar na configuração fecha a porta.
    let mut acc = access::load(db.conn()).await.unwrap();
    acc.enabled = false;
    access::save(db.conn(), &acc).await.unwrap();
    wait_status(&db, false).await;
    assert!(tokio::net::TcpStream::connect(("127.0.0.1", port)).await.is_err());

    // Porta ocupada vira erro legível, sem derrubar o laço.
    let busy = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    acc.enabled = true;
    acc.port = busy.local_addr().unwrap().port();
    access::save(db.conn(), &acc).await.unwrap();
    let mut err = None;
    for _ in 0..40 {
        err = read_status(db.conn()).await.unwrap().and_then(|s| s.error);
        if err.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    assert_eq!(err.as_deref(), Some("web.portInUse"));

    tx.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(10), h).await.unwrap().unwrap();
}
