use std::ffi::{OsStr, OsString};
use std::path::Path;
use std::sync::mpsc;
use std::time::Duration;

use windows_service::service::{
    ServiceAccess, ServiceAction, ServiceActionType, ServiceControl, ServiceControlAccept, ServiceErrorControl, ServiceExitCode,
    ServiceFailureActions, ServiceFailureResetPeriod, ServiceInfo, ServiceStartType, ServiceState as WinState,
    ServiceStatus as WinStatus, ServiceType,
};
use windows_service::service_control_handler::{self, ServiceControlHandlerResult};
use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};
use windows_service::{define_windows_service, service_dispatcher};

use crate::{ControlError, ControlResult, ServiceState, ServiceStatus, DESCRIPTION, DISPLAY_NAME, SERVICE_NAME};

/// ERROR_SERVICE_DOES_NOT_EXIST
const NOT_FOUND: i32 = 1060;
/// ERROR_SERVICE_MARKED_FOR_DELETE: o SCM só apaga quando o último handle fecha
/// (services.msc aberto, por exemplo).
const MARKED_FOR_DELETE: i32 = 1072;

fn err(e: windows_service::Error) -> ControlError {
    // Acesso negado (5) é o caso comum: a GUI sem elevação tentando instalar.
    ControlError(format!("{e}"))
}

fn manager(access: ServiceManagerAccess) -> ControlResult<ServiceManager> {
    ServiceManager::local_computer(None::<&str>, access).map_err(err)
}

pub fn status() -> ServiceStatus {
    let base = ServiceStatus { name: SERVICE_NAME, state: ServiceState::NotInstalled, pid: None };
    let Ok(mgr) = manager(ServiceManagerAccess::CONNECT) else { return ServiceStatus { state: ServiceState::Other, ..base } };
    let svc = match mgr.open_service(SERVICE_NAME, ServiceAccess::QUERY_STATUS) {
        Ok(s) => s,
        Err(windows_service::Error::Winapi(e)) if e.raw_os_error() == Some(NOT_FOUND) => return base,
        Err(_) => return ServiceStatus { state: ServiceState::Other, ..base },
    };
    match svc.query_status() {
        Ok(s) => ServiceStatus {
            state: match s.current_state {
                WinState::Running => ServiceState::Running,
                WinState::Stopped => ServiceState::Stopped,
                WinState::StartPending => ServiceState::StartPending,
                WinState::StopPending => ServiceState::StopPending,
                _ => ServiceState::Other,
            },
            pid: s.process_id,
            ..base
        },
        Err(_) => ServiceStatus { state: ServiceState::Other, ..base },
    }
}

pub fn install(exe: &Path) -> ControlResult<()> {
    // Um serviço com o mesmo nome pode existir: o do app Electron (registrado
    // pelo NSSM, apontando para o nssm.exe) ou uma instalação anterior desta
    // versão. Substitui — dois agendadores com o mesmo nome não existem, e
    // deixar o antigo apontaria para arquivos que o instalador acabou de apagar.
    if status().state != ServiceState::NotInstalled {
        uninstall()?;
    }
    let mgr = manager(ServiceManagerAccess::CONNECT | ServiceManagerAccess::CREATE_SERVICE)?;
    let info = ServiceInfo {
        name: OsString::from(SERVICE_NAME),
        display_name: OsString::from(DISPLAY_NAME),
        service_type: ServiceType::OWN_PROCESS,
        start_type: ServiceStartType::AutoStart,
        error_control: ServiceErrorControl::Normal,
        executable_path: exe.to_path_buf(),
        launch_arguments: vec![OsString::from("run")],
        dependencies: vec![],
        // None = LocalSystem: roda sem usuário logado e enxerga %ProgramData%.
        account_name: None,
        account_password: None,
    };
    let mut attempt = 0;
    let svc = loop {
        match mgr.create_service(&info, ServiceAccess::CHANGE_CONFIG | ServiceAccess::START) {
            Ok(s) => break s,
            Err(windows_service::Error::Winapi(e)) if e.raw_os_error() == Some(MARKED_FOR_DELETE) && attempt < 20 => {
                attempt += 1;
                std::thread::sleep(Duration::from_millis(500));
            }
            Err(e) => return Err(err(e)),
        }
    };
    svc.set_description(DESCRIPTION).map_err(err)?;
    // Mesmo papel do `AppExit Default Restart` do NSSM: caiu, volta. A última
    // ação se repete: um defeito permanente tenta a cada minuto, não a cada 5 s.
    let restart = |secs| ServiceAction { action_type: ServiceActionType::Restart, delay: Duration::from_secs(secs) };
    svc.update_failure_actions(ServiceFailureActions {
        reset_period: ServiceFailureResetPeriod::After(Duration::from_secs(86_400)),
        reboot_msg: None,
        command: None,
        actions: Some(vec![restart(5), restart(30), restart(60)]),
    })
    .map_err(err)?;
    // Sem isto o SCM só reinicia quem MORRE. O motor que falha ao abrir o banco
    // se encerra em ordem, e o servidor ficava sem agendador até alguém notar.
    svc.set_failure_actions_on_non_crash_failures(true).map_err(err)?;
    svc.start::<&OsStr>(&[]).map_err(err)
}

pub fn uninstall() -> ControlResult<()> {
    let mgr = manager(ServiceManagerAccess::CONNECT)?;
    let svc = mgr
        .open_service(SERVICE_NAME, ServiceAccess::QUERY_STATUS | ServiceAccess::STOP | ServiceAccess::DELETE)
        .map_err(err)?;
    if let Ok(s) = svc.query_status() {
        if s.current_state != WinState::Stopped {
            let _ = svc.stop();
            for _ in 0..30 {
                std::thread::sleep(Duration::from_millis(500));
                if svc.query_status().map(|s| s.current_state == WinState::Stopped).unwrap_or(true) {
                    break;
                }
            }
        }
    }
    svc.delete().map_err(err)
}

pub fn start() -> ControlResult<()> {
    let mgr = manager(ServiceManagerAccess::CONNECT)?;
    mgr.open_service(SERVICE_NAME, ServiceAccess::START).map_err(err)?.start::<&OsStr>(&[]).map_err(err)
}

pub fn stop() -> ControlResult<()> {
    let mgr = manager(ServiceManagerAccess::CONNECT)?;
    mgr.open_service(SERVICE_NAME, ServiceAccess::STOP).map_err(err)?.stop().map(|_| ()).map_err(err)
}

// ── Lado do serviço: chamado pelo SCM ──

/// Devolve `false` se o motor falhou.
type Body = fn(tokio::sync::oneshot::Receiver<()>) -> bool;
static mut BODY: Option<Body> = None;

define_windows_service!(ffi_service_main, service_main);

/// Entrega o processo ao SCM; `body` roda até receber o sinal de parada.
/// Só funciona quando o processo foi iniciado pelo SCM.
pub fn dispatch(body: Body) -> ControlResult<()> {
    // Escrito uma vez, antes do dispatcher criar a thread do serviço.
    unsafe { BODY = Some(body) };
    service_dispatcher::start(SERVICE_NAME, ffi_service_main).map_err(err)
}

fn service_main(_args: Vec<OsString>) {
    if let Err(e) = run_service() {
        tracing::error!("serviço terminou com erro: {e}");
    }
}

fn run_service() -> windows_service::Result<()> {
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
    let stop_tx = std::sync::Mutex::new(Some(stop_tx));
    let (done_tx, _done_rx) = mpsc::channel::<()>();
    let handler = move |control| match control {
        ServiceControl::Stop | ServiceControl::Shutdown | ServiceControl::Preshutdown => {
            if let Some(tx) = stop_tx.lock().unwrap().take() {
                let _ = tx.send(());
            }
            ServiceControlHandlerResult::NoError
        }
        ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
        _ => ServiceControlHandlerResult::NotImplemented,
    };
    let handle = service_control_handler::register(SERVICE_NAME, handler)?;
    let report = |state, accept, exit_code| WinStatus {
        service_type: ServiceType::OWN_PROCESS,
        current_state: state,
        controls_accepted: accept,
        exit_code,
        checkpoint: 0,
        wait_hint: Duration::from_secs(10),
        process_id: None,
    };
    handle.set_service_status(report(WinState::Running, ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN, ServiceExitCode::NO_ERROR))?;
    #[allow(static_mut_refs)]
    let body = unsafe { BODY }.expect("dispatch() define o corpo antes");
    let exit_code = if body(stop_rx) { ServiceExitCode::NO_ERROR } else { ServiceExitCode::ServiceSpecific(1) };
    drop(done_tx);
    handle.set_service_status(report(WinState::Stopped, ServiceControlAccept::empty(), exit_code))?;
    Ok(())
}
