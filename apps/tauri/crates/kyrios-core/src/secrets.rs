//! Senhas guardadas no banco, cifradas.
//!
//! O Electron gravava a senha do MySQL/SQL Server em texto puro no
//! `backup-profiles.json`, e `%ProgramData%` é legível por qualquer usuário da
//! máquina por padrão. Aqui ela vai cifrada com DPAPI em **escopo de máquina**:
//! GUI (usuário) e serviço (LocalSystem) precisam abrir o mesmo segredo, e a
//! chave de usuário do DPAPI é diferente para cada um.
//!
//! Escopo de máquina protege contra o arquivo copiado para outro computador e
//! contra quem lê o disco/backup do banco, não contra um processo rodando nesta
//! mesma máquina — esse limite é do DPAPI.
//!
//! Formato: `dpapi:<base64>`. Fora do Windows (só desenvolvimento/testes) não há
//! DPAPI e o valor vai como `plain:<base64>`, marcado como tal.

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;

use crate::{Error, Result};

pub fn protect(secret: &str) -> Result<String> {
    if secret.is_empty() {
        return Ok(String::new());
    }
    #[cfg(windows)]
    {
        Ok(format!("dpapi:{}", B64.encode(dpapi::protect(secret.as_bytes())?)))
    }
    #[cfg(not(windows))]
    {
        Ok(format!("plain:{}", B64.encode(secret.as_bytes())))
    }
}

pub fn unprotect(stored: &str) -> Result<String> {
    if stored.is_empty() {
        return Ok(String::new());
    }
    let bad = || Error::Secret(stored.chars().take(6).collect());
    let (scheme, data) = stored.split_once(':').ok_or_else(bad)?;
    let bytes = B64.decode(data).map_err(|_| bad())?;
    let plain = match scheme {
        #[cfg(windows)]
        "dpapi" => dpapi::unprotect(&bytes)?,
        "plain" => bytes,
        _ => return Err(bad()),
    };
    String::from_utf8(plain).map_err(|_| bad())
}

#[cfg(windows)]
mod dpapi {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CryptProtectData, CryptUnprotectData, CRYPTPROTECT_LOCAL_MACHINE, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    use crate::{Error, Result};

    fn call(input: &[u8], protect: bool) -> Result<Vec<u8>> {
        let mut inp = CRYPT_INTEGER_BLOB { cbData: input.len() as u32, pbData: input.as_ptr() as *mut u8 };
        let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
        let flags = CRYPTPROTECT_UI_FORBIDDEN | if protect { CRYPTPROTECT_LOCAL_MACHINE } else { 0 };
        let ok = unsafe {
            if protect {
                CryptProtectData(&mut inp, std::ptr::null(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), flags, &mut out)
            } else {
                CryptUnprotectData(&mut inp, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), flags, &mut out)
            }
        };
        if ok == 0 {
            return Err(Error::Io(std::io::Error::last_os_error()));
        }
        let v = unsafe { std::slice::from_raw_parts(out.pbData, out.cbData as usize) }.to_vec();
        unsafe { LocalFree(out.pbData as _) };
        Ok(v)
    }

    pub fn protect(b: &[u8]) -> Result<Vec<u8>> {
        call(b, true)
    }
    pub fn unprotect(b: &[u8]) -> Result<Vec<u8>> {
        call(b, false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ida_e_volta_com_senha_nao_ascii() {
        for s in ["", "s3nh@", "çãõ€ Ωμέγα \"'\\ ;$(x)"] {
            let stored = protect(s).unwrap();
            assert!(!stored.contains(s) || s.is_empty(), "não pode ficar legível");
            assert_eq!(unprotect(&stored).unwrap(), s);
        }
    }

    #[test]
    fn recusa_formato_desconhecido() {
        assert!(unprotect("rot13:abc").is_err());
        assert!(unprotect("sem-esquema").is_err());
    }
}
