//! Named pipe do Windows.

use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, IntoRawHandle};
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::net::windows::named_pipe::{NamedPipeClient, NamedPipeServer, ServerOptions};
use tokio::sync::mpsc;
use windows_sys::Win32::Foundation::{CloseHandle, LocalFree, ERROR_PIPE_BUSY, HANDLE};
use windows_sys::Win32::Security::Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, ConvertStringSidToSidW, GetSecurityInfo, SDDL_REVISION_1, SE_KERNEL_OBJECT};
use windows_sys::Win32::Security::{
    CheckTokenMembership, GetTokenInformation, LookupAccountNameW, LookupAccountSidW, RevertToSelf, SidTypeUser, TokenUser, OWNER_SECURITY_INFORMATION, PSID, SECURITY_ATTRIBUTES, SID_NAME_USE, TOKEN_QUERY, TOKEN_USER,
};
use windows_sys::Win32::System::Pipes::ImpersonateNamedPipeClient;
use windows_sys::Win32::System::Threading::{GetCurrentThread, OpenThreadToken};

use crate::{Peer, BACKLOG, HELLO, HELLO_TIMEOUT};

const ADMINS: &str = "S-1-5-32-544";
const SYSTEM: &str = "S-1-5-18";
/// Ler e gravar no pipe, SEM `FILE_CREATE_PIPE_INSTANCE` (0x4, que o
/// `GENERIC_WRITE` traz junto): com ele, uma conta comum criaria outra
/// instância do nosso pipe com o serviço de pé e atenderia no lugar dele.
const CLIENT_ACCESS: u32 = 0x12019b;
const FILE_FLAG_OVERLAPPED: u32 = 0x4000_0000;
/// O servidor pode saber quem somos, não agir em nosso nome.
const SECURITY_IDENTIFICATION: u32 = 0x1_0000;

fn wide(s: &str) -> Vec<u16> {
    std::ffi::OsStr::new(s).encode_wide().chain(Some(0)).collect()
}

/// Memória devolvida pela API, liberada no fim.
struct Local(*mut core::ffi::c_void);
impl Drop for Local {
    fn drop(&mut self) {
        unsafe { LocalFree(self.0) };
    }
}

struct Token(HANDLE);
impl Drop for Token {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

fn last<T>() -> std::io::Result<T> {
    Err(std::io::Error::last_os_error())
}

/// Quem pode usar o pipe. Conectar é permitido a qualquer conta autenticada
/// desta máquina; o que ela pode FAZER o servidor decide a cada pedido.
fn pipe_sddl(me: &str) -> String {
    let base = format!("(D;;FA;;;NU)(A;;FA;;;SY)(A;;FA;;;BA)(A;;0x{CLIENT_ACCESS:x};;;AU)");
    if me == SYSTEM {
        format!("O:SYG:SYD:P{base}")
    } else {
        // `console`: a conta que roda cria as instâncias. Dono explícito: sem
        // ele vale o padrão do token, que pode ser um grupo que o cliente recusa.
        format!("O:{me}D:P{base}(A;;FA;;;{me})")
    }
}

fn create(endpoint: &str, sddl: &str, first: bool) -> std::io::Result<NamedPipeServer> {
    let mut sd = std::ptr::null_mut();
    if unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(wide(sddl).as_ptr(), SDDL_REVISION_1, &mut sd, std::ptr::null_mut()) } == 0 {
        return last();
    }
    let sd = Local(sd);
    let mut attrs = SECURITY_ATTRIBUTES { nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: sd.0, bInheritHandle: 0 };
    // `first`: se já existe um pipe com o nome, não é nosso; falha em vez de
    // entrar como mais uma instância dele. Cliente remoto o tokio já recusa.
    unsafe { ServerOptions::new().first_pipe_instance(first).create_with_security_attributes_raw(endpoint, (&mut attrs as *mut SECURITY_ATTRIBUTES).cast()) }
}

pub struct Listener {
    ready: mpsc::Receiver<(Stream, Peer)>,
    task: tokio::task::JoinHandle<()>,
}

impl Listener {
    pub fn bind(endpoint: &str) -> std::io::Result<Self> {
        let me = kyrios_core::access::current_user().ok_or_else(|| std::io::Error::other("no token user"))?;
        let sddl = pipe_sddl(&me);
        let mut next = create(endpoint, &sddl, true)?;
        let (tx, ready) = mpsc::channel(BACKLOG);
        let endpoint = endpoint.to_string();
        let task = tokio::spawn(async move {
            loop {
                let connected = next.connect().await;
                // A próxima instância nasce antes de atender esta: sem
                // nenhuma livre, o pipe deixaria de existir por um instante.
                let fresh = loop {
                    match create(&endpoint, &sddl, false) {
                        Ok(p) => break p,
                        Err(e) => {
                            tracing::warn!("canal local: {e}");
                            tokio::time::sleep(Duration::from_millis(500)).await;
                        }
                    }
                };
                let pipe = std::mem::replace(&mut next, fresh);
                if connected.is_err() {
                    continue;
                }
                let tx = tx.clone();
                tokio::spawn(async move {
                    if let Some(c) = greet(pipe).await {
                        let _ = tx.send(c).await;
                    }
                });
            }
        });
        Ok(Self { ready, task })
    }

    pub async fn accept(&mut self) -> std::io::Result<(Stream, Peer)> {
        self.ready.recv().await.ok_or_else(|| std::io::ErrorKind::BrokenPipe.into())
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn greet(mut pipe: NamedPipeServer) -> Option<(Stream, Peer)> {
    let mut hello = [0u8; HELLO.len()];
    tokio::time::timeout(HELLO_TIMEOUT, pipe.read_exact(&mut hello)).await.ok()?.ok()?;
    if &hello != HELLO {
        return None;
    }
    match peer(&pipe) {
        Ok(p) => Some((Stream::Server(pipe), p)),
        Err(e) => {
            tracing::warn!("canal local: conta do cliente não identificada: {e}");
            None
        }
    }
}

/// Identidade pelo token do cliente. Sem `await` aqui dentro: a
/// personificação é da THREAD, e outra tarefa rodaria com ela.
fn peer(pipe: &NamedPipeServer) -> std::io::Result<Peer> {
    let token = unsafe {
        if ImpersonateNamedPipeClient(pipe.as_raw_handle() as HANDLE) == 0 {
            return last();
        }
        let mut h: HANDLE = std::ptr::null_mut();
        let opened = OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, 1, &mut h);
        let err = std::io::Error::last_os_error();
        if RevertToSelf() == 0 {
            // Seguir com a identidade de outra conta nesta thread é pior que
            // cair: o SCM sobe o serviço de novo.
            std::process::abort();
        }
        if opened == 0 {
            return Err(err);
        }
        Token(h)
    };
    // u64: o TOKEN_USER começa com ponteiro e precisa do alinhamento.
    let mut buf = [0u64; 32];
    let mut len = 0;
    unsafe {
        if GetTokenInformation(token.0, TokenUser, buf.as_mut_ptr().cast(), std::mem::size_of_val(&buf) as u32, &mut len) == 0 {
            return last();
        }
        let sid = (*buf.as_ptr().cast::<TOKEN_USER>()).User.Sid;
        let text = kyrios_core::trusted::sid_string(sid)?;
        Ok(Peer { name: account(sid).map_or_else(|| text.clone(), |a| a.0), admin: text == SYSTEM || member(&token, ADMINS)?, sid: text })
    }
}

/// Grupo ATIVO no token: num administrador sem elevação ele vem só para negar
/// e não conta.
fn member(token: &Token, group: &str) -> std::io::Result<bool> {
    unsafe {
        let mut sid: PSID = std::ptr::null_mut();
        if ConvertStringSidToSidW(wide(group).as_ptr(), &mut sid) == 0 {
            return last();
        }
        let sid = Local(sid);
        let mut yes = 0;
        if CheckTokenMembership(token.0, sid.0, &mut yes) == 0 {
            return last();
        }
        Ok(yes != 0)
    }
}

unsafe fn account(sid: PSID) -> Option<(String, SID_NAME_USE)> {
    let (mut name, mut domain) = ([0u16; 256], [0u16; 256]);
    let (mut n, mut d, mut kind) = (name.len() as u32, domain.len() as u32, 0);
    if LookupAccountSidW(std::ptr::null(), sid, name.as_mut_ptr(), &mut n, domain.as_mut_ptr(), &mut d, &mut kind) == 0 {
        return None;
    }
    let s = |b: &[u16], n: u32| String::from_utf16_lossy(&b[..n as usize]);
    Some((format!("{}\\{}", s(&domain, d), s(&name, n)), kind))
}

/// Conta de pessoa pelo nome (`DOMÍNIO\\usuário`, `usuário`) ou SID; devolve
/// (SID, nome completo). Grupo não passa, nem com SID de domínio.
pub fn lookup(name: &str) -> Option<(String, String)> {
    unsafe {
        let mut from_text: PSID = std::ptr::null_mut();
        let mut sid = [0u64; 16];
        let ptr: PSID = if name.starts_with("S-1-") {
            if ConvertStringSidToSidW(wide(name).as_ptr(), &mut from_text) == 0 {
                return None;
            }
            from_text
        } else {
            let (mut len, mut domain, mut d, mut kind) = (std::mem::size_of_val(&sid) as u32, [0u16; 256], 256, 0);
            if LookupAccountNameW(std::ptr::null(), wide(name).as_ptr(), sid.as_mut_ptr().cast(), &mut len, domain.as_mut_ptr(), &mut d, &mut kind) == 0 {
                return None;
            }
            sid.as_mut_ptr().cast()
        };
        let _free = Local(from_text);
        let (full, kind) = account(ptr)?;
        let text = kyrios_core::trusted::sid_string(ptr).ok()?;
        (kind == SidTypeUser && kyrios_core::access::is_account_sid(&text)).then_some((text, full))
    }
}

/// Dono do pipe do outro lado.
fn owner(handle: HANDLE) -> std::io::Result<String> {
    unsafe {
        let mut sid: PSID = std::ptr::null_mut();
        let mut sd = std::ptr::null_mut();
        let rc = GetSecurityInfo(handle, SE_KERNEL_OBJECT, OWNER_SECURITY_INFORMATION, &mut sid, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), &mut sd);
        if rc != 0 {
            return Err(std::io::Error::from_raw_os_error(rc as i32));
        }
        let _sd = Local(sd);
        kyrios_core::trusted::sid_string(sid)
    }
}

pub(crate) async fn connect(endpoint: &str) -> std::io::Result<Stream> {
    let mut attempt = 0;
    let file = loop {
        // Não é o `ClientOptions` do tokio: ele pede GENERIC_WRITE, que inclui
        // o direito que negamos a contas comuns (ver `CLIENT_ACCESS`).
        let r = std::fs::OpenOptions::new().access_mode(CLIENT_ACCESS).share_mode(0).custom_flags(FILE_FLAG_OVERLAPPED).security_qos_flags(SECURITY_IDENTIFICATION).open(endpoint);
        match r {
            Ok(f) => break f,
            Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) && attempt < 40 => {
                attempt += 1;
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            Err(e) => return Err(e),
        }
    };
    let owner = owner(file.as_raw_handle() as HANDLE)?;
    if owner != SYSTEM && owner != ADMINS && Some(&owner) != kyrios_core::access::current_user().as_ref() {
        return Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, format!("{endpoint}: owner {owner}")));
    }
    let mut pipe = unsafe { NamedPipeClient::from_raw_handle(file.into_raw_handle())? };
    pipe.write_all(HELLO).await?;
    Ok(Stream::Client(pipe))
}

/// Os dois lados do pipe com um tipo só.
pub enum Stream {
    Server(NamedPipeServer),
    Client(NamedPipeClient),
}

macro_rules! each {
    ($self:ident, $p:ident => $e:expr) => {
        match $self.get_mut() {
            Stream::Server($p) => $e,
            Stream::Client($p) => $e,
        }
    };
}

impl AsyncRead for Stream {
    fn poll_read(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<std::io::Result<()>> {
        each!(self, p => Pin::new(p).poll_read(cx, buf))
    }
}

impl AsyncWrite for Stream {
    fn poll_write(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<std::io::Result<usize>> {
        each!(self, p => Pin::new(p).poll_write(cx, buf))
    }
    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        each!(self, p => Pin::new(p).poll_flush(cx))
    }
    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        each!(self, p => Pin::new(p).poll_shutdown(cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conta_comum_conecta_mas_nao_cria_instancia() {
        assert_eq!(CLIENT_ACCESS & 0x4, 0, "FILE_CREATE_PIPE_INSTANCE");
        assert_eq!(pipe_sddl(SYSTEM), "O:SYG:SYD:P(D;;FA;;;NU)(A;;FA;;;SY)(A;;FA;;;BA)(A;;0x12019b;;;AU)");
        assert!(pipe_sddl("S-1-5-21-1-2-3-4").ends_with("(A;;FA;;;S-1-5-21-1-2-3-4)"));
    }
}
