//! Instala o Syncthing pelo Chocolatey.
//!
//! O Syncthing é GPLv3 e não entra no instalador do Kyrios (MIT): é dependência
//! de sistema, como o NSSM. Roda com a maior elevação da máquina (UAC na GUI,
//! LocalSystem no serviço, alcançável pelo painel web), então o script de
//! bootstrap do Chocolatey só executa se o SHA-256 bater com o valor fixado.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::process::{find_tool, run};
use crate::{Error, Result};

pub const CHOCO_SCRIPT_URL: &str = "https://community.chocolatey.org/install.ps1";

/// SHA-256 do install.ps1 oficial, o mesmo conferido pelo Electron (2026-10-01).
///
/// Quando o Chocolatey publicar um script novo, o bootstrap falha com
/// `chocoHashMismatch` em vez de executar o que ninguém leu. Para destravar,
/// atualize a constante ou defina `KYRIOS_CHOCO_SCRIPT_SHA256`.
pub const CHOCO_SCRIPT_SHA256: &str = "44e045ed5350758616d664c5af631e7f2cd10165f5bf2bd82cbf3a0bb8f63462";

/// Lido a cada chamada: ajustar por ambiente vale sem reiniciar o serviço.
pub fn expected_hash() -> String {
    ["KYRIOS_CHOCO_SCRIPT_SHA256", "KYRION_CHOCO_SCRIPT_SHA256"]
        .iter()
        .filter_map(|k| std::env::var(k).ok())
        .find(|v| v.len() == 64 && v.chars().all(|c| c.is_ascii_hexdigit()))
        .map(|v| v.to_lowercase())
        .unwrap_or_else(|| CHOCO_SCRIPT_SHA256.into())
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// Comparação sem saída antecipada (o padrão que se copia adiante é o certo).
pub fn hash_matches(expected: &str, got: &str) -> bool {
    let (a, b) = (expected.to_lowercase().into_bytes(), got.to_lowercase().into_bytes());
    a.len() == b.len() && a.iter().zip(&b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// `choco search syncthing --exact --limit-output` → "syncthing|2.1.5".
pub fn parse_latest_version(out: &str) -> Option<String> {
    out.lines().find_map(|l| {
        let (name, v) = l.trim().split_once('|')?;
        (name.eq_ignore_ascii_case("syncthing") && !v.is_empty() && v.split('.').all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))).then(|| v.to_string())
    })
}

fn choco() -> Option<PathBuf> {
    let pd = PathBuf::from(std::env::var("ProgramData").unwrap_or_else(|_| r"C:\ProgramData".into()));
    find_tool(None, &[pd.join(r"chocolatey\bin\choco.exe")], &["choco.exe", "choco"])
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallResult {
    pub version: String,
    pub path: Option<String>,
}

fn fail(key: &str, detail: impl std::fmt::Display) -> Error {
    Error::Network(format!("{key}|{detail}"))
}

/// Baixa o script sem seguir redirecionamento (um 302 para fora seria o
/// instalador de outra pessoa rodando como SYSTEM) e confere o hash.
async fn download_checked(dest: &Path) -> Result<()> {
    let http = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).timeout(Duration::from_secs(60)).build().map_err(|e| fail("network.installFailed", e))?;
    let res = http.get(CHOCO_SCRIPT_URL).send().await.map_err(|e| fail("network.installFailed", e))?;
    if !res.status().is_success() {
        return Err(fail("network.installFailed", format!("HTTP {}", res.status())));
    }
    let body = res.bytes().await.map_err(|e| fail("network.installFailed", e))?;
    let got = sha256_hex(&body);
    if !hash_matches(&expected_hash(), &got) {
        tracing::error!(target: "audit", got = %got, expected = %expected_hash(), "install.ps1 do Chocolatey com hash inesperado: nada executado");
        return Err(fail("network.chocoHashMismatch", got));
    }
    std::fs::write(dest, &body)?;
    Ok(())
}

async fn install_chocolatey() -> Result<()> {
    let dest = std::env::temp_dir().join(format!("chocolatey-install-{}.ps1", std::process::id()));
    download_checked(&dest).await?;
    // -File num caminho que nós escolhemos e conferimos: o corpo não passa por `iex`.
    let args = ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"].iter().map(|s| s.to_string()).chain([dest.display().to_string()]).collect::<Vec<_>>();
    let out = run(Path::new("powershell.exe"), &args, Duration::from_secs(300)).await;
    let _ = std::fs::remove_file(&dest);
    let out = out?;
    if !out.success() {
        return Err(fail("network.installFailed", out.message()));
    }
    Ok(())
}

/// Garante o Chocolatey, fixa a versão mais nova do pacote e instala.
/// Precisa de administrador: a GUI chama pelo binário do serviço elevado.
pub async fn install() -> Result<InstallResult> {
    if choco().is_none() {
        install_chocolatey().await?;
    }
    let choco = choco().ok_or_else(|| fail("network.installFailed", "chocolatey"))?;
    let search = run(&choco, &["search", "syncthing", "--exact", "--limit-output"].map(String::from), Duration::from_secs(60)).await?;
    // Versão explícita: a instalação fica auditável e nenhuma atualização chega sem pedir.
    let version = parse_latest_version(&search.stdout).ok_or_else(|| fail("network.installFailed", "choco search"))?;
    tracing::info!(target: "audit", version = %version, "instalando Syncthing pelo Chocolatey");
    let out = run(&choco, &["install".into(), "syncthing".into(), "--version".into(), version.clone(), "-y".into(), "--no-progress".into()], Duration::from_secs(600)).await?;
    if !out.success() {
        return Err(fail("network.installFailed", out.message()));
    }
    let path = super::daemon::Daemon::new(super::home()).installed().await.map(|i| i.path.display().to_string());
    if path.is_none() {
        return Err(fail("network.installFailed", "syncthing.exe"));
    }
    Ok(InstallResult { version, path })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versao_e_hash() {
        assert_eq!(parse_latest_version("syncthing|2.1.5\n").as_deref(), Some("2.1.5"));
        assert_eq!(parse_latest_version("Chocolatey v2\nsyncthing|1.30.0"), Some("1.30.0".into()));
        assert!(parse_latest_version("syncthing-gtk|0.9").is_none());
        assert!(parse_latest_version("syncthing|2.1; rm -rf").is_none());
        assert!(hash_matches(CHOCO_SCRIPT_SHA256, &CHOCO_SCRIPT_SHA256.to_uppercase()));
        assert!(!hash_matches(CHOCO_SCRIPT_SHA256, &sha256_hex(b"script adulterado")));
        assert!(!hash_matches(CHOCO_SCRIPT_SHA256, "abc"));
        assert_eq!(expected_hash(), CHOCO_SCRIPT_SHA256);
    }
}
