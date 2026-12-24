//! Controle do serviço Windows pela janela.
//!
//! Consultar o status não exige privilégio; instalar, remover, iniciar e parar
//! sim. A janela roda como o usuário, então essas ações relançam o próprio
//! `kyrios-chronos-service.exe` elevado (UAC) e esperam ele terminar — o
//! código que fala com o SCM é um só, o do binário do serviço.

use kyrios_service::ServiceStatus;
use serde::Deserialize;

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ServiceAction {
    Install,
    Uninstall,
    Start,
    Stop,
}

impl ServiceAction {
    fn arg(self) -> &'static str {
        match self {
            ServiceAction::Install => "install",
            ServiceAction::Uninstall => "uninstall",
            ServiceAction::Start => "start",
            ServiceAction::Stop => "stop",
        }
    }
}

#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServiceError {
    pub(crate) code: &'static str,
    pub(crate) message: String,
}

impl ServiceError {
    /// Erro do núcleo no mesmo formato `{ code, message }`.
    pub(crate) fn from_core(e: &kyrios_core::Error) -> Self {
        ServiceError { code: e.code(), message: e.to_string() }
    }
}

fn fail(code: &'static str, message: impl Into<String>) -> ServiceError {
    ServiceError { code, message: message.into() }
}

#[tauri::command]
pub fn service_status() -> ServiceStatus {
    kyrios_service::status()
}

/// O binário do serviço fica ao lado do app (sidecar do bundle; em dev,
/// `target/debug`).
fn service_exe() -> Result<std::path::PathBuf, ServiceError> {
    let me = std::env::current_exe().map_err(|e| fail("error.io", e.to_string()))?;
    let name = format!("{}{}", kyrios_service::SERVICE_EXE, std::env::consts::EXE_SUFFIX);
    let path = me.with_file_name(name);
    if path.is_file() { Ok(path) } else { Err(fail("service.binaryMissing", path.display().to_string())) }
}

#[tauri::command]
pub async fn service_control(action: ServiceAction) -> Result<ServiceStatus, ServiceError> {
    let exe = service_exe()?;
    // Instalar também tranca a pasta de dados: quem está nesta janela segue com
    // acesso mesmo que o UAC tenha sido respondido por outra conta.
    let arg = match (action, kyrios_core::access::current_user()) {
        (ServiceAction::Install, Some(sid)) => format!("install {sid}"),
        _ => action.arg().to_string(),
    };
    if !safe_arg(&arg) {
        return Err(fail("service.controlFailed", "argumento recusado"));
    }
    run_elevated(&exe, &arg).await?;
    Ok(kyrios_service::status())
}

/// Libera esta conta na pasta de dados, pedindo o UAC.
pub(crate) async fn grant_access() -> Result<(), ServiceError> {
    let sid = kyrios_core::access::current_user().ok_or_else(|| fail("service.unsupported", "sem conta do Windows"))?;
    elevate(&format!("grant-access {sid}")).await
}

/// Só palavras fixas e base64 entram no script do PowerShell: qualquer outro
/// caractere (aspas, `;`, `$`) poderia virar código no processo elevado.
pub(crate) fn safe_arg(arg: &str) -> bool {
    !arg.is_empty() && arg.chars().all(|c| c.is_ascii_alphanumeric() || " +/=-".contains(c))
}

pub(crate) async fn elevate(arg: &str) -> Result<(), ServiceError> {
    if !safe_arg(arg) {
        return Err(fail("service.controlFailed", "argumento recusado"));
    }
    run_elevated(&service_exe()?, arg).await
}

#[cfg(windows)]
async fn run_elevated(exe: &std::path::Path, arg: &str) -> Result<(), ServiceError> {
    // Start-Process -Verb RunAs é o jeito suportado de pedir UAC sem manifesto.
    // O caminho vai entre aspas simples do PowerShell (aspas simples dobradas);
    // o argumento é uma palavra fixa da nossa lista, nunca texto do usuário.
    // UAC recusado é detectado pelo código Win32 1223 (ERROR_CANCELLED), nunca
    // pela mensagem: ela vem traduzida no idioma do Windows.
    let quoted = exe.display().to_string().replace('\'', "''");
    let script = format!(
        "try {{ $p = Start-Process -FilePath '{quoted}' -ArgumentList '{arg}' -Verb RunAs -WindowStyle Hidden -Wait -PassThru -ErrorAction Stop; exit $p.ExitCode }} \
         catch {{ $e = $_.Exception; while ($e) {{ if ($e.NativeErrorCode -eq 1223) {{ exit {DENIED} }}; $e = $e.InnerException }}; exit {LAUNCH_FAILED} }}"
    );
    let mut cmd = tokio::process::Command::new("powershell.exe");
    cmd.args(["-NoProfile", "-NonInteractive", "-Command", &script]);
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    cmd.creation_flags(CREATE_NO_WINDOW);
    let out = cmd.output().await.map_err(|e| fail("error.io", e.to_string()))?;
    classify(out.status.code(), &String::from_utf8_lossy(&out.stderr))
}

#[cfg_attr(not(windows), allow(dead_code))]
const DENIED: i32 = 1223;
#[cfg_attr(not(windows), allow(dead_code))]
const LAUNCH_FAILED: i32 = 1224;

/// Código de saída → resultado. Separado para teste.
#[cfg_attr(not(windows), allow(dead_code))]
fn classify(code: Option<i32>, stderr: &str) -> Result<(), ServiceError> {
    match code {
        Some(0) => Ok(()),
        Some(DENIED) => Err(fail("service.elevationDenied", stderr.trim())),
        Some(LAUNCH_FAILED) => Err(fail("service.controlFailed", stderr.trim())),
        // O binário do serviço sai com 1 e grava o motivo em logs\service.log.
        other => Err(fail("service.controlFailed", format!("exit {other:?} {}", stderr.trim()))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn classifica_pelo_codigo_e_nao_pelo_texto() {
        assert!(classify(Some(0), "").is_ok());
        assert_eq!(classify(Some(1223), "A operação foi cancelada pelo usuário").unwrap_err().code, "service.elevationDenied");
        assert_eq!(classify(Some(1), "The operation was canceled by the user").unwrap_err().code, "service.controlFailed");
    }

    #[test]
    fn so_base64_e_palavras_atravessam_o_powershell() {
        assert!(safe_arg("nssm eyJvcCI6InN0YXJ0In0="));
        for bad in ["", "nssm 'x'", "a;b", "$(calc)", "a`b", "x\"y", "a’b"] {
            assert!(!safe_arg(bad), "{bad}");
        }
    }
}

#[cfg(not(windows))]
async fn run_elevated(_exe: &std::path::Path, _arg: &str) -> Result<(), ServiceError> {
    Err(fail("service.unsupported", "serviço Windows só existe no Windows"))
}
