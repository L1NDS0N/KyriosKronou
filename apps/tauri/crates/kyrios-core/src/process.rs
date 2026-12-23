//! Rodar ferramenta externa (mysqldump, SqlPackage, 7z) e esperar o fim.
//!
//! Sempre `Command` com argumentos em lista — nada de shell, nada de aspas
//! montadas à mão (o FTP do Electron interpolava senha num script PowerShell).
//! `kill_on_drop` + timeout: ferramenta travada não segura o agendador.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use tokio::process::Command;

use crate::proctree::{decode, Tree};

#[derive(Debug)]
pub struct Output {
    /// `None` = morto pelo timeout ou por sinal.
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub timed_out: bool,
}

impl Output {
    pub fn success(&self) -> bool {
        self.code == Some(0)
    }
    /// Texto curto para histórico: stderr, senão stdout.
    pub fn message(&self) -> String {
        let s = if self.stderr.trim().is_empty() { &self.stdout } else { &self.stderr };
        let s = s.trim();
        s.chars().take(2000).collect()
    }
}

pub async fn run(program: &Path, args: &[String], timeout: Duration) -> std::io::Result<Output> {
    run_env(program, args, timeout, &[]).await
}

/// `run` com variáveis de ambiente trocadas só para o filho.
pub async fn run_env(program: &Path, args: &[String], timeout: Duration, env: &[(&str, std::ffi::OsString)]) -> std::io::Result<Output> {
    spawn_wait(program, args, timeout, env, None).await
}

/// `run` com diretório de trabalho (o 7z grava o caminho relativo a ele).
pub async fn run_in(program: &Path, args: &[String], timeout: Duration, cwd: Option<&Path>) -> std::io::Result<Output> {
    spawn_wait(program, args, timeout, &[], cwd).await
}

async fn spawn_wait(program: &Path, args: &[String], timeout: Duration, env: &[(&str, std::ffi::OsString)], cwd: Option<&Path>) -> std::io::Result<Output> {
    let mut cmd = Command::new(program);
    cmd.envs(env.iter().map(|(k, v)| (k, v)));
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    cmd.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    Tree::prepare(&mut cmd);
    let child = cmd.spawn()?;
    // No tempo limite (ou se quem espera for descartado) cai junto o que a
    // ferramenta abriu: o `mysqldump.exe` do Chocolatey é um atalho que chama
    // o verdadeiro.
    let tree = Tree::attach(&child);
    match tokio::time::timeout(timeout, child.wait_with_output()).await {
        Ok(out) => {
            let out = out?;
            tree.release();
            Ok(Output {
                code: out.status.code(),
                stdout: decode(&out.stdout),
                stderr: decode(&out.stderr),
                timed_out: false,
            })
        }
        Err(_) => Ok(Output { code: None, stdout: String::new(), stderr: format!("timeout after {}s", timeout.as_secs()), timed_out: true }),
    }
}

/// Primeiro executável existente: caminho configurado, candidatos fixos, PATH.
pub fn find_tool(configured: Option<&str>, candidates: &[PathBuf], names: &[&str]) -> Option<PathBuf> {
    if let Some(p) = configured.map(PathBuf::from).filter(|p| p.is_file()) {
        return Some(p);
    }
    if let Some(p) = candidates.iter().find(|p| p.is_file()) {
        return Some(p.clone());
    }
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        for name in names {
            let p = dir.join(name);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

/// Pastas `<raiz>\*\bin` (MySQL Server 8.0, MariaDB 10.6...) que tenham `exe`.
pub fn scan_versioned_bins(roots: &[PathBuf], exe: &str) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for root in roots {
        let Ok(entries) = std::fs::read_dir(root) else { continue };
        for e in entries.flatten() {
            let p = e.path().join("bin").join(exe);
            if p.is_file() {
                found.push(p);
            }
        }
    }
    found.sort();
    // Ordem lexical decrescente: aproximação de "mais nova primeiro" (acerta
    // 8.4 > 8.0 > 5.7; erraria 10.x vs 9.x, que não convivem na mesma raiz).
    found.reverse();
    found
}
