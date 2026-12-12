//! Sincronismo de pastas: "backup, só que de pastas". Porta
//! `sync/syncManager.js`, `sync/filePlanner.js` e `sync/engines/*`.
//!
//! O espelhamento por Syncthing (tela Rede) é outro recurso e fica fora daqui.

pub mod dest;
pub mod planner;
pub mod repo;
pub mod run;
pub mod watch;

pub use dest::{Destination, EngineKind};
pub use planner::Mode;
pub use repo::{SyncInput, SyncProfile, SyncRepo, SyncRun};
