use std::path::Path;
use std::sync::Arc;

use suppaftp::tokio::{AsyncRustlsConnector, AsyncRustlsFtpStream};
use suppaftp::types::FileType;

use super::{remote_dir, remote_join, Learned, UploadTarget};

pub(crate) type Ftp = AsyncRustlsFtpStream;

fn e(err: impl std::fmt::Display) -> String {
    err.to_string()
}

pub(crate) async fn connect(t: &UploadTarget, password: &str) -> Result<Ftp, String> {
    let addr = format!("{}:{}", t.host.trim(), t.port());
    let mut ftp = Ftp::connect(addr.as_str()).await.map_err(e)?;
    if t.tls {
        let mut roots = tokio_rustls::rustls::RootCertStore::empty();
        // Certificados da máquina (Windows: repositório do sistema), para
        // aceitar a CA interna da empresa sem flag de "ignorar certificado".
        for c in rustls_native_certs::load_native_certs().certs {
            let _ = roots.add(c);
        }
        let cfg = tokio_rustls::rustls::ClientConfig::builder().with_root_certificates(roots).with_no_client_auth();
        let connector = AsyncRustlsConnector::from(tokio_rustls::TlsConnector::from(Arc::new(cfg)));
        ftp = ftp.into_secure(connector, t.host.trim()).await.map_err(e)?;
    }
    ftp.login(t.user.as_str(), password).await.map_err(e)?;
    // O padrão do suppaftp é ASCII, que troca LF por CRLF: um .zip chegaria
    // corrompido do outro lado.
    ftp.transfer_type(FileType::Binary).await.map_err(e)?;
    Ok(ftp)
}

/// Entra na pasta remota criando o que faltar (equivalente a `mkdir -p`).
pub(crate) async fn enter_dir(ftp: &mut Ftp, dir: &str) -> Result<(), String> {
    if dir.is_empty() {
        return Ok(());
    }
    ftp.cwd("/").await.map_err(e)?;
    for part in dir.split('/').filter(|p| !p.is_empty()) {
        if ftp.cwd(part).await.is_err() {
            ftp.mkdir(part).await.map_err(|err| format!("mkdir {part}: {err}"))?;
            ftp.cwd(part).await.map_err(e)?;
        }
    }
    Ok(())
}

pub async fn upload(t: &UploadTarget, password: &str, file: &Path, name: &str) -> Result<(String, Learned), String> {
    let mut ftp = connect(t, password).await?;
    let dir = remote_dir(&t.path);
    enter_dir(&mut ftp, &dir).await?;
    let part = format!("{name}.part");
    let mut src = tokio::fs::File::open(file).await.map_err(e)?;
    let sent = ftp.put_file(&part, &mut src).await.map_err(e)?;
    let local = tokio::fs::metadata(file).await.map_err(e)?.len();
    let remote = ftp.size(&part).await.map(|s| s as u64).unwrap_or(sent);
    if remote != local {
        let _ = ftp.rm(&part).await;
        return Err(format!("size mismatch: local {local}, remote {remote}"));
    }
    if ftp.rename(part.as_str(), name).await.is_err() {
        // Alguns servidores não sobrescrevem no RNTO.
        let _ = ftp.rm(name).await;
        ftp.rename(part.as_str(), name).await.map_err(e)?;
    }
    let _ = ftp.quit().await;
    Ok((remote_join(&dir, name), Learned::default()))
}

pub async fn test(t: &UploadTarget, password: &str) -> Result<(String, Learned), String> {
    let mut ftp = connect(t, password).await?;
    enter_dir(&mut ftp, &remote_dir(&t.path)).await?;
    let pwd = ftp.pwd().await.map_err(e)?;
    let _ = ftp.quit().await;
    Ok((pwd, Learned::default()))
}
