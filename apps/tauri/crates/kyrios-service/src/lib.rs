//! Controle do serviço Windows pelo Service Control Manager.
//!
//! O Electron precisava do NSSM porque Node não fala com o SCM; aqui o binário
//! é um serviço nativo (`windows-service`), então instalar é registrar o
//! próprio `.exe` — sem ferramenta externa, sem `ELECTRON_RUN_AS_NODE`.
//! Usado pelo binário (`install`/`uninstall`) e pela GUI (status).

use serde::Serialize;

/// Nome latino (nunca grego: quebra SCM/instalador). É o mesmo do Electron de
/// propósito: esta versão substitui aquela, e `install` assume o registro
/// existente em vez de criar um segundo serviço que executaria em paralelo.
pub const SERVICE_NAME: &str = "KyriosChronos";
pub const DISPLAY_NAME: &str = "Kyrios Chronos";
pub const DESCRIPTION: &str = "Kyrios Chronos scheduler: runs scheduled tasks while no user is logged on.";
pub const SERVICE_EXE: &str = "kyrios-chronos-service";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ServiceState {
    NotInstalled,
    Stopped,
    StartPending,
    StopPending,
    Running,
    Other,
    /// Não é Windows.
    Unsupported,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServiceStatus {
    pub name: &'static str,
    pub state: ServiceState,
    pub pid: Option<u32>,
}

#[derive(Debug)]
pub struct ControlError(pub String);

impl std::fmt::Display for ControlError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for ControlError {}

pub type ControlResult<T> = Result<T, ControlError>;

#[cfg(windows)]
mod win;
#[cfg(windows)]
pub use win::{dispatch, install, start, status, stop, uninstall};

#[cfg(not(windows))]
mod other {
    use super::*;
    pub fn status() -> ServiceStatus {
        ServiceStatus { name: SERVICE_NAME, state: ServiceState::Unsupported, pid: None }
    }
    fn unsupported<T>() -> ControlResult<T> {
        Err(ControlError("serviço Windows só existe no Windows; use `console`".into()))
    }
    pub fn install(_exe: &std::path::Path) -> ControlResult<()> { unsupported() }
    pub fn uninstall() -> ControlResult<()> { unsupported() }
    pub fn start() -> ControlResult<()> { unsupported() }
    pub fn stop() -> ControlResult<()> { unsupported() }
}
#[cfg(not(windows))]
pub use other::{install, start, status, stop, uninstall};
