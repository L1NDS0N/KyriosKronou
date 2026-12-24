//! Painel web do Kyrios Chronos: a terceira superfície, servida pelo serviço.
//!
//! Requisito do usuário: o painel não pode ser porta de invasão. Por isso tudo
//! aqui nega por padrão — sem allowlist ninguém entra, sem escopo nada se faz,
//! e o servidor só escuta em 127.0.0.1 até alguém ligar `bind_all` de propósito.

pub mod access;
pub mod api;
pub mod assets;
pub mod error;
pub mod host;
pub mod live;
pub mod metrics;
pub mod local;
pub mod server;
pub mod session;
mod window;

pub use host::host;
pub use kyrios_core::perms;
pub use server::{router, Identity, WebState};
