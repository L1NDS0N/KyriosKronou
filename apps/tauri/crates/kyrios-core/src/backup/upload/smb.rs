//! Pasta de rede. No Windows a autenticação é por `WNetAddConnection2W`
//! (senha só em memória); fora dele o caminho é tratado como pasta local,
//! o que serve para testes e para share já montado.

use std::path::{Path, PathBuf};

use super::{Learned, UploadTarget};

/// `\\servidor\share\a\b` → `\\servidor\share`.
pub fn share_root(unc: &str) -> Option<String> {
    let p = unc.trim().replace('/', "\\");
    let rest = p.strip_prefix("\\\\")?;
    let mut it = rest.split('\\').filter(|s| !s.is_empty());
    let (server, share) = (it.next()?, it.next()?);
    Some(format!("\\\\{server}\\{share}"))
}

#[cfg(windows)]
mod wnet {
    use windows_sys::Win32::Foundation::NO_ERROR;
    use windows_sys::Win32::NetworkManagement::WNet::{WNetAddConnection2W, WNetCancelConnection2W, NETRESOURCEW, RESOURCETYPE_DISK};

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    /// Conexão autenticada ao share; desfeita no `Drop` se foi criada aqui.
    pub struct Conn(Option<Vec<u16>>);

    impl Conn {
        pub fn open(root: &str, user: &str, password: &str) -> Result<Self, String> {
            if user.is_empty() {
                return Ok(Conn(None));
            }
            let mut remote = wide(root);
            let (u, p) = (wide(user), wide(password));
            let mut nr: NETRESOURCEW = unsafe { std::mem::zeroed() };
            nr.dwType = RESOURCETYPE_DISK;
            nr.lpRemoteName = remote.as_mut_ptr();
            let rc = unsafe { WNetAddConnection2W(&nr, p.as_ptr(), u.as_ptr(), 0) };
            match rc {
                NO_ERROR => Ok(Conn(Some(remote))),
                // Já existe conexão a esse servidor (com estas ou outras
                // credenciais): segue com a existente e não a derruba depois.
                1219 => Ok(Conn(None)),
                1326 => Err("upload.authFailed".into()),
                code => Err(format!("WNetAddConnection2 {root}: {}", std::io::Error::from_raw_os_error(code as i32))),
            }
        }
    }

    impl Drop for Conn {
        fn drop(&mut self) {
            if let Some(r) = &self.0 {
                unsafe { WNetCancelConnection2W(r.as_ptr(), 0, 0) };
            }
        }
    }
}

pub(crate) fn connect(t: &UploadTarget, password: &str) -> Result<impl Sized + Send, String> {
    #[cfg(windows)]
    {
        let root = share_root(&t.path).ok_or("upload.smbPath")?;
        wnet::Conn::open(&root, t.user.trim(), password)
    }
    #[cfg(not(windows))]
    {
        let _ = (t, password);
        Ok(())
    }
}

pub async fn upload(t: &UploadTarget, password: &str, file: &Path, name: &str) -> Result<(String, Learned), String> {
    let (t, password, file, name) = (t.clone(), password.to_string(), file.to_path_buf(), name.to_string());
    tokio::task::spawn_blocking(move || {
        let _conn = connect(&t, &password)?;
        let dir = PathBuf::from(t.path.trim());
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let fin = dir.join(&name);
        let part = dir.join(format!("{name}.part"));
        let copied = std::fs::copy(&file, &part).map_err(|e| e.to_string());
        let local = std::fs::metadata(&file).map_err(|e| e.to_string())?.len();
        match copied {
            Ok(n) if n == local => {}
            Ok(n) => {
                let _ = std::fs::remove_file(&part);
                return Err(format!("size mismatch: local {local}, remote {n}"));
            }
            Err(e) => {
                let _ = std::fs::remove_file(&part);
                return Err(e);
            }
        }
        // O `rename` da std já substitui, no Windows também; apagar antes
        // deixaria o destino sem cópia se a troca falhasse.
        std::fs::rename(&part, &fin).map_err(|e| e.to_string())?;
        Ok((fin.display().to_string(), Learned::default()))
    })
    .await
    .map_err(|e| e.to_string())?
}

pub async fn test(t: &UploadTarget, password: &str) -> Result<(String, Learned), String> {
    let (t, password) = (t.clone(), password.to_string());
    tokio::task::spawn_blocking(move || {
        let _conn = connect(&t, &password)?;
        let dir = PathBuf::from(t.path.trim());
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        // Listar não prova escrita; grava e apaga um arquivo de teste.
        let probe = dir.join(format!(".kyrios-test-{}", uuid::Uuid::new_v4()));
        std::fs::write(&probe, b"ok").map_err(|e| format!("{}: {e}", dir.display()))?;
        let _ = std::fs::remove_file(&probe);
        Ok((dir.display().to_string(), Learned::default()))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raiz_do_share() {
        assert_eq!(share_root(r"\\nas\backups\sql\erp").as_deref(), Some(r"\\nas\backups"));
        assert_eq!(share_root("//nas/b").as_deref(), Some(r"\\nas\b"));
        assert_eq!(share_root(r"D:\x"), None);
        assert_eq!(share_root(r"\\nas"), None);
    }
}
