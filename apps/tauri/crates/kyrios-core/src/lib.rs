//! Núcleo do Kyrios Chronos.
//!
//! Tudo aqui roda igual no app Tauri e no serviço Windows (sessão 0, sem GUI),
//! por isso nenhum módulo pode depender de Tauri nem de janela.

pub mod access;
pub mod cron;
pub mod db;
pub mod error;
pub mod executor;
pub mod lease;
pub mod local_access;
pub mod logs;
pub mod memory;
pub mod nssm;
pub mod legacy;
pub mod backup;
pub mod process;
pub mod perms;
pub mod proctree;
pub mod secrets;
pub mod model;
pub mod paths;
pub mod pathsuggest;
pub mod repo;
pub mod requests;
pub mod retarget;
pub mod retention;
pub mod runs;
pub mod schedule;
pub mod scheduler;
pub mod scripts;
pub mod settings;
pub mod sync;
pub mod syncthing;
pub mod transfer;
pub mod trusted;

pub use error::{Error, Result};

#[cfg(test)]
pub(crate) mod testutil {
    /// Caminho absoluto nesta plataforma a partir da notação Unix dos testes:
    /// `/dados/pasta` vira `C:\dados\pasta` no Windows, onde `/dados` não é
    /// absoluto (falta a unidade) e cairia em `NotAbsolute` antes da regra
    /// que o teste quer provar.
    pub fn abs(unix: &str) -> String {
        if cfg!(windows) { format!("C:{}", unix.replace('/', "\\")) } else { unix.to_string() }
    }

    /// Processo filho que fica vivo até o `kill` (espera a entrada padrão).
    pub fn live_process() -> std::process::Child {
        let mut cmd = if cfg!(windows) { std::process::Command::new("cmd") } else { std::process::Command::new("cat") };
        cmd.stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        cmd.spawn().unwrap()
    }
}
