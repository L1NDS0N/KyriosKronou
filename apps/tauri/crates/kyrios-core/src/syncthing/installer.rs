//! Instalação do Syncthing pelo Chocolatey (porta de `installer.js`).
//!
//! O Syncthing é GPLv3 e não entra no instalador do Kyrios (MIT): é
//! dependência de sistema, como o NSSM. Roda no processo ELEVADO
//! (`kyrios-chronos-service syncthing-install`), que a janela abre pelo UAC sem
//! nenhum argumento vindo da tela.
//!
//! O bootstrap do Chocolatey é um script baixado e executado como admin. O
//! Electron antigo fazia `DownloadString | iex`; quem respondesse no lugar do
//! community.chocolatey.org executaria o próprio código com a maior elevação
//! da máquina. Aqui o corpo é conferido contra um SHA-256 fixo antes de virar
//! arquivo, e divergência não executa nada. Quando o Chocolatey publicar um
//! install.ps1 novo, a instalação por bootstrap falha com `chocoHashMismatch`
//! até alguém conferir o script e atualizar a constante (ou apontar
//! `KYRIOS_CHOCO_SCRIPT_SHA256` para o valor conferido).
//!
//! O `choco.exe` que o processo elevado executa vem só de
//! `%ProgramData%\chocolatey` (pela API, nunca do `PATH` nem da variável) e só
//! se a pasta e o arquivo forem de Administradores/SYSTEM e não graváveis por
//! outra conta (`trusted.rs`); senão, `chocoUntrusted` e nada roda.

use std::path::PathBuf;
use std::time::Duration;

use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::{Error, Result};

pub const CHOCO_SCRIPT_URL: &str = "https://community.chocolatey.org/install.ps1";
/// Medido em 2026-10-01 (o mesmo valor do Electron).
pub const CHOCO_SCRIPT_SHA256: &str = "44e045ed5350758616d664c5af631e7f2cd10165f5bf2bd82cbf3a0bb8f63462";
const MAX_SCRIPT_BYTES: usize = 2 * 1024 * 1024;

/// Lido a cada chamada: quem ajusta pelo ambiente vale na hora da instalação.
/// `KYRION_…` é o nome que o Electron lia (servidores já configurados).
pub fn expected_hash() -> String {
    for var in ["KYRIOS_CHOCO_SCRIPT_SHA256", "KYRION_CHOCO_SCRIPT_SHA256"] {
        if let Ok(v) = std::env::var(var) {
            let v = v.trim().to_ascii_lowercase();
            if v.len() == 64 && v.chars().all(|c| c.is_ascii_hexdigit()) {
                return v;
            }
        }
    }
    CHOCO_SCRIPT_SHA256.into()
}

pub fn sha256_hex(b: &[u8]) -> String {
    Sha256::digest(b).iter().map(|x| format!("{x:02x}")).collect()
}

/// Tempo constante pelo padrão de costume, não porque o hash seja segredo.
pub fn hash_matches(expected: &str, got: &str) -> bool {
    let (a, b) = (expected.to_ascii_lowercase(), got.to_ascii_lowercase());
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

pub fn verify_script(body: &[u8]) -> Result<()> {
    let got = sha256_hex(body);
    if hash_matches(&expected_hash(), &got) {
        Ok(())
    } else {
        Err(Error::Network(format!("network.chocoHashMismatch|{got}")))
    }
}

/// `choco search syncthing --exact --limit-output` → `syncthing|2.1.5`.
/// Só dígitos e pontos saem daqui: o valor vira argumento do `choco`.
pub fn parse_latest_version(out: &str) -> Option<String> {
    let re = regex::Regex::new(r"(?im)^syncthing\|(\d+(?:\.\d+)+)\s*$").ok()?;
    re.captures(out).map(|c| c[1].to_string())
}

fn untrusted(why: String) -> Error {
    Error::Network(format!("network.chocoUntrusted|{why}"))
}

/// `Ok(None)`: Chocolatey não instalado (bootstrap). Pasta que existe mas
/// não é confiável é erro, não bootstrap: o install.ps1 instalaria dentro
/// dela, e quem a criou trocaria o exe depois.
pub fn find_choco() -> Result<Option<PathBuf>> {
    let root = crate::trusted::program_data().join("chocolatey");
    if std::fs::symlink_metadata(&root).is_err() {
        return Ok(None);
    }
    crate::trusted::check_dir(&root).map_err(untrusted)?;
    let shim = root.join("bin").join("choco.exe");
    if !shim.is_file() {
        return Ok(None);
    }
    crate::trusted::check_exe(&shim).map_err(untrusted)?;
    // O shim de `bin` executa o `choco.exe` da raiz.
    let real = root.join("choco.exe");
    if real.is_file() {
        crate::trusted::check_exe(&real).map_err(untrusted)?;
    }
    Ok(Some(shim))
}

/// Sem redirecionamento: um 302 para outro host (ou para http) entregaria
/// outro script; o hash recusaria, mas nem vale baixar.
pub async fn download_script() -> Result<Vec<u8>> {
    let http = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .https_only(true)
        .timeout(Duration::from_secs(60))
        .build()
        .map_err(|e| Error::Network(format!("network.installFailed|{e}")))?;
    let res = http.get(CHOCO_SCRIPT_URL).send().await.map_err(|e| Error::Network(format!("network.installFailed|{e}")))?;
    if !res.status().is_success() {
        return Err(Error::Network(format!("network.installFailed|HTTP {}", res.status().as_u16())));
    }
    let body = res.bytes().await.map_err(|e| Error::Network(format!("network.installFailed|{e}")))?;
    if body.len() > MAX_SCRIPT_BYTES {
        return Err(Error::Network("network.installFailed|script grande demais".into()));
    }
    Ok(body.to_vec())
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallReport {
    pub bootstrapped_chocolatey: bool,
    pub version: String,
}

pub fn result_file() -> PathBuf {
    crate::paths::data_dir().join("syncthing-install.json")
}

/// Resultado do processo elevado para a janela: `{ code, message }` como os
/// demais erros, ou a versão instalada.
pub fn write_result(r: &Result<InstallReport>) {
    let _ = std::fs::create_dir_all(crate::paths::data_dir());
    write_result_to(&result_file(), r);
}

pub fn take_result() -> Option<std::result::Result<String, String>> {
    take_result_from(&result_file())
}

fn write_result_to(path: &std::path::Path, r: &Result<InstallReport>) {
    let v = match r {
        Ok(rep) => serde_json::json!({ "ok": true, "version": rep.version }),
        Err(e) => serde_json::json!({ "ok": false, "error": e }),
    };
    let _ = std::fs::write(path, v.to_string());
}

/// Lê (e apaga) o resultado deixado pelo processo elevado.
fn take_result_from(path: &std::path::Path) -> Option<std::result::Result<String, String>> {
    let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()?;
    let _ = std::fs::remove_file(path);
    if v["ok"].as_bool() == Some(true) {
        Some(Ok(v["version"].as_str().unwrap_or_default().to_string()))
    } else {
        Some(Err(v.pointer("/error/message").and_then(serde_json::Value::as_str).unwrap_or("network.installFailed").to_string()))
    }
}

/// Instala (chamado no processo elevado). Fixa a versão resolvida antes de
/// instalar: a instalação fica auditável e não leva junto uma atualização que
/// ninguém pediu.
/// Compila em todo lugar (o tipo é conferido no Linux), mas só roda no Windows.
pub async fn install() -> Result<InstallReport> {
    if !cfg!(windows) {
        return Err(Error::Network("network.installUnsupported".into()));
    }
    let env = elevated_env();
    let run = |p: PathBuf, a: Vec<String>, t: u64| {
        let env = env.clone();
        async move { crate::process::run_env(&p, &a, Duration::from_secs(t), &env).await }
    };
    let mut bootstrapped = false;
    let choco = match find_choco()? {
        Some(c) => c,
        None => {
            let body = download_script().await?;
            verify_script(&body)?;
            tracing::info!(sha256 = %&sha256_hex(&body)[..12], "install.ps1 do Chocolatey conferido");
            // Arquivo novo, nome aleatório, no %TEMP%. O %TEMP% do processo
            // elevado é o do usuário comum, que pode apagar e recriar arquivos
            // ali: o arquivo fica aberto SEM compartilhar escrita nem exclusão
            // até o PowerShell terminar, então ninguém o troca (nem renomeia a
            // pasta) entre a conferência e a execução.
            let path = std::env::temp_dir().join(format!("kyrios-choco-{}.ps1", uuid::Uuid::new_v4()));
            let held = write_locked(&path, &body)?;
            let ps: Vec<String> = vec!["-NoProfile".into(), "-NonInteractive".into(), "-ExecutionPolicy".into(), "Bypass".into(), "-File".into(), path.display().to_string()];
            let out = run(crate::trusted::powershell(), ps, 600).await;
            drop(held);
            let _ = std::fs::remove_file(&path);
            let out = out?;
            if !out.success() {
                return Err(Error::Network(format!("network.installFailed|{}", out.message())));
            }
            bootstrapped = true;
            find_choco()?.ok_or_else(|| Error::Network("network.installFailed|chocolatey".into()))?
        }
    };
    let search_args: Vec<String> = ["search", "syncthing", "--exact", "--limit-output"].map(String::from).to_vec();
    let search = run(choco.clone(), search_args, 120).await?;
    let version = parse_latest_version(&search.stdout).ok_or_else(|| Error::Network("network.installFailed|versão não encontrada no repositório".into()))?;
    let args: Vec<String> = ["install", "syncthing", "--version", version.as_str(), "-y", "--no-progress"].map(String::from).to_vec();
    let out = run(choco, args, 900).await?;
    if !out.success() {
        return Err(Error::Network(format!("network.installFailed|{}", out.message())));
    }
    Ok(InstallReport { bootstrapped_chocolatey: bootstrapped, version })
}

/// O ambiente do processo elevado é o do usuário comum. O Chocolatey (o
/// install.ps1 e o próprio choco) acha a instalação e carrega extensões de
/// `ChocolateyInstall`, e o PowerShell carrega módulos de `PSModulePath`
/// (que inclui os Documentos do usuário): ambos ficam fixos em pastas do
/// sistema.
fn elevated_env() -> Vec<(&'static str, std::ffi::OsString)> {
    let mut env = vec![("ChocolateyInstall", crate::trusted::program_data().join("chocolatey").into_os_string())];
    if let Some(ps_home) = crate::trusted::powershell().parent() {
        env.push(("PSModulePath", ps_home.join("Modules").into_os_string()));
    }
    env
}

/// Cria `path` (que não pode existir) com `body` e devolve um handle de
/// leitura que, no Windows, não compartilha escrita nem exclusão: enquanto
/// ele está aberto ninguém altera, apaga ou renomeia o arquivo (o PowerShell
/// ainda consegue lê-lo). Entre gravar e reabrir alguém poderia trocar o
/// arquivo, por isso o conteúdo é relido pelo handle e conferido.
fn write_locked(path: &std::path::Path, body: &[u8]) -> Result<std::fs::File> {
    use std::io::{Read, Write};
    {
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(path)?;
        f.write_all(body)?;
    }
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_SHARE_READ: u32 = 1;
        opts.share_mode(FILE_SHARE_READ);
    }
    let mut held = opts.open(path)?;
    let mut again = Vec::with_capacity(body.len());
    held.read_to_end(&mut again)?;
    if again != body {
        return Err(Error::Network("network.installFailed|script alterado no disco".into()));
    }
    Ok(held)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(windows))]
    #[tokio::test]
    async fn fora_do_windows_nao_instala() {
        assert_eq!(install().await.unwrap_err().to_string(), "network.installUnsupported");
    }

    #[test]
    fn script_gravado_nao_sobrescreve_existente() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("s.ps1");
        let held = write_locked(&f, b"conferido").unwrap();
        assert!(write_locked(&f, b"plantado").is_err(), "create_new");
        drop(held);
        assert_eq!(std::fs::read(&f).unwrap(), b"conferido");
    }

    #[test]
    fn versao_do_choco_so_com_digitos() {
        assert_eq!(parse_latest_version("syncthing|2.1.5\n").as_deref(), Some("2.1.5"));
        assert_eq!(parse_latest_version("Chocolatey v2.4\r\nsyncthing|1.27.12\r\n").as_deref(), Some("1.27.12"));
        assert!(parse_latest_version("syncthing|2.1.5 & calc").is_none());
        assert!(parse_latest_version("syncthing.portable|2.1.5").is_none());
        assert!(parse_latest_version("").is_none());
    }

    #[test]
    fn resultado_atravessa_o_uac_por_arquivo() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("r.json");
        write_result_to(&f, &Err(Error::Network("network.chocoHashMismatch|abc".into())));
        assert_eq!(take_result_from(&f), Some(Err("network.chocoHashMismatch|abc".into())));
        assert_eq!(take_result_from(&f), None, "lido uma vez");
        write_result_to(&f, &Ok(InstallReport { bootstrapped_chocolatey: false, version: "2.1.5".into() }));
        assert_eq!(take_result_from(&f), Some(Ok("2.1.5".into())));
    }

    #[test]
    fn script_adulterado_e_recusado() {
        assert!(hash_matches(CHOCO_SCRIPT_SHA256, &CHOCO_SCRIPT_SHA256.to_uppercase()));
        assert!(!hash_matches(CHOCO_SCRIPT_SHA256, &CHOCO_SCRIPT_SHA256[1..]));
        let e = verify_script(b"Write-Host 'pwned'").unwrap_err().to_string();
        assert!(e.starts_with("network.chocoHashMismatch|"), "{e}");
        assert_eq!(sha256_hex(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }
}
