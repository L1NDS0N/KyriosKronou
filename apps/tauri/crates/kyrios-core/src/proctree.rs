//! Encerrar um processo com tudo o que ele abriu.
//!
//! `kill_on_drop` derruba só o filho direto. Numa tarefa `.bat` o filho é o
//! `cmd.exe`: no tempo limite ele morria e o programa que o script chamou
//! seguia rodando, já fora da vista do agendador, que no minuto seguinte
//! abria uma segunda cópia por cima.
//!
//! No Windows é um Job Object; no Unix, um grupo de processos. Só mata se for
//! descartado antes de [`Tree::release`]: um script que termina bem pode ter
//! deixado um programa aberto de propósito (`start servidor.exe`), e esse fica.

use tokio::process::{Child, Command};

pub struct Tree {
    #[cfg(windows)]
    job: Option<std::os::windows::io::OwnedHandle>,
    #[cfg(unix)]
    pgid: Option<i32>,
}

impl Tree {
    /// Antes do `spawn`.
    pub fn prepare(cmd: &mut Command) {
        #[cfg(unix)]
        cmd.process_group(0);
        #[cfg(windows)]
        let _ = cmd;
    }

    /// Logo depois do `spawn`. Falha em criar o job não impede a execução:
    /// sobra o `kill_on_drop` do filho direto.
    pub fn attach(child: &Child) -> Self {
        #[cfg(unix)]
        {
            Tree { pgid: child.id().map(|p| p as i32) }
        }
        #[cfg(windows)]
        {
            use std::os::windows::io::{FromRawHandle, OwnedHandle};
            use windows_sys::Win32::System::JobObjects::{AssignProcessToJobObject, CreateJobObjectW};
            let job = child.raw_handle().and_then(|h| unsafe {
                let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
                if job.is_null() {
                    return None;
                }
                let job = OwnedHandle::from_raw_handle(job as _);
                (AssignProcessToJobObject(std::os::windows::io::AsRawHandle::as_raw_handle(&job) as _, h as _) != 0).then_some(job)
            });
            if job.is_none() {
                tracing::warn!("sem job object: o tempo limite só encerra o processo direto ({})", std::io::Error::last_os_error());
            }
            Tree { job }
        }
    }

    /// Terminou por conta própria: o que ele deixou aberto continua.
    pub fn release(mut self) {
        #[cfg(unix)]
        {
            self.pgid = None;
        }
        #[cfg(windows)]
        {
            self.job = None;
        }
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Some(pgid) = self.pgid.take() {
            unsafe { libc::kill(-pgid, libc::SIGKILL) };
        }
        #[cfg(windows)]
        if let Some(job) = self.job.take() {
            unsafe { windows_sys::Win32::System::JobObjects::TerminateJobObject(std::os::windows::io::AsRawHandle::as_raw_handle(&job) as _, 1) };
        }
    }
}

/// Texto de um programa de console. UTF-8 quando é UTF-8; senão, no Windows, a
/// página de código OEM (850 num Windows em português), que é como `cmd`,
/// PowerShell 5.1 e as ferramentas antigas escrevem num pipe.
pub fn decode(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        Err(_) => decode_oem(bytes),
    }
}

#[cfg(windows)]
fn decode_oem(bytes: &[u8]) -> String {
    use windows_sys::Win32::Globalization::{MultiByteToWideChar, CP_OEMCP};
    let Ok(len) = i32::try_from(bytes.len()) else { return String::from_utf8_lossy(bytes).into_owned() };
    unsafe {
        let n = MultiByteToWideChar(CP_OEMCP, 0, bytes.as_ptr(), len, std::ptr::null_mut(), 0);
        if n <= 0 {
            return String::from_utf8_lossy(bytes).into_owned();
        }
        let mut wide = vec![0u16; n as usize];
        let n = MultiByteToWideChar(CP_OEMCP, 0, bytes.as_ptr(), len, wide.as_mut_ptr(), n);
        String::from_utf16_lossy(&wide[..n.max(0) as usize])
    }
}

#[cfg(not(windows))]
fn decode_oem(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}
