//! Destinos do sincronismo: pasta local, pasta de rede, FTP(S) e SFTP.
//!
//! Uma conexão por execução. O Electron abria uma conexão FTP/SFTP por
//! arquivo, o que com milhares de arquivos virava milhares de handshakes (e
//! bloqueio de conta por excesso de logins em alguns servidores).

use std::path::{Component, Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::{Duration, Instant, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncWriteExt, ReadBuf};

use crate::backup::upload::{self, ftp, remote_dir, remote_join, sftp, smb, Learned, TargetKind, UploadTarget};
use crate::retention::plan::FileEntry;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EngineKind {
    #[default]
    Local,
    Smb,
    Ftp,
    Sftp,
}

impl EngineKind {
    pub fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "smb" => Self::Smb,
            "ftp" => Self::Ftp,
            "sftp" => Self::Sftp,
            _ => Self::Local,
        }
    }
    pub fn is_fs(self) -> bool {
        matches!(self, Self::Local | Self::Smb)
    }
}

/// Destino como fica salvo (senha cifrada à parte, no perfil).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Destination {
    pub engine: EngineKind,
    pub path: String,
    pub host: String,
    pub port: Option<u16>,
    pub user: String,
    pub tls: bool,
    pub host_key: Option<String>,
}

impl Destination {
    /// Mesmo formato dos destinos de upload do backup, para reaproveitar a
    /// conexão (TLS do FTPS, chave SFTP fixada, autenticação do SMB).
    pub fn as_target(&self) -> UploadTarget {
        let kind = match self.engine {
            EngineKind::Ftp => TargetKind::Ftp,
            EngineKind::Sftp => TargetKind::Sftp,
            _ => TargetKind::Smb,
        };
        UploadTarget {
            id: String::new(), kind, host: self.host.clone(), port: self.port, user: self.user.clone(), password: String::new(), has_password: false,
            path: self.path.clone(), tls: self.tls, host_key: self.host_key.clone(), enabled: true,
        }
    }

    pub fn label(&self) -> String {
        match self.engine {
            EngineKind::Local | EngineKind::Smb => self.path.trim().to_string(),
            _ => self.as_target().label(),
        }
    }
}

/// Relativo do plano → só componentes normais. Um `..` vindo de uma
/// listagem remota maliciosa não pode virar escrita fora da pasta.
pub fn safe_rel(rel: &str) -> Option<&str> {
    let ok = !rel.is_empty() && Path::new(rel).components().all(|c| matches!(c, Component::Normal(_))) && !rel.split('/').any(|p| p == ".." || p.is_empty());
    ok.then_some(rel)
}

fn e(err: impl std::fmt::Display) -> String {
    err.to_string()
}

/// Pasta de destino em disco: absoluta e nunca a raiz de um disco — com
/// espelho ligado, raiz como destino seria apagar o disco inteiro.
pub fn check_fs_root(raw: &str) -> Result<PathBuf, String> {
    let p = PathBuf::from(raw.trim());
    if raw.trim().is_empty() || !(p.is_absolute() || raw.trim().starts_with("\\\\")) {
        return Err("sync.destNotAbsolute".into());
    }
    // Léxico: `C:\dados\..` também é a raiz.
    let l = crate::syncthing::model::lexical(&p);
    if l.parent().is_none() || l.components().filter(|c| matches!(c, Component::Normal(_))).count() == 0 {
        return Err("sync.destIsRoot".into());
    }
    if let Some(root) = smb::share_root(raw) {
        // `\\srv\share` sozinho é a raiz do compartilhamento.
        if root.trim_end_matches('\\').eq_ignore_ascii_case(raw.trim().replace('/', "\\").trim_end_matches('\\')) {
            return Err("sync.destIsRoot".into());
        }
    }
    Ok(p)
}

pub enum Session {
    Fs { root: PathBuf, _conn: Box<dyn Send + Sync> },
    Ftp { ftp: Box<ftp::Ftp>, base: String },
    Sftp { sftp: russh_sftp::client::SftpSession, handle: russh::client::Handle<sftp::Checker>, base: String },
}

const TIMEOUT: Duration = Duration::from_secs(60);

/// Origem do envio que marca quando foi lida pela última vez.
struct Watched<R> {
    inner: R,
    seen: Arc<Mutex<Instant>>,
}

impl<R: AsyncRead + Unpin> AsyncRead for Watched<R> {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<std::io::Result<()>> {
        *self.seen.lock().unwrap() = Instant::now();
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

/// Limite de um envio: tempo PARADO, não tempo total. Um arquivo grande leva
/// o que precisar; conexão morta (sem ler a origem por `stall`) desiste.
async fn sending<T, F>(local: &Path, stall: Duration, send: impl FnOnce(Watched<tokio::fs::File>) -> F) -> Result<T, String>
where
    F: std::future::Future<Output = Result<T, String>>,
{
    let seen = Arc::new(Mutex::new(Instant::now()));
    let src = Watched { inner: tokio::fs::File::open(local).await.map_err(e)?, seen: seen.clone() };
    let work = send(src);
    tokio::pin!(work);
    loop {
        let left = stall.saturating_sub(seen.lock().unwrap().elapsed());
        if left.is_zero() {
            return Err(format!("timeout after {}s", stall.as_secs()));
        }
        if let Ok(r) = tokio::time::timeout(left, &mut work).await {
            return r;
        }
    }
}

async fn timed<T>(what: impl std::future::Future<Output = Result<T, String>>) -> Result<T, String> {
    tokio::time::timeout(TIMEOUT, what).await.map_err(|_| format!("timeout after {}s", TIMEOUT.as_secs()))?
}

impl Session {
    pub async fn open(d: &Destination, password: &str) -> Result<(Session, Learned), String> {
        let t = d.as_target();
        match d.engine {
            EngineKind::Local | EngineKind::Smb => {
                let root = check_fs_root(&d.path)?;
                let (t, pw, r2) = (t.clone(), password.to_string(), root.clone());
                let conn: Box<dyn Send + Sync> = tokio::task::spawn_blocking(move || -> Result<Box<dyn Send + Sync>, String> {
                    let c: Box<dyn Send + Sync> = if smb::share_root(&t.path).is_some() { Box::new(std::sync::Mutex::new(smb::connect(&t, &pw)?)) } else { Box::new(()) };
                    std::fs::create_dir_all(&r2).map_err(|err| format!("{}: {err}", r2.display()))?;
                    Ok(c)
                })
                .await
                .map_err(e)??;
                Ok((Session::Fs { root, _conn: conn }, Learned::default()))
            }
            EngineKind::Ftp => timed(async {
                let mut f = ftp::connect(&t, password).await?;
                let dir = remote_dir(&t.path);
                ftp::enter_dir(&mut f, &dir).await?;
                let base = f.pwd().await.map_err(e)?;
                Ok((Session::Ftp { ftp: Box::new(f), base: base.trim_end_matches('/').to_string() }, Learned::default()))
            })
            .await,
            EngineKind::Sftp => timed(async {
                let (s, handle, learned) = sftp::connect(&t, password).await?;
                let dir = remote_dir(&t.path);
                sftp::ensure_dir(&s, &dir).await?;
                let base = s.canonicalize(if dir.is_empty() { "." } else { dir.as_str() }).await.map_err(e)?;
                Ok((Session::Sftp { sftp: s, handle, base: base.trim_end_matches('/').to_string() }, learned))
            })
            .await,
        }
    }

    /// Descrição curta para o "testar destino".
    pub fn describe(&self) -> String {
        match self {
            Session::Fs { root, .. } => root.display().to_string(),
            Session::Ftp { base, .. } | Session::Sftp { base, .. } => if base.is_empty() { "/".into() } else { base.clone() },
        }
    }

    pub async fn list(&mut self) -> Result<Vec<FileEntry>, String> {
        match self {
            Session::Fs { root, .. } => {
                let r = root.clone();
                tokio::task::spawn_blocking(move || if r.exists() { crate::retention::fs::scan(&r).map_err(e) } else { Ok(vec![]) }).await.map_err(e)?
            }
            Session::Ftp { ftp, base } => {
                let mut out = vec![];
                let mut stack = vec![String::new()];
                while let Some(rel) = stack.pop() {
                    let dir = if rel.is_empty() { base.clone() } else { format!("{base}/{rel}") };
                    let dir = if dir.is_empty() { "/".to_string() } else { dir };
                    // MLSD traz data confiável; servidor antigo sem MLSD cai no LIST.
                    let (lines, mlsd) = match timed(async { ftp.mlsd(Some(&dir)).await.map_err(e) }).await {
                        Ok(l) => (l, true),
                        Err(_) => (timed(async { ftp.list(Some(&dir)).await.map_err(e) }).await?, false),
                    };
                    for line in lines {
                        let parsed = if mlsd { suppaftp::list::ListParser::parse_mlsd(&line) } else { line.parse::<suppaftp::list::File>() };
                        let Ok(file) = parsed else { continue };
                        let name = file.name();
                        if name == "." || name == ".." || name.contains('/') {
                            continue;
                        }
                        let child = if rel.is_empty() { name.to_string() } else { format!("{rel}/{name}") };
                        if file.is_directory() {
                            stack.push(child);
                        } else if file.is_file() {
                            let mtime_ms = file.modified().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64);
                            out.push(FileEntry { rel: child, size: file.size() as u64, mtime_ms });
                        }
                    }
                }
                out.sort_by(|a, b| a.rel.cmp(&b.rel));
                Ok(out)
            }
            Session::Sftp { sftp, base, .. } => {
                let mut out = vec![];
                let mut stack = vec![String::new()];
                while let Some(rel) = stack.pop() {
                    let dir = if rel.is_empty() { base.clone() } else { format!("{base}/{rel}") };
                    let dir = if dir.is_empty() { "/".to_string() } else { dir };
                    let entries = timed(async { sftp.read_dir(dir.as_str()).await.map_err(e) }).await?;
                    for en in entries {
                        let name = en.file_name().to_string();
                        if name == "." || name == ".." || name.contains('/') {
                            continue;
                        }
                        let child = if rel.is_empty() { name } else { format!("{rel}/{name}") };
                        let md = en.metadata();
                        if md.is_dir() {
                            stack.push(child);
                        } else if md.is_regular() {
                            out.push(FileEntry { rel: child, size: md.size.unwrap_or(0), mtime_ms: md.mtime.map_or(0, |m| m as i64 * 1000) });
                        }
                    }
                }
                out.sort_by(|a, b| a.rel.cmp(&b.rel));
                Ok(out)
            }
        }
    }

    /// Copia via `.part` + renomear: quem lê o destino nunca vê arquivo pela
    /// metade. Mantém a data da origem (quando o destino deixa), senão o
    /// incremental acharia tudo alterado na próxima vez.
    pub async fn put(&mut self, local: &Path, rel: &str, mtime_ms: i64) -> Result<(), String> {
        let rel = safe_rel(rel).ok_or("retention.pathOutside")?.to_string();
        match self {
            Session::Fs { root, .. } => {
                let (target, local) = (root.join(&rel), local.to_path_buf());
                tokio::task::spawn_blocking(move || -> Result<(), String> {
                    if let Some(p) = target.parent() {
                        std::fs::create_dir_all(p).map_err(e)?;
                    }
                    let part = target.with_file_name(format!("{}.kyrios-part", target.file_name().unwrap_or_default().to_string_lossy()));
                    if let Err(err) = std::fs::copy(&local, &part) {
                        let _ = std::fs::remove_file(&part);
                        return Err(e(err));
                    }
                    let mtime = UNIX_EPOCH + Duration::from_millis(mtime_ms.max(0) as u64);
                    let _ = std::fs::File::options().write(true).open(&part).and_then(|f| f.set_modified(mtime));
                    // O `rename` da std substitui também no Windows. Apagar
                    // antes deixaria o destino sem cópia nenhuma se a troca
                    // falhasse (arquivo aberto, rede caindo).
                    std::fs::rename(&part, &target).map_err(|err| {
                        let _ = std::fs::remove_file(&part);
                        e(err)
                    })
                })
                .await
                .map_err(e)?
            }
            Session::Ftp { ftp, base } => sending(local, TIMEOUT, |mut src| async move {
                let full = remote_join(base, &rel);
                let (dir, name) = full.rsplit_once('/').map(|(d, n)| (d.to_string(), n.to_string())).unwrap_or((String::new(), full.clone()));
                ftp::enter_dir(ftp, &dir).await?;
                let part = format!("{name}.part");
                let sent = ftp.put_file(&part, &mut src).await.map_err(e)?;
                let size = tokio::fs::metadata(local).await.map_err(e)?.len();
                if ftp.size(&part).await.map(|s| s as u64).unwrap_or(sent) != size {
                    let _ = ftp.rm(&part).await;
                    return Err("size mismatch".into());
                }
                if ftp.rename(part.as_str(), name.as_str()).await.is_err() {
                    let _ = ftp.rm(&name).await;
                    ftp.rename(part.as_str(), name.as_str()).await.map_err(e)?;
                }
                Ok(())
            })
            .await,
            Session::Sftp { sftp, base, .. } => sending(local, TIMEOUT, |mut src| async move {
                let full = remote_join(base, &rel);
                let dir = full.rsplit_once('/').map(|(d, _)| d.to_string()).unwrap_or_default();
                let part = format!("{full}.part");
                sftp::ensure_dir(sftp, &dir).await?;
                let mut dst = sftp.create(part.as_str()).await.map_err(e)?;
                tokio::io::copy(&mut src, &mut dst).await.map_err(e)?;
                dst.shutdown().await.map_err(e)?;
                let size = tokio::fs::metadata(local).await.map_err(e)?.len();
                if sftp.metadata(part.as_str()).await.map_err(e)?.size.unwrap_or(0) != size {
                    let _ = sftp.remove_file(part.as_str()).await;
                    return Err("size mismatch".into());
                }
                let _ = sftp.remove_file(full.as_str()).await;
                sftp.rename(part.as_str(), full.as_str()).await.map_err(e)?;
                let mut attrs = russh_sftp::protocol::FileAttributes::default();
                let secs = (mtime_ms / 1000).max(0) as u32;
                (attrs.mtime, attrs.atime) = (Some(secs), Some(secs));
                let _ = sftp.set_metadata(full.as_str(), attrs).await;
                Ok(())
            })
            .await,
        }
    }

    /// Apagar o que já não existe é sucesso. Sobe removendo pastas que
    /// ficaram vazias, até a raiz do destino (exclusive).
    pub async fn delete(&mut self, rel: &str) -> Result<(), String> {
        let rel = safe_rel(rel).ok_or("retention.pathOutside")?.to_string();
        match self {
            Session::Fs { root, .. } => {
                let root = root.clone();
                tokio::task::spawn_blocking(move || -> Result<(), String> {
                    let full = root.join(&rel);
                    match std::fs::symlink_metadata(&full) {
                        Ok(m) if m.file_type().is_file() => std::fs::remove_file(&full).map_err(e)?,
                        Ok(_) => return Err("retention.notAFile".into()),
                        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
                        Err(err) => return Err(e(err)),
                    }
                    let mut dir = full.parent().map(Path::to_path_buf);
                    while let Some(d) = dir {
                        if d == root || !d.starts_with(&root) || std::fs::remove_dir(&d).is_err() {
                            break;
                        }
                        dir = d.parent().map(Path::to_path_buf);
                    }
                    Ok(())
                })
                .await
                .map_err(e)?
            }
            Session::Ftp { ftp, base } => timed(async {
                let full = remote_join(base, &rel);
                if let Err(err) = ftp.rm(&full).await {
                    // 550 = não existe (ou sem permissão); confere pelo SIZE.
                    if ftp.size(&full).await.is_ok() {
                        return Err(e(err));
                    }
                }
                let mut parts: Vec<&str> = rel.split('/').collect();
                parts.pop();
                while !parts.is_empty() {
                    if ftp.rmdir(remote_join(base, &parts.join("/"))).await.is_err() {
                        break;
                    }
                    parts.pop();
                }
                Ok(())
            })
            .await,
            Session::Sftp { sftp, base, .. } => {
                let full = remote_join(base, &rel);
                if let Err(err) = sftp.remove_file(full.as_str()).await {
                    if sftp.try_exists(full.as_str()).await.unwrap_or(true) {
                        return Err(e(err));
                    }
                }
                let mut parts: Vec<&str> = rel.split('/').collect();
                parts.pop();
                while !parts.is_empty() {
                    if sftp.remove_dir(remote_join(base, &parts.join("/"))).await.is_err() {
                        break;
                    }
                    parts.pop();
                }
                Ok(())
            }
        }
    }

    pub async fn close(self) {
        match self {
            Session::Fs { .. } => {}
            Session::Ftp { mut ftp, .. } => {
                let _ = ftp.quit().await;
            }
            Session::Sftp { sftp, handle, .. } => {
                let _ = sftp.close().await;
                let _ = handle.disconnect(russh::Disconnect::ByApplication, "", "").await;
            }
        }
    }
}

/// "Testar destino": conecta, autentica, garante a pasta e (em disco) prova
/// escrita.
pub async fn test(d: &Destination, password: &str) -> Result<(String, Learned), String> {
    if !d.engine.is_fs() {
        return upload::test(&d.as_target(), password).await;
    }
    let (s, learned) = Session::open(d, password).await?;
    let Session::Fs { root, .. } = &s else { unreachable!() };
    let probe = root.join(format!(".kyrios-test-{}", uuid::Uuid::new_v4()));
    std::fs::write(&probe, b"ok").map_err(|err| format!("{}: {err}", root.display()))?;
    let _ = std::fs::remove_file(&probe);
    let desc = s.describe();
    s.close().await;
    Ok((desc, learned))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncReadExt;

    #[test]
    fn relativo_seguro() {
        assert_eq!(safe_rel("a/b.txt"), Some("a/b.txt"));
        for bad in ["", "../x", "a/../../x", "/etc/passwd", "a//b"] {
            assert_eq!(safe_rel(bad), None, "{bad}");
        }
    }

    #[test]
    fn destino_em_disco_nunca_na_raiz() {
        assert_eq!(check_fs_root("relativa").unwrap_err(), "sync.destNotAbsolute");
        let abs = crate::testutil::abs;
        assert_eq!(check_fs_root(&abs("/")).unwrap_err(), "sync.destIsRoot");
        assert_eq!(check_fs_root(&abs("/tmp/..")).unwrap_err(), "sync.destIsRoot", "`..` que volta à raiz");
        assert_eq!(check_fs_root(r"\\srv\share").unwrap_err(), "sync.destIsRoot");
        assert_eq!(check_fs_root(r"\\srv\share\").unwrap_err(), "sync.destIsRoot");
        assert!(check_fs_root(r"\\srv\share\bk").is_ok());
        #[cfg(windows)]
        {
            assert_eq!(check_fs_root(r"C:").unwrap_err(), "sync.destNotAbsolute");
            assert_eq!(check_fs_root(r"\\srv\share\x\..").unwrap_err(), "sync.destIsRoot");
        }
        assert!(check_fs_root(&abs("/tmp/x")).is_ok());
    }

    /// O limite era 60 s para o arquivo inteiro: enviar algo grande por FTP
    /// falhava sempre. Agora só desiste quem fica parado.
    #[tokio::test]
    async fn envio_longo_termina_e_envio_parado_desiste() {
        let d = tempfile::tempdir().unwrap();
        let file = d.path().join("a.bin");
        std::fs::write(&file, vec![7u8; 60]).unwrap();
        let stall = Duration::from_millis(300);
        let sent = sending(&file, stall, |mut src| async move {
            let (mut total, mut buf) = (0, [0u8; 10]);
            loop {
                let n = src.read(&mut buf).await.map_err(e)?;
                if n == 0 {
                    return Ok(total);
                }
                total += n;
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        });
        assert_eq!(sent.await, Ok(60), "600 ms de envio com limite de 300 ms parado");
        let stuck: Result<(), String> = sending(&file, stall, |_src| std::future::pending()).await;
        assert!(stuck.unwrap_err().starts_with("timeout"));
    }

    #[tokio::test]
    async fn pasta_local_copia_mantem_data_lista_e_apaga_podando() {
        let src = tempfile::tempdir().unwrap();
        let dst = tempfile::tempdir().unwrap();
        std::fs::write(src.path().join("a.txt"), b"hello").unwrap();
        let d = Destination { engine: EngineKind::Local, path: dst.path().join("sub").display().to_string(), ..Default::default() };
        let (mut s, _) = Session::open(&d, "").await.unwrap();
        s.put(&src.path().join("a.txt"), "x/y/a.txt", 1_700_000_000_000).await.unwrap();
        let l = s.list().await.unwrap();
        assert_eq!((l[0].rel.as_str(), l[0].size, l[0].mtime_ms), ("x/y/a.txt", 5, 1_700_000_000_000));
        assert!(s.put(&src.path().join("a.txt"), "../fora.txt", 0).await.is_err());
        s.delete("x/y/a.txt").await.unwrap();
        s.delete("x/y/a.txt").await.unwrap();
        assert_eq!(std::fs::read_dir(dst.path().join("sub")).unwrap().count(), 0, "pastas vazias podadas");
    }
}
