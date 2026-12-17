//! Retenção: apagar de propósito o que passou do prazo numa pasta.
//!
//! Porta de `sync/retention.js` + `retentionManager.js`. As regras que vieram
//! de incidentes no Electron estão comentadas onde moram e têm teste.

pub mod analyze;
pub mod dates;
pub mod fs;
pub mod plan;
pub mod policy;
pub mod repo;

#[cfg(test)]
mod tests;
