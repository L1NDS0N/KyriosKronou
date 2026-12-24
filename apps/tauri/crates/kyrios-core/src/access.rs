//! Quem pode mexer na pasta de dados (`%ProgramData%\KyriosChronos`).
//!
//! A herança padrão de `C:\ProgramData` falha dos dois lados:
//!
//! - o que o serviço (LocalSystem) cria, a conta comum só lê. Com o serviço de
//!   pé antes da janela, o `-shm` do SQLite nasce dele e nem a janela nem a CLI
//!   abrem o banco — nem para listar;
//! - quem cria a pasta primeiro é dono dela, e qualquer conta da máquina lê o
//!   que há dentro. O serviço executa como SYSTEM o que está no banco, e as
//!   senhas são cifradas com a chave da MÁQUINA (DPAPI): qualquer conta que
//!   leia o arquivo as decifra.
//!
//! Aqui a pasta passa a ser de Administradores e SYSTEM, mais as contas
//! liberadas uma a uma (quem instalou o serviço; outras por `grant-access`).
//! Liberar uma conta é dar a ela o que o serviço pode fazer: só um
//! administrador libera, e nunca um grupo.
//!
//! A decisão (quem entra, qual descritor) é pura e testada em qualquer SO.

use std::path::{Path, PathBuf};

use crate::trusted::Security;

const ADMINS: &str = "S-1-5-32-544";
const SYSTEM: &str = "S-1-5-18";
/// Modificar: ler, gravar, criar e apagar; não muda ACL nem dono.
const MODIFY: u32 = 0x1301bf;
const FILE_WRITE_DATA: u32 = 0x2;

/// Conta de pessoa (local, domínio ou Entra ID). Grupos embutidos como
/// Usuários ou Todos não passam: seriam o buraco que isto fecha.
pub fn is_account_sid(sid: &str) -> bool {
    let account = sid.strip_prefix("S-1-5-21-").or_else(|| sid.strip_prefix("S-1-12-1-"));
    account.is_some_and(|r| r.split('-').count() == 4 && r.split('-').all(|p| p.parse::<u32>().is_ok()))
}

/// Contas já liberadas. Só vale o que um administrador gravou: numa pasta cujo
/// dono é uma conta comum, a lista foi escrita por ela.
pub fn granted(sec: &Security) -> Vec<String> {
    if sec.owner != ADMINS && sec.owner != SYSTEM {
        return vec![];
    }
    let mut out: Vec<String> = vec![];
    for a in sec.dacl.iter().flatten() {
        if a.allow && !a.unknown && a.mask & FILE_WRITE_DATA != 0 && is_account_sid(&a.sid) && !out.contains(&a.sid) {
            out.push(a.sid.clone());
        }
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Não herda de `C:\ProgramData`.
    Root,
    Dir,
    File,
}

/// Descritor em SDDL. Os filhos saem marcados como herdados (`ID`): quem mexer
/// depois na pasta pelo Explorer ou pelo `icacls` vê a árvore se comportar.
pub fn sddl(users: &[String], kind: Kind) -> String {
    let (control, flags) = match kind {
        Kind::Root => ("PAI", "OICI"),
        Kind::Dir => ("AI", "OICIID"),
        Kind::File => ("AI", "ID"),
    };
    let mut s = format!("O:BAD:{control}(A;{flags};FA;;;SY)(A;{flags};FA;;;BA)");
    for u in users.iter().filter(|u| is_account_sid(u)) {
        s += &format!("(A;{flags};0x{MODIFY:x};;;{u})");
    }
    s
}

#[derive(Debug, Default)]
pub struct Locked {
    pub users: Vec<String>,
    pub changed: usize,
    /// Item que não deu para trancar, e por quê.
    pub failed: Vec<(PathBuf, String)>,
}

/// Tranca a pasta de dados da máquina e libera `user` (SID), mantendo quem já
/// estava liberado. Exige administrador.
///
/// O caminho vem da API do Windows, não de `KYRIOS_DATA_DIR`/`ProgramData`: o
/// processo elevado herda o ambiente da conta comum, que apontaria a troca de
/// ACL para qualquer pasta do sistema.
pub fn lock_data_dir(user: Option<&str>) -> std::io::Result<Locked> {
    lock(&crate::trusted::program_data().join(crate::paths::APP_DIR), user)
}

pub fn lock(dir: &Path, user: Option<&str>) -> std::io::Result<Locked> {
    if let Some(u) = user.filter(|u| !is_account_sid(u)) {
        return Err(std::io::Error::other(format!("not a user account: {u}")));
    }
    #[cfg(windows)]
    {
        win::lock(dir, user)
    }
    #[cfg(not(windows))]
    {
        let _ = dir;
        Err(std::io::Error::other("unsupported"))
    }
}

/// SID da conta deste processo.
pub fn current_user() -> Option<String> {
    #[cfg(windows)]
    {
        win::current_user().ok()
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// O banco existe, mas esta conta não pode gravar nele? Conferido antes de
/// abrir: o SQLite cairia para somente leitura e o erro viria depois, em
/// outro lugar e sem dizer a causa.
pub fn denied(db: &Path) -> bool {
    ["", "-wal", "-shm"].iter().any(|suffix| {
        let mut p = db.as_os_str().to_os_string();
        p.push(suffix);
        matches!(std::fs::OpenOptions::new().read(true).write(true).open(p), Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied)
    })
}

#[cfg(windows)]
mod win {
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use std::path::Path;

    use windows_sys::Win32::Foundation::{CloseHandle, LocalFree, HANDLE};
    use windows_sys::Win32::Security::Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1};
    use windows_sys::Win32::Security::{
        AdjustTokenPrivileges, GetTokenInformation, LookupPrivilegeValueW, SetKernelObjectSecurity, TokenUser, DACL_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION, SE_PRIVILEGE_ENABLED, TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES,
        TOKEN_QUERY, TOKEN_USER,
    };
    use windows_sys::Win32::Storage::FileSystem::{GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT};
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    use super::{granted, sddl, Kind, Locked};
    use crate::trusted;

    const FILE_READ_ATTRIBUTES: u32 = 0x80;
    const READ_CONTROL: u32 = 0x2_0000;
    const WRITE_DAC: u32 = 0x4_0000;
    const WRITE_OWNER: u32 = 0x8_0000;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;

    fn wide(s: &str) -> Vec<u16> {
        std::ffi::OsStr::new(s).encode_wide().chain(Some(0)).collect()
    }

    struct Token(HANDLE);
    impl Token {
        fn open(access: u32) -> std::io::Result<Self> {
            let mut h: HANDLE = std::ptr::null_mut();
            if unsafe { OpenProcessToken(GetCurrentProcess(), access, &mut h) } == 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(Token(h))
        }
    }
    impl Drop for Token {
        fn drop(&mut self) {
            unsafe { CloseHandle(self.0) };
        }
    }

    pub fn current_user() -> std::io::Result<String> {
        let token = Token::open(TOKEN_QUERY)?;
        // u64: o TOKEN_USER começa com ponteiro e precisa do alinhamento.
        let mut buf = [0u64; 32];
        let mut len = 0;
        unsafe {
            if GetTokenInformation(token.0, TokenUser, buf.as_mut_ptr().cast(), std::mem::size_of_val(&buf) as u32, &mut len) == 0 {
                return Err(std::io::Error::last_os_error());
            }
            trusted::sid_string((*buf.as_ptr().cast::<TOKEN_USER>()).User.Sid)
        }
    }

    /// Um administrador tem estes privilégios, mas desligados. Com eles, um
    /// arquivo cuja ACL barra até administradores também é trancado.
    fn enable_privileges() {
        let Ok(token) = Token::open(TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY) else { return };
        for name in ["SeBackupPrivilege", "SeRestorePrivilege", "SeTakeOwnershipPrivilege"] {
            unsafe {
                let mut tp: TOKEN_PRIVILEGES = std::mem::zeroed();
                tp.PrivilegeCount = 1;
                tp.Privileges[0].Attributes = SE_PRIVILEGE_ENABLED;
                if LookupPrivilegeValueW(std::ptr::null(), wide(name).as_ptr(), &mut tp.Privileges[0].Luid) != 0 {
                    AdjustTokenPrivileges(token.0, 0, &tp, 0, std::ptr::null_mut(), std::ptr::null_mut());
                }
            }
        }
    }

    struct Descriptor(*mut core::ffi::c_void);
    impl Descriptor {
        fn parse(text: &str) -> std::io::Result<Self> {
            let mut sd = std::ptr::null_mut();
            if unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(wide(text).as_ptr(), SDDL_REVISION_1, &mut sd, std::ptr::null_mut()) } == 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(Descriptor(sd))
        }
    }
    impl Drop for Descriptor {
        fn drop(&mut self) {
            unsafe { LocalFree(self.0) };
        }
    }

    /// Aplica pelo HANDLE do próprio objeto, aberto sem seguir link: uma
    /// junção plantada na pasta levaria a troca de ACL para fora dela.
    /// `None` = link ou arquivo com mais de um nome; não é nosso, não se toca.
    fn apply(p: &Path, root: bool, sds: &[Descriptor; 3]) -> std::io::Result<Option<bool>> {
        let f = std::fs::OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES | READ_CONTROL | WRITE_DAC | WRITE_OWNER)
            .share_mode(7)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(p)?;
        let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
        if unsafe { GetFileInformationByHandle(f.as_raw_handle() as HANDLE, &mut info) } == 0 {
            return Err(std::io::Error::last_os_error());
        }
        let is_dir = f.metadata()?.is_dir();
        if info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 || (!is_dir && info.nNumberOfLinks > 1) {
            return Ok(None);
        }
        let sd = &sds[if root { Kind::Root } else if is_dir { Kind::Dir } else { Kind::File } as usize];
        if unsafe { SetKernelObjectSecurity(f.as_raw_handle() as HANDLE, OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION, sd.0) } == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(Some(is_dir))
    }

    pub fn lock(dir: &Path, user: Option<&str>) -> std::io::Result<Locked> {
        std::fs::create_dir_all(dir)?;
        let mut users = granted(&trusted::read(dir)?);
        if let Some(u) = user.filter(|u| !users.iter().any(|x| x == u)) {
            users.push(u.to_string());
        }
        enable_privileges();
        let sds = [Descriptor::parse(&sddl(&users, Kind::Root))?, Descriptor::parse(&sddl(&users, Kind::Dir))?, Descriptor::parse(&sddl(&users, Kind::File))?];
        // A raiz primeiro: trancada, ninguém de fora troca o que vem depois.
        if apply(dir, true, &sds)? != Some(true) {
            return Err(std::io::Error::other(format!("{}: not a regular folder", dir.display())));
        }
        let mut out = Locked { users, changed: 1, failed: vec![] };
        let mut stack = vec![dir.to_path_buf()];
        while let Some(d) = stack.pop() {
            let entries = match std::fs::read_dir(&d) {
                Ok(e) => e,
                Err(e) => {
                    out.failed.push((d, e.to_string()));
                    continue;
                }
            };
            for p in entries.flatten().map(|e| e.path()) {
                match apply(&p, false, &sds) {
                    Ok(Some(is_dir)) => {
                        out.changed += 1;
                        if is_dir {
                            stack.push(p);
                        }
                    }
                    Ok(None) => out.failed.push((p, "link".into())),
                    // O `-wal` some quando o último processo fecha o banco.
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => out.failed.push((p, e.to_string())),
                }
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::trusted::Ace;

    const ANA: &str = "S-1-5-21-1111-2222-3333-1001";
    const BIA: &str = "S-1-12-1-11-22-33-44";

    fn ace(sid: &str, mask: u32) -> Ace {
        Ace { allow: true, unknown: false, inherit_only: false, mask, sid: sid.into() }
    }

    #[test]
    fn so_conta_de_pessoa_e_liberada() {
        assert!(is_account_sid(ANA) && is_account_sid(BIA));
        for bad in ["S-1-1-0", "S-1-5-11", "S-1-5-32-545", "S-1-5-18", "S-1-5-21-1-2", "S-1-5-21-1-2-3-x", "S-1-5-21-1-2-3-4)(A;;FA;;;WD", ""] {
            assert!(!is_account_sid(bad), "{bad}");
            assert!(lock(Path::new("/nao/existe"), Some(bad)).is_err());
        }
    }

    #[test]
    fn descritor_so_tem_admins_system_e_as_contas() {
        let users = vec![ANA.to_string(), "S-1-1-0".into()];
        assert_eq!(sddl(&users, Kind::Root), format!("O:BAD:PAI(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;0x1301bf;;;{ANA})"));
        assert_eq!(sddl(&users, Kind::Dir), format!("O:BAD:AI(A;OICIID;FA;;;SY)(A;OICIID;FA;;;BA)(A;OICIID;0x1301bf;;;{ANA})"));
        assert_eq!(sddl(&[], Kind::File), "O:BAD:AI(A;ID;FA;;;SY)(A;ID;FA;;;BA)");
    }

    /// Reinstalar o serviço não pode tirar o acesso de quem já tinha — nem dar
    /// a quem criou a pasta por conta própria antes da instalação.
    #[test]
    fn mantem_quem_um_administrador_liberou() {
        let dacl = Some(vec![ace(SYSTEM, 0x1f01ff), ace("S-1-5-32-545", 0x1200a9), ace(ANA, MODIFY), ace(BIA, 0x1200a9), ace(ANA, MODIFY)]);
        let sec = |owner: &str| Security { owner: owner.into(), dacl: dacl.clone(), reparse_point: false };
        assert_eq!(granted(&sec(ADMINS)), vec![ANA], "BIA só lê: não estava liberada");
        assert_eq!(granted(&sec(SYSTEM)), vec![ANA]);
        assert!(granted(&sec(ANA)).is_empty(), "a dona da pasta escreveu a própria lista");
        assert!(granted(&Security { dacl: None, ..sec(ADMINS) }).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn banco_sem_permissao_e_reconhecido() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let db = d.path().join("kyrios.db");
        assert!(!denied(&db), "banco que ainda não existe");
        std::fs::write(&db, b"").unwrap();
        assert!(!denied(&db));
        let shm = d.path().join("kyrios.db-shm");
        std::fs::write(&shm, b"").unwrap();
        std::fs::set_permissions(&shm, std::fs::Permissions::from_mode(0o444)).unwrap();
        if std::fs::OpenOptions::new().write(true).open(&shm).is_err() {
            assert!(denied(&db)); // root grava mesmo assim
        }
    }

    /// Contra o sistema de arquivos de verdade: tranca a árvore, mantém quem já
    /// estava e não segue junção para fora.
    #[cfg(windows)]
    #[test]
    fn tranca_a_arvore() {
        let me = current_user().unwrap();
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("KyriosChronos");
        std::fs::create_dir_all(root.join("logs")).unwrap();
        std::fs::write(root.join("logs/a.jsonl"), b"x").unwrap();
        // Na pasta temporária quem testa já entra com a própria conta, que
        // contaria como liberada. Parte do que há em `C:\ProgramData`.
        let o = std::process::Command::new("icacls").arg(&root).args(["/inheritance:r", "/remove:g", &format!("*{me}"), "/grant", "*S-1-5-32-544:(OI)(CI)F"]).output().unwrap();
        assert!(o.status.success(), "{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
        let before = crate::trusted::read(&root).unwrap();
        assert!(granted(&before).is_empty(), "{before:?}");
        let r = match lock(&root, Some(ANA)) {
            Ok(r) => r,
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => return, // sem elevação
            Err(e) if e.raw_os_error() == Some(1307) => return,                   // ERROR_INVALID_OWNER: idem
            Err(e) => panic!("{e}"),
        };
        assert_eq!((r.changed, r.failed.len()), (3, 0), "{:?} ({me})", r.failed);
        for p in [root.clone(), root.join("logs"), root.join("logs/a.jsonl")] {
            let sec = crate::trusted::read(&p).unwrap();
            assert_eq!(sec.owner, ADMINS, "{}", p.display());
            assert_eq!(granted(&sec), vec![ANA], "{}", p.display());
            assert_eq!(sec.dacl.unwrap().len(), 3, "{}: ninguém mais", p.display());
        }
        assert_eq!(lock(&root, Some(BIA)).unwrap().users, vec![ANA, BIA]);
    }
}
