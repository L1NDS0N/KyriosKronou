//! Leitura de memória e limpeza no sistema.
//!
//! Leitura: `GlobalMemoryStatusEx` no Windows — número, sem nome de contador
//! traduzido (o `typeperf`/`Get-Counter` quebram fora do inglês). No Linux,
//! `/proc/meminfo`, só para a tela e os testes terem um valor real.
//!
//! Limpeza (só Windows):
//! 1. `EmptyWorkingSet` em cada processo fora da lista de exclusão;
//! 2. lista modificada → disco e lista standby descartada, por
//!    `NtSetSystemInformation(SystemMemoryListInformation)`. Exige
//!    `SeProfileSingleProcessPrivilege`, que só a conta do serviço
//!    (LocalSystem) tem — por isso a GUI não executa a limpeza;
//! 3. opcional: combinar páginas idênticas (Windows 10+).
//!
//! Nada disso "desfragmenta" a RAM: devolve páginas às listas livres. O
//! efeito é medido como memória disponível antes e depois.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemSnapshot {
    pub total: u64,
    pub available: u64,
    /// Uso em %, 0–100 (o `dwMemoryLoad` do Windows).
    pub load_percent: u8,
}

impl MemSnapshot {
    pub fn from_bytes(total: u64, available: u64) -> Self {
        let used = total.saturating_sub(available);
        let load = if total == 0 { 0 } else { ((used as u128 * 100 + total as u128 / 2) / total as u128).min(100) as u8 };
        Self { total, available, load_percent: load }
    }
}

/// O que executar. Montado da configuração.
#[derive(Debug, Clone, Default)]
pub struct CleanOptions {
    pub empty_working_sets: bool,
    pub flush_modified: bool,
    pub purge_standby: bool,
    pub combine_pages: bool,
    pub excluded: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanReport {
    /// Processos com o working set esvaziado.
    pub trimmed: u32,
    /// Pulados pela lista de exclusão.
    pub excluded: u32,
    /// Processos que não abriram (protegidos, já encerrados): normal, não é erro.
    pub inaccessible: u32,
    /// Passos concluídos (working sets, modificada, standby, combinar):
    /// com erro em outro passo, a execução é parcial e não falha.
    #[serde(default)]
    pub steps_ok: u32,
    /// Códigos de i18n (`memory.*`), às vezes com `|detalhe`.
    pub errors: Vec<String>,
}

pub trait Cleaner: Send + Sync {
    fn snapshot(&self) -> crate::Result<MemSnapshot>;
    fn clean(&self, opts: &CleanOptions) -> CleanReport;
}

/// O sistema de verdade.
pub struct SystemCleaner;

impl Cleaner for SystemCleaner {
    fn snapshot(&self) -> crate::Result<MemSnapshot> {
        snapshot()
    }
    fn clean(&self, opts: &CleanOptions) -> CleanReport {
        #[cfg(windows)]
        {
            win::clean(opts)
        }
        #[cfg(not(windows))]
        {
            let _ = opts;
            CleanReport { errors: vec!["memory.unsupported".into()], ..Default::default() }
        }
    }
}

/// Nome comparável: só o arquivo, minúsculo, sem `.exe`. Quem digita
/// `Chrome`, `chrome.exe` ou o caminho inteiro quer dizer o mesmo processo.
pub fn normalize_process_name(name: &str) -> String {
    let base = name.trim().rsplit(['\\', '/']).next().unwrap_or("").trim().to_lowercase();
    base.strip_suffix(".exe").map(str::to_string).unwrap_or(base)
}

pub fn is_excluded(exe: &str, excluded: &[String]) -> bool {
    let n = normalize_process_name(exe);
    !n.is_empty() && excluded.iter().any(|e| normalize_process_name(e) == n)
}

pub fn snapshot() -> crate::Result<MemSnapshot> {
    #[cfg(windows)]
    {
        win::snapshot()
    }
    #[cfg(target_os = "linux")]
    {
        let text = std::fs::read_to_string("/proc/meminfo")?;
        parse_meminfo(&text).ok_or_else(|| crate::Error::Memory("memory.readFailed".into()))
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        Err(crate::Error::Memory("memory.unsupported".into()))
    }
}

/// `MemAvailable` (kB) é o equivalente ao `ullAvailPhys`: livre + cache
/// que o kernel devolve sem custo.
pub fn parse_meminfo(text: &str) -> Option<MemSnapshot> {
    let field = |name: &str| -> Option<u64> {
        text.lines().find_map(|l| l.strip_prefix(name)?.strip_prefix(':')?.trim().strip_suffix("kB")?.trim().parse::<u64>().ok())
    };
    let total = field("MemTotal")? * 1024;
    let available = field("MemAvailable")? * 1024;
    Some(MemSnapshot::from_bytes(total, available.min(total)))
}

#[cfg(windows)]
mod win {
    use super::{is_excluded, CleanOptions, CleanReport, MemSnapshot};
    use std::ffi::c_void;
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_NOT_ALL_ASSIGNED, HANDLE, INVALID_HANDLE_VALUE, LUID};
    use windows_sys::Win32::Security::{AdjustTokenPrivileges, LookupPrivilegeValueW, LUID_AND_ATTRIBUTES, SE_PRIVILEGE_ENABLED, TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS};
    use windows_sys::Win32::System::ProcessStatus::K32EmptyWorkingSet;
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_QUOTA};

    // Não documentados em windows-sys; valores estáveis desde o Vista/Win10,
    // os mesmos que o RAMMap usa.
    const SYSTEM_MEMORY_LIST_INFORMATION: i32 = 80;
    const SYSTEM_COMBINE_PHYSICAL_MEMORY_INFORMATION: i32 = 130;
    const MEMORY_FLUSH_MODIFIED_LIST: u32 = 3;
    const MEMORY_PURGE_STANDBY_LIST: u32 = 4;
    const STATUS_PRIVILEGE_NOT_HELD: i32 = 0xC000_0061_u32 as i32;

    #[repr(C)]
    struct MemoryCombineInformationEx {
        handle: HANDLE,
        pages_combined: usize,
        flags: u32,
    }

    #[link(name = "ntdll")]
    extern "system" {
        fn NtSetSystemInformation(class: i32, info: *mut c_void, len: u32) -> i32;
    }

    pub fn snapshot() -> crate::Result<MemSnapshot> {
        let mut st: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
        st.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
        if unsafe { GlobalMemoryStatusEx(&mut st) } == 0 {
            return Err(crate::Error::Memory("memory.readFailed".into()));
        }
        Ok(MemSnapshot { total: st.ullTotalPhys, available: st.ullAvailPhys, load_percent: st.dwMemoryLoad.min(100) as u8 })
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// Liga um privilégio que o token já tem (desligado por padrão).
    /// `false` se a conta não o possui — é a GUI de um usuário comum.
    fn enable_privilege(name: &str) -> bool {
        unsafe {
            let mut token: HANDLE = std::ptr::null_mut();
            if OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, &mut token) == 0 {
                return false;
            }
            let mut luid = LUID { LowPart: 0, HighPart: 0 };
            let n = wide(name);
            let ok = if LookupPrivilegeValueW(std::ptr::null(), n.as_ptr(), &mut luid) == 0 {
                false
            } else {
                let tp = TOKEN_PRIVILEGES { PrivilegeCount: 1, Privileges: [LUID_AND_ATTRIBUTES { Luid: luid, Attributes: SE_PRIVILEGE_ENABLED }] };
                // Retorna sucesso mesmo sem atribuir: o que diz é o GetLastError.
                AdjustTokenPrivileges(token, 0, &tp, 0, std::ptr::null_mut(), std::ptr::null_mut()) != 0 && GetLastError() != ERROR_NOT_ALL_ASSIGNED
            };
            CloseHandle(token);
            ok
        }
    }

    fn exe_name(e: &PROCESSENTRY32W) -> String {
        let len = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
        String::from_utf16_lossy(&e.szExeFile[..len])
    }

    fn trim_working_sets(excluded: &[String], report: &mut CleanReport) {
        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snap == INVALID_HANDLE_VALUE {
                report.errors.push(format!("memory.workingSetsFailed|{}", GetLastError()));
                return;
            }
            let mut e: PROCESSENTRY32W = std::mem::zeroed();
            e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
            let mut more = Process32FirstW(snap, &mut e) != 0;
            while more {
                let pid = e.th32ProcessID;
                // 0 = ocioso, 4 = System: não têm working set de usuário.
                if pid > 4 {
                    if is_excluded(&exe_name(&e), excluded) {
                        report.excluded += 1;
                    } else {
                        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SET_QUOTA, 0, pid);
                        if h.is_null() {
                            report.inaccessible += 1;
                        } else {
                            if K32EmptyWorkingSet(h) != 0 { report.trimmed += 1 } else { report.inaccessible += 1 }
                            CloseHandle(h);
                        }
                    }
                }
                more = Process32NextW(snap, &mut e) != 0;
            }
            CloseHandle(snap);
            report.steps_ok += 1;
        }
    }

    fn list_command(cmd: u32, code: &str, report: &mut CleanReport) {
        let mut c = cmd;
        let status = unsafe { NtSetSystemInformation(SYSTEM_MEMORY_LIST_INFORMATION, &mut c as *mut u32 as *mut c_void, 4) };
        push_status(status, code, report);
    }

    fn push_status(status: i32, code: &str, report: &mut CleanReport) {
        if status >= 0 {
            report.steps_ok += 1;
        } else if status == STATUS_PRIVILEGE_NOT_HELD {
            report.errors.push("memory.needsService".into());
        } else {
            report.errors.push(format!("{code}|0x{:08X}", status as u32));
        }
    }

    pub fn clean(opts: &CleanOptions) -> CleanReport {
        let mut report = CleanReport::default();
        // Abrir processos de outras contas (o serviço é LocalSystem).
        enable_privilege("SeDebugPrivilege");
        enable_privilege("SeIncreaseQuotaPrivilege");
        let lists = opts.flush_modified || opts.purge_standby || opts.combine_pages;
        if lists && !enable_privilege("SeProfileSingleProcessPrivilege") {
            report.errors.push("memory.needsService".into());
        }
        if opts.empty_working_sets {
            trim_working_sets(&opts.excluded, &mut report);
        }
        let privileged = !report.errors.iter().any(|e| e == "memory.needsService");
        // Modificada antes da standby: o que é gravado em disco cai na
        // standby e sai no passo seguinte.
        if privileged && opts.flush_modified {
            list_command(MEMORY_FLUSH_MODIFIED_LIST, "memory.modifiedFailed", &mut report);
        }
        if privileged && opts.purge_standby {
            list_command(MEMORY_PURGE_STANDBY_LIST, "memory.standbyFailed", &mut report);
        }
        if privileged && opts.combine_pages {
            let mut info = MemoryCombineInformationEx { handle: std::ptr::null_mut(), pages_combined: 0, flags: 0 };
            let status = unsafe {
                NtSetSystemInformation(SYSTEM_COMBINE_PHYSICAL_MEMORY_INFORMATION, &mut info as *mut _ as *mut c_void, std::mem::size_of::<MemoryCombineInformationEx>() as u32)
            };
            push_status(status, "memory.combineFailed", &mut report);
        }
        report.errors.dedup();
        report
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nome_de_processo_casa_com_ou_sem_exe_e_caminho() {
        let list = vec!["Chrome".to_string(), "C:\\Tools\\sqlservr.exe".into(), "  ".into()];
        assert!(is_excluded("chrome.exe", &list));
        assert!(is_excluded("CHROME.EXE", &list));
        assert!(is_excluded("sqlservr.exe", &list));
        assert!(!is_excluded("chromedriver.exe", &list));
        assert!(!is_excluded("", &list), "lista com item em branco não exclui o nome vazio");
    }

    #[test]
    fn meminfo_vira_total_disponivel_e_uso() {
        let s = parse_meminfo("MemTotal:       16000000 kB\nMemFree:  100 kB\nMemAvailable:    4000000 kB\n").unwrap();
        assert_eq!(s.total, 16_000_000 * 1024);
        assert_eq!(s.available, 4_000_000 * 1024);
        assert_eq!(s.load_percent, 75);
        assert!(parse_meminfo("MemTotal: 1 kB\n").is_none());
    }

    #[test]
    fn uso_arredonda_e_nao_passa_de_100() {
        assert_eq!(MemSnapshot::from_bytes(0, 0).load_percent, 0);
        assert_eq!(MemSnapshot::from_bytes(1000, 1001).load_percent, 0);
        assert_eq!(MemSnapshot::from_bytes(1000, 0).load_percent, 100);
        assert_eq!(MemSnapshot::from_bytes(1000, 154).load_percent, 85);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn leitura_real_no_linux() {
        let s = snapshot().unwrap();
        assert!(s.total > 0 && s.available <= s.total);
    }

    #[cfg(not(windows))]
    #[test]
    fn fora_do_windows_a_limpeza_e_recusada_sem_tocar_em_nada() {
        let r = SystemCleaner.clean(&CleanOptions { empty_working_sets: true, purge_standby: true, ..Default::default() });
        assert_eq!(r.errors, vec!["memory.unsupported".to_string()]);
        assert_eq!(r.trimmed, 0);
    }
}
