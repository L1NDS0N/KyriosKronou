//! Executável que um processo ELEVADO pode rodar.
//!
//! O processo aberto pelo UAC (`syncthing-install`, `nssm`) herda o ambiente
//! do usuário comum — `PATH`, `ProgramData`, `KYRIOS_NSSM` vêm do registro
//! dele — e muitas pastas de "instalação" são graváveis por qualquer um (uma
//! pasta criada em `C:\` herda Modificar para Usuários Autenticados; quem cria
//! `C:\ProgramData\chocolatey` antes do admin é dono dela). Executável achado
//! num desses lugares roda com a maior elevação da máquina com o código de
//! quem o plantou.
//!
//! Regra: no processo elevado nunca se procura no `PATH`, e só se executa um
//! arquivo cujo dono seja Administradores/SYSTEM/TrustedInstaller e que nem
//! ele nem a pasta onde está (DLLs ao lado do exe também carregam) possam ser
//! alterados por outra conta. Das pastas acima basta que ninguém mais consiga
//! renomear ou trocar o que há dentro (apagar filho, mudar ACL/dono): criar
//! pasta nova em `C:\` ou `C:\ProgramData` é permitido a todos e é inofensivo.
//! Ponto de reparo (link simbólico, junção) em qualquer nível é recusado: o
//! dono do link troca o alvo depois da conferência.

use std::path::{Path, PathBuf};

/// Administradores, SYSTEM, TrustedInstaller e OWNER RIGHTS (vale o dono, que
/// já foi conferido).
const TRUSTED_SIDS: &[&str] = &["S-1-5-32-544", "S-1-5-18", "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464", "S-1-3-4"];

const FILE_WRITE_DATA: u32 = 0x2; // = adicionar arquivo, em pasta
const FILE_APPEND_DATA: u32 = 0x4; // = adicionar subpasta
const FILE_DELETE_CHILD: u32 = 0x40;
const DELETE: u32 = 0x1_0000;
const WRITE_DAC: u32 = 0x4_0000;
const WRITE_OWNER: u32 = 0x8_0000;
const GENERIC_ALL: u32 = 0x1000_0000;
const GENERIC_WRITE: u32 = 0x4000_0000;

/// O executável e a pasta dele: nada de escrever, apagar, mudar ACL ou dono.
const STRICT_DENY: u32 = FILE_WRITE_DATA | FILE_APPEND_DATA | FILE_DELETE_CHILD | DELETE | WRITE_DAC | WRITE_OWNER | GENERIC_ALL | GENERIC_WRITE;
/// Pastas acima: criar ao lado tudo bem; trocar ou renomear o que existe, não.
const ANCESTOR_DENY: u32 = FILE_DELETE_CHILD | DELETE | WRITE_DAC | WRITE_OWNER | GENERIC_ALL;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Strict,
    Ancestor,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ace {
    /// ACCESS_ALLOWED_ACE_TYPE. Negações não concedem nada e são ignoradas.
    pub allow: bool,
    /// Tipo que não sabemos ler (objeto, callback): recusado se puder conceder.
    pub unknown: bool,
    /// INHERIT_ONLY_ACE: só vale para quem for criado dentro, não para o objeto.
    pub inherit_only: bool,
    pub mask: u32,
    pub sid: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Security {
    pub owner: String,
    /// `None` = DACL nula (acesso total a todos).
    pub dacl: Option<Vec<Ace>>,
    pub reparse_point: bool,
}

fn trusted(sid: &str) -> bool {
    TRUSTED_SIDS.iter().any(|t| t.eq_ignore_ascii_case(sid))
}

/// A decisão, separada da leitura do Windows para ser testada em qualquer SO.
pub fn evaluate(sec: &Security, level: Level) -> std::result::Result<(), String> {
    if sec.reparse_point {
        return Err("reparsePoint".into());
    }
    if !trusted(&sec.owner) {
        return Err(format!("owner {}", sec.owner));
    }
    let Some(dacl) = &sec.dacl else { return Err("nullDacl".into()) };
    let deny = if level == Level::Strict { STRICT_DENY } else { ANCESTOR_DENY };
    for ace in dacl.iter().filter(|a| !a.inherit_only) {
        if ace.unknown {
            return Err("unknownAce".into());
        }
        if ace.allow && ace.mask & deny != 0 && !trusted(&ace.sid) {
            return Err(format!("writable by {}", ace.sid));
        }
    }
    Ok(())
}

/// Confere `exe`, a pasta dele (estritos) e as pastas acima. `Err` diz o
/// caminho e o motivo (vai para o log e para a mensagem de erro).
pub fn check_exe(exe: &Path) -> std::result::Result<(), String> {
    check(exe, 2)
}

/// Pasta onde algo será instalado e executado: ela estrita, as de cima não.
pub fn check_dir(dir: &Path) -> std::result::Result<(), String> {
    check(dir, 1)
}

fn check(path: &Path, strict: usize) -> std::result::Result<(), String> {
    if !path.is_absolute() {
        return Err(format!("{}: relative path", path.display()));
    }
    for (i, p) in path.ancestors().enumerate() {
        if p.as_os_str().is_empty() {
            break;
        }
        let level = if i < strict { Level::Strict } else { Level::Ancestor };
        let sec = read(p).map_err(|e| format!("{}: {e}", p.display()))?;
        evaluate(&sec, level).map_err(|why| format!("{}: {why}", p.display()))?;
    }
    Ok(())
}

/// `%ProgramData%` pela API, não pela variável: o ambiente do processo
/// elevado é o do usuário comum.
pub fn program_data() -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(p) = win::known_program_data() {
            return p;
        }
    }
    PathBuf::from(r"C:\ProgramData")
}

/// `powershell.exe` da pasta do sistema, nunca do `PATH`.
pub fn powershell() -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(sys) = win::system_dir() {
            return sys.join(r"WindowsPowerShell\v1.0\powershell.exe");
        }
    }
    PathBuf::from(r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe")
}

#[cfg(not(windows))]
pub(crate) fn read(_p: &Path) -> std::io::Result<Security> {
    // Fora do Windows não há processo elevado pelo UAC; nada roda por aqui
    // (o instalador e o NSSM recusam antes).
    Err(std::io::Error::other("unsupported"))
}

#[cfg(windows)]
pub use win::sid_string;

#[cfg(windows)]
pub(crate) fn read(p: &Path) -> std::io::Result<Security> {
    win::read(p)
}

#[cfg(windows)]
mod win {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::os::windows::fs::MetadataExt;
    use std::path::{Path, PathBuf};

    use windows_sys::Win32::Foundation::{LocalFree, ERROR_SUCCESS};
    use windows_sys::Win32::Security::Authorization::{ConvertSidToStringSidW, GetNamedSecurityInfoW, SE_FILE_OBJECT};
    use windows_sys::Win32::Security::{GetAce, ACCESS_ALLOWED_ACE, ACE_HEADER, ACL, DACL_SECURITY_INFORMATION, INHERIT_ONLY_ACE, OWNER_SECURITY_INFORMATION, PSID};

    use super::{Ace, Security};

    const ACCESS_ALLOWED_ACE_TYPE: u8 = 0;
    const ACCESS_DENIED_ACE_TYPE: u8 = 1;
    const SYSTEM_AUDIT_ACE_TYPE: u8 = 2;
    const SYSTEM_MANDATORY_LABEL_ACE_TYPE: u8 = 0x11;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;

    fn wide(p: &Path) -> Vec<u16> {
        p.as_os_str().encode_wide().chain(std::iter::once(0)).collect()
    }

    unsafe fn from_wide(ptr: *const u16) -> String {
        let mut len = 0;
        while *ptr.add(len) != 0 {
            len += 1;
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len))
    }

    /// SID em texto (`S-1-5-...`).
    ///
    /// # Safety
    /// `sid` precisa apontar para um SID válido.
    pub unsafe fn sid_string(sid: PSID) -> std::io::Result<String> {
        let mut out: *mut u16 = std::ptr::null_mut();
        if ConvertSidToStringSidW(sid, &mut out) == 0 {
            return Err(std::io::Error::last_os_error());
        }
        let s = from_wide(out);
        LocalFree(out as _);
        Ok(s)
    }

    pub fn read(p: &Path) -> std::io::Result<Security> {
        let reparse_point = std::fs::symlink_metadata(p)?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0;
        let name = wide(p);
        let mut owner: PSID = std::ptr::null_mut();
        let mut dacl: *mut ACL = std::ptr::null_mut();
        let mut sd: *mut core::ffi::c_void = std::ptr::null_mut();
        unsafe {
            let rc = GetNamedSecurityInfoW(name.as_ptr(), SE_FILE_OBJECT, OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION, &mut owner, std::ptr::null_mut(), &mut dacl, std::ptr::null_mut(), &mut sd);
            if rc != ERROR_SUCCESS {
                return Err(std::io::Error::from_raw_os_error(rc as i32));
            }
            let result = (|| {
                let owner = sid_string(owner)?;
                let dacl = if dacl.is_null() {
                    None
                } else {
                    let mut aces = Vec::new();
                    for i in 0..(*dacl).AceCount as u32 {
                        let mut ace: *mut core::ffi::c_void = std::ptr::null_mut();
                        if GetAce(dacl, i, &mut ace) == 0 {
                            return Err(std::io::Error::last_os_error());
                        }
                        let header = &*(ace as *const ACE_HEADER);
                        let inherit_only = header.AceFlags as u32 & INHERIT_ONLY_ACE != 0;
                        match header.AceType {
                            // Mesmo layout: cabeçalho, máscara, SID.
                            t @ (ACCESS_ALLOWED_ACE_TYPE | ACCESS_DENIED_ACE_TYPE) => {
                                let a = ace as *const ACCESS_ALLOWED_ACE;
                                let sid = std::ptr::addr_of!((*a).SidStart) as PSID;
                                aces.push(Ace { allow: t == ACCESS_ALLOWED_ACE_TYPE, unknown: false, inherit_only, mask: (*a).Mask, sid: sid_string(sid)? });
                            }
                            SYSTEM_AUDIT_ACE_TYPE | SYSTEM_MANDATORY_LABEL_ACE_TYPE => {}
                            _ => aces.push(Ace { allow: false, unknown: true, inherit_only, mask: 0, sid: String::new() }),
                        }
                    }
                    Some(aces)
                };
                Ok(Security { owner, dacl, reparse_point })
            })();
            LocalFree(sd as _);
            result
        }
    }

    pub fn known_program_data() -> Option<PathBuf> {
        use windows_sys::Win32::System::Com::CoTaskMemFree;
        use windows_sys::Win32::UI::Shell::{FOLDERID_ProgramData, SHGetKnownFolderPath};
        let mut out: *mut u16 = std::ptr::null_mut();
        unsafe {
            let hr = SHGetKnownFolderPath(&FOLDERID_ProgramData, 0, std::ptr::null_mut(), &mut out);
            let path = (hr >= 0 && !out.is_null()).then(|| PathBuf::from(from_wide(out)));
            CoTaskMemFree(out as _);
            path
        }
    }

    pub fn system_dir() -> Option<PathBuf> {
        use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
        let mut buf = [0u16; 512];
        let n = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
        (n > 0 && n < buf.len()).then(|| PathBuf::from(std::ffi::OsString::from_wide(&buf[..n])))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ADMINS: &str = "S-1-5-32-544";
    const USERS: &str = "S-1-5-32-545";
    const AUTH_USERS: &str = "S-1-5-11";
    const READ_EXEC: u32 = 0x1200a9;

    fn ace(sid: &str, mask: u32) -> Ace {
        Ace { allow: true, unknown: false, inherit_only: false, mask, sid: sid.into() }
    }
    fn sec(owner: &str, aces: Vec<Ace>) -> Security {
        Security { owner: owner.into(), dacl: Some(aces), reparse_point: false }
    }

    /// Como o Chocolatey deixa a pasta dele: admin total, usuários só leem.
    #[test]
    fn pasta_do_chocolatey_trancada_passa() {
        let s = sec(ADMINS, vec![ace(ADMINS, 0x1f01ff), ace("S-1-5-18", 0x1f01ff), ace(USERS, READ_EXEC)]);
        assert_eq!(evaluate(&s, Level::Strict), Ok(()));
    }

    #[test]
    fn plantado_por_usuario_comum_e_recusado() {
        // Dono é o usuário que criou a pasta antes do admin.
        let s = sec("S-1-5-21-1-2-3-1001", vec![ace(ADMINS, 0x1f01ff)]);
        assert!(evaluate(&s, Level::Strict).unwrap_err().starts_with("owner"));
        // Pasta em C:\ herda Modificar para Usuários Autenticados.
        let s = sec(ADMINS, vec![ace(ADMINS, 0x1f01ff), ace(AUTH_USERS, 0x1301bf)]);
        assert_eq!(evaluate(&s, Level::Strict).unwrap_err(), format!("writable by {AUTH_USERS}"));
        assert!(evaluate(&Security { dacl: None, ..sec(ADMINS, vec![]) }, Level::Strict).is_err(), "DACL nula");
        assert!(evaluate(&Security { reparse_point: true, ..sec(ADMINS, vec![]) }, Level::Strict).is_err(), "junção");
        let s = sec(ADMINS, vec![Ace { allow: false, unknown: true, inherit_only: false, mask: 0, sid: String::new() }]);
        assert!(evaluate(&s, Level::Strict).is_err(), "ACE que não sabemos ler");
    }

    /// `C:\ProgramData`: todos criam pasta nova (ok acima do exe, não ao lado
    /// dele); ninguém mais apaga/renomeia o que existe.
    #[test]
    fn criar_ao_lado_so_vale_nas_pastas_de_cima() {
        let pd = sec("S-1-5-18", vec![
            ace(ADMINS, 0x1f01ff),
            ace(USERS, READ_EXEC),
            ace(USERS, FILE_WRITE_DATA | FILE_APPEND_DATA),
            Ace { inherit_only: true, ..ace("S-1-3-0", GENERIC_ALL) },
        ]);
        assert_eq!(evaluate(&pd, Level::Ancestor), Ok(()));
        assert!(evaluate(&pd, Level::Strict).is_err(), "na pasta do exe, plantar DLL ao lado");
        let renomeia = sec("S-1-5-18", vec![ace(USERS, FILE_DELETE_CHILD)]);
        assert!(evaluate(&renomeia, Level::Ancestor).is_err());
        // Negação não concede nada.
        let nega = sec(ADMINS, vec![Ace { allow: false, ..ace(USERS, GENERIC_ALL) }]);
        assert_eq!(evaluate(&nega, Level::Strict), Ok(()));
    }

    #[cfg(not(windows))]
    #[test]
    fn fora_do_windows_nada_e_confiavel() {
        assert!(check_exe(Path::new("/usr/bin/env")).is_err());
        assert!(check_dir(Path::new("/usr")).is_err());
        assert!(check_exe(Path::new("relativo.exe")).is_err());
    }
}
