//! Comandos da tela Serviços. Leitura direto; alteração pelo binário do
//! serviço elevado (UAC), com a operação em base64.

use kyrios_core::nssm::{self, Nssm, NssmStatus, Op, ServiceInfo};
use kyrios_core::{Error, Result};

use crate::service::{elevate, ServiceError};

fn tool() -> Result<Nssm> {
    nssm::find().map(|path| Nssm { path }).ok_or_else(|| Error::Services("services.nssmMissing".into()))
}

#[tauri::command]
pub async fn nssm_status() -> NssmStatus {
    match nssm::find() {
        Some(path) => {
            let version = Nssm { path: path.clone() }.version().await;
            NssmStatus { installed: true, path: Some(path), version }
        }
        None => NssmStatus { installed: false, path: None, version: String::new() },
    }
}

#[tauri::command]
pub async fn nssm_list() -> Result<Vec<ServiceInfo>> {
    tool()?.list().await
}

/// Valida aqui para o erro aparecer no formulário antes do UAC; o processo
/// elevado valida de novo.
#[tauri::command]
pub async fn nssm_apply(op: Op) -> std::result::Result<Option<ServiceInfo>, ServiceError> {
    let as_err = |e: Error| ServiceError::from_core(&e);
    op.validate().map_err(as_err)?;
    let t = tool().map_err(as_err)?;
    elevate(&format!("nssm {}", op.encode())).await?;
    Ok(t.info(op.name()).await)
}
