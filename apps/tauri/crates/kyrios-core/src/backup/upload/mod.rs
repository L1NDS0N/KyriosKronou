//! Envio do arquivo de backup para destinos remotos.
//!
//! Correções em relação ao `backupManager.js`:
//! - FTP: o Electron montava um script PowerShell com senha e caminhos entre
//!   aspas simples (apóstrofo quebrava; senha visível na linha de comando).
//!   Aqui é FTP nativo, em modo binário, com FTPS explícito opcional.
//! - SMB: o Electron fazia `net use ... "senha"` na linha de comando. Aqui é
//!   `WNetAddConnection2W`, senha só em memória.
//! - SFTP: o Electron aceitava qualquer chave de servidor. Aqui a primeira
//!   conexão fixa a impressão digital e uma mudança recusa o envio.
//! - O arquivo remoto vai como `.part` e só é renomeado depois de completo e
//!   com o tamanho conferido.

pub mod ftp;
pub mod sftp;
pub mod smb;

use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TargetKind {
    Ftp,
    Sftp,
    Smb,
}

impl TargetKind {
    pub fn default_port(self) -> u16 {
        match self {
            TargetKind::Ftp => 21,
            TargetKind::Sftp => 22,
            TargetKind::Smb => 445,
        }
    }
}

/// Destino de upload. `password` é o valor **cifrado** (secrets.rs) e nunca
/// sai serializado; `has_password` é preenchido na leitura para a UI.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct UploadTarget {
    pub id: String,
    pub kind: TargetKind,
    /// FTP/SFTP: servidor. SMB: vazio (o servidor está no caminho UNC).
    #[serde(default)]
    pub host: String,
    #[serde(default)]
    pub port: Option<u16>,
    #[serde(default)]
    pub user: String,
    #[serde(skip_serializing, default)]
    pub password: String,
    #[serde(default)]
    pub has_password: bool,
    /// FTP/SFTP: pasta remota (`/backups`). SMB: `\\servidor\share\pasta`.
    #[serde(default)]
    pub path: String,
    /// FTP: FTPS explícito (`AUTH TLS`).
    #[serde(default)]
    pub tls: bool,
    /// SFTP: impressão digital fixada (`SHA256:...`).
    #[serde(default)]
    pub host_key: Option<String>,
    #[serde(default = "yes")]
    pub enabled: bool,
}

fn yes() -> bool {
    true
}

impl UploadTarget {
    pub fn port(&self) -> u16 {
        self.port.unwrap_or(self.kind.default_port())
    }
    /// Para mensagens e histórico: sem usuário nem senha.
    pub fn label(&self) -> String {
        match self.kind {
            TargetKind::Smb => self.path.clone(),
            k => format!("{}://{}:{}{}", if k == TargetKind::Ftp && self.tls { "ftps" } else { k.as_str() }, self.host, self.port(), remote_dir(&self.path)),
        }
    }
}

impl TargetKind {
    pub fn as_str(self) -> &'static str {
        match self {
            TargetKind::Ftp => "ftp",
            TargetKind::Sftp => "sftp",
            TargetKind::Smb => "smb",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct UploadOutcome {
    pub target_id: String,
    pub target: String,
    pub success: bool,
    pub message: String,
    pub remote_path: Option<String>,
}

/// O que um envio/teste bem-sucedido aprendeu: a chave SFTP a fixar.
#[derive(Debug, Default)]
pub struct Learned {
    pub host_key: Option<String>,
}

/// Pasta remota normalizada para FTP/SFTP: `\` vira `/`, sem `/` no fim.
pub fn remote_dir(path: &str) -> String {
    let p = path.trim().replace('\\', "/");
    let p = p.trim_end_matches('/');
    if p.is_empty() { String::new() } else if p.starts_with('/') { p.to_string() } else { format!("/{p}") }
}

pub fn remote_join(dir: &str, name: &str) -> String {
    if dir.is_empty() { name.to_string() } else { format!("{dir}/{name}") }
}

pub async fn upload(t: &UploadTarget, password: &str, file: &Path, timeout: Duration) -> (UploadOutcome, Learned) {
    let name = file.file_name().and_then(|n| n.to_str()).unwrap_or("backup").to_string();
    let fut = async {
        match t.kind {
            TargetKind::Ftp => ftp::upload(t, password, file, &name).await,
            TargetKind::Sftp => sftp::upload(t, password, file, &name).await,
            TargetKind::Smb => smb::upload(t, password, file, &name).await,
        }
    };
    let res = match tokio::time::timeout(timeout, fut).await {
        Ok(r) => r,
        Err(_) => Err(format!("timeout after {}s", timeout.as_secs())),
    };
    let base = UploadOutcome { target_id: t.id.clone(), target: t.label(), success: false, message: String::new(), remote_path: None };
    match res {
        Ok((remote, learned)) => (UploadOutcome { success: true, remote_path: Some(remote), ..base }, learned),
        Err(message) => (UploadOutcome { message, ..base }, Learned::default()),
    }
}

/// Conecta, autentica e confere a pasta, sem enviar nada. Devolve uma
/// descrição curta para a UI e o que aprendeu (chave SFTP).
pub async fn test(t: &UploadTarget, password: &str) -> Result<(String, Learned), String> {
    let fut = async {
        match t.kind {
            TargetKind::Ftp => ftp::test(t, password).await,
            TargetKind::Sftp => sftp::test(t, password).await,
            TargetKind::Smb => smb::test(t, password).await,
        }
    };
    tokio::time::timeout(Duration::from_secs(30), fut).await.map_err(|_| "timeout after 30s".to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pasta_remota_normalizada() {
        assert_eq!(remote_dir(""), "");
        assert_eq!(remote_dir("backups/"), "/backups");
        assert_eq!(remote_dir("\\a\\b\\"), "/a/b");
        assert_eq!(remote_join("", "x.zip"), "x.zip");
        assert_eq!(remote_join("/a", "x.zip"), "/a/x.zip");
    }
}
