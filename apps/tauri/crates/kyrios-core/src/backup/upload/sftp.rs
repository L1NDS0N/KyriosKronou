use std::path::Path;
use std::sync::{Arc, Mutex};

use russh::client;
use russh::keys::{HashAlg, PublicKeyOrCertificate};
use russh_sftp::client::SftpSession;
use tokio::io::AsyncWriteExt;

use super::{remote_dir, remote_join, Learned, UploadTarget};

fn e(err: impl std::fmt::Display) -> String {
    err.to_string()
}

/// Confere a chave do servidor contra a fixada. Sem chave fixada aceita e
/// anota (confiança no primeiro uso): é o que o operador já fazia ao aceitar
/// o servidor no Electron, só que agora uma troca posterior é detectada.
pub struct Checker {
    pinned: Option<String>,
    seen: Arc<Mutex<Option<String>>>,
}

impl client::Handler for Checker {
    type Error = russh::Error;

    async fn check_server_key(&mut self, key: &PublicKeyOrCertificate) -> Result<bool, Self::Error> {
        let PublicKeyOrCertificate::PublicKey { key, .. } = key else {
            return Ok(false);
        };
        let fp = key.fingerprint(HashAlg::Sha256).to_string();
        *self.seen.lock().unwrap() = Some(fp.clone());
        Ok(self.pinned.as_deref().is_none_or(|p| p == fp))
    }
}

pub(crate) async fn connect(t: &UploadTarget, password: &str) -> Result<(SftpSession, client::Handle<Checker>, Learned), String> {
    let seen = Arc::new(Mutex::new(None));
    let checker = Checker { pinned: t.host_key.clone().filter(|k| !k.is_empty()), seen: seen.clone() };
    let cfg = Arc::new(client::Config { inactivity_timeout: Some(std::time::Duration::from_secs(120)), ..Default::default() });
    let conn = client::connect(cfg, (t.host.trim(), t.port()), checker).await;
    let fp = seen.lock().unwrap().clone();
    let mut session = match conn {
        Ok(s) => s,
        Err(err) => {
            if let (Some(pinned), Some(got)) = (t.host_key.as_deref(), fp.as_deref()) {
                if pinned != got {
                    return Err(format!("upload.hostKeyChanged|{pinned}|{got}"));
                }
            }
            return Err(e(err));
        }
    };
    let auth = session.authenticate_password(t.user.as_str(), password).await.map_err(e)?;
    if !auth.success() {
        return Err("upload.authFailed".into());
    }
    let channel = session.channel_open_session().await.map_err(e)?;
    channel.request_subsystem(true, "sftp").await.map_err(e)?;
    let sftp = SftpSession::new(channel.into_stream()).await.map_err(e)?;
    let learned = Learned { host_key: if t.host_key.as_deref().is_none_or(str::is_empty) { fp } else { None } };
    Ok((sftp, session, learned))
}

pub(crate) async fn ensure_dir(sftp: &SftpSession, dir: &str) -> Result<(), String> {
    let mut cur = String::new();
    for part in dir.split('/').filter(|p| !p.is_empty()) {
        cur = format!("{cur}/{part}");
        if !sftp.try_exists(cur.as_str()).await.unwrap_or(false) {
            sftp.create_dir(cur.as_str()).await.map_err(|err| format!("mkdir {cur}: {err}"))?;
        }
    }
    Ok(())
}

pub async fn upload(t: &UploadTarget, password: &str, file: &Path, name: &str) -> Result<(String, Learned), String> {
    let (sftp, session, learned) = connect(t, password).await?;
    let dir = remote_dir(&t.path);
    ensure_dir(&sftp, &dir).await?;
    let fin = remote_join(&dir, name);
    let part = format!("{fin}.part");
    let mut dst = sftp.create(part.as_str()).await.map_err(e)?;
    let mut src = tokio::fs::File::open(file).await.map_err(e)?;
    tokio::io::copy(&mut src, &mut dst).await.map_err(e)?;
    dst.shutdown().await.map_err(e)?;
    let local = tokio::fs::metadata(file).await.map_err(e)?.len();
    let remote = sftp.metadata(part.as_str()).await.map_err(e)?.size.unwrap_or(0);
    if remote != local {
        let _ = sftp.remove_file(part.as_str()).await;
        return Err(format!("size mismatch: local {local}, remote {remote}"));
    }
    // SFTP v3 não sobrescreve no rename.
    let _ = sftp.remove_file(fin.as_str()).await;
    sftp.rename(part.as_str(), fin.as_str()).await.map_err(e)?;
    let _ = sftp.close().await;
    let _ = session.disconnect(russh::Disconnect::ByApplication, "", "").await;
    Ok((fin, learned))
}

pub async fn test(t: &UploadTarget, password: &str) -> Result<(String, Learned), String> {
    let (sftp, session, learned) = connect(t, password).await?;
    let dir = remote_dir(&t.path);
    ensure_dir(&sftp, &dir).await?;
    let real = sftp.canonicalize(if dir.is_empty() { "." } else { dir.as_str() }).await.map_err(e)?;
    let _ = session.disconnect(russh::Disconnect::ByApplication, "", "").await;
    Ok((real, learned))
}
