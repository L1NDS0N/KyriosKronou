//! Socket Unix: desenvolvimento e testes. A identidade é o uid do processo.

use std::os::unix::fs::{MetadataExt, PermissionsExt};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::mpsc;

use crate::{Peer, BACKLOG, HELLO, HELLO_TIMEOUT};

pub type Stream = UnixStream;

pub struct Listener {
    ready: mpsc::Receiver<(Stream, Peer)>,
    task: tokio::task::JoinHandle<()>,
    path: String,
}

/// Conta pelo nome digitado por quem administra. Aqui, só `uid:N`.
pub fn lookup(name: &str) -> Option<(String, String)> {
    let uid: u32 = name.strip_prefix("uid:")?.parse().ok()?;
    Some((format!("uid:{uid}"), format!("uid:{uid}")))
}

fn my_uid(path: &str) -> std::io::Result<u32> {
    // Dono do arquivo que este processo acabou de criar = uid deste processo.
    Ok(std::fs::metadata(path)?.uid())
}

impl Listener {
    pub fn bind(endpoint: &str) -> std::io::Result<Self> {
        // Socket de uma execução anterior não some sozinho; um VIVO responde.
        if std::os::unix::net::UnixStream::connect(endpoint).is_ok() {
            return Err(std::io::ErrorKind::AddrInUse.into());
        }
        let _ = std::fs::remove_file(endpoint);
        let inner = UnixListener::bind(endpoint)?;
        std::fs::set_permissions(endpoint, std::fs::Permissions::from_mode(0o666))?;
        let me = my_uid(endpoint)?;
        let (tx, ready) = mpsc::channel(BACKLOG);
        let task = tokio::spawn(async move {
            while let Ok((s, _)) = inner.accept().await {
                let tx = tx.clone();
                tokio::spawn(async move {
                    if let Some(c) = greet(s, me).await {
                        let _ = tx.send(c).await;
                    }
                });
            }
        });
        Ok(Self { ready, task, path: endpoint.into() })
    }

    pub async fn accept(&mut self) -> std::io::Result<(Stream, Peer)> {
        self.ready.recv().await.ok_or_else(|| std::io::ErrorKind::BrokenPipe.into())
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.task.abort();
        let _ = std::fs::remove_file(&self.path);
    }
}

async fn greet(mut s: UnixStream, me: u32) -> Option<(Stream, Peer)> {
    let mut hello = [0u8; HELLO.len()];
    tokio::time::timeout(HELLO_TIMEOUT, s.read_exact(&mut hello)).await.ok()?.ok()?;
    if &hello != HELLO {
        return None;
    }
    let uid = s.peer_cred().ok()?.uid();
    Some((s, Peer { sid: format!("uid:{uid}"), name: format!("uid:{uid}"), admin: uid == 0 || uid == me }))
}

pub(crate) async fn connect(endpoint: &str) -> std::io::Result<Stream> {
    let mut s = UnixStream::connect(endpoint).await?;
    let owner = std::fs::metadata(endpoint)?.uid();
    let me = s.local_addr().ok().and(std::fs::metadata("/proc/self").ok()).map(|m| m.uid());
    if owner != 0 && Some(owner) != me {
        return Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, format!("{endpoint}: owner uid {owner}")));
    }
    s.write_all(HELLO).await?;
    Ok(s)
}
