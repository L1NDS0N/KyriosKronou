//! Núcleo do Kyrios Chronos.
//!
//! Tudo aqui roda igual no app Tauri e no serviço Windows (sessão 0, sem GUI),
//! por isso nenhum módulo pode depender de Tauri nem de janela.

pub mod cron;
pub mod db;
pub mod error;
pub mod executor;
pub mod lease;
pub mod logs;
pub mod memory;
pub mod nssm;
pub mod legacy;
pub mod backup;
pub mod process;
pub mod secrets;
pub mod model;
pub mod paths;
pub mod pathsuggest;
pub mod repo;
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
