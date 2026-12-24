//! Atualização do app pelo updater do Tauri (pacote assinado com minisign).
//!
//! - A chave PÚBLICA entra no binário na compilação (`KYRIOS_UPDATER_PUBKEY`).
//!   Sem ela o plugin nem é registrado e a tela diz por quê: o updater recusa
//!   pacote sem assinatura válida, e não existe "atualizar sem verificar".
//! - O feed é fixo no repositório oficial (tauri.conf.json): um fork não
//!   baixa o binário de outro.
//! - Em desenvolvimento não há instalação para substituir.
//! - Não instala com tarefa, backup, sincronismo ou retenção rodando, nesta
//!   janela ou no serviço: o instalador fecha a janela, PARA o serviço e
//!   deixaria a operação pela metade. Conferido de novo depois do download.

use std::sync::Mutex;

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, Runtime, State};
use tauri_plugin_updater::{Update, UpdaterExt};

pub const PUBKEY: Option<&str> = option_env!("KYRIOS_UPDATER_PUBKEY");

pub fn pubkey() -> Option<&'static str> {
    PUBKEY.map(str::trim).filter(|k| !k.is_empty())
}

pub fn plugin<R: Runtime>() -> Option<tauri::plugin::TauriPlugin<R, tauri_plugin_updater::Config>> {
    pubkey().map(|k| tauri_plugin_updater::Builder::new().pubkey(k).build())
}

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct UpdateState {
    /// idle | checking | current | available | downloading | ready | blocked | error
    pub status: &'static str,
    pub current: String,
    pub version: String,
    pub notes: String,
    pub percent: u8,
    /// Código i18n (`update.*`) quando bloqueado ou com erro; erro de rede
    /// vem cru depois do `|`.
    pub reason: String,
}

#[derive(Default)]
pub struct UpdaterState {
    state: Mutex<UpdateState>,
    pending: Mutex<Option<Update>>,
}

/// Por que não dá para atualizar agora; `None` se dá. Separado para teste.
pub fn block_reason(debug: bool, skip_env: bool, has_key: bool) -> Option<&'static str> {
    if skip_env {
        Some("update.blockedEnv")
    } else if debug {
        Some("update.blockedDev")
    } else if !has_key {
        Some("update.notConfigured")
    } else {
        None
    }
}

fn current_block() -> Option<&'static str> {
    block_reason(cfg!(debug_assertions), std::env::var("KYRIOS_SKIP_UPDATES").as_deref() == Ok("1"), pubkey().is_some())
}

fn set(app: &AppHandle, patch: impl FnOnce(&mut UpdateState)) -> UpdateState {
    let st = app.state::<UpdaterState>();
    let mut g = st.state.lock().unwrap_or_else(|e| e.into_inner());
    patch(&mut g);
    g.current = app.package_info().version.to_string();
    let snap = g.clone();
    drop(g);
    let _ = app.emit("update://state", &snap);
    snap
}

#[tauri::command]
pub fn update_state(app: AppHandle) -> UpdateState {
    set(&app, |_| {})
}

#[tauri::command]
pub async fn update_check(app: AppHandle) -> UpdateState {
    if let Some(r) = current_block() {
        return set(&app, |s| *s = UpdateState { status: "blocked", reason: r.into(), ..Default::default() });
    }
    set(&app, |s| { s.status = "checking"; s.reason.clear(); });
    let result = match app.updater() {
        Ok(u) => u.check().await,
        Err(e) => Err(e),
    };
    match result {
        Ok(Some(update)) => {
            tracing::info!(version = %update.version, "atualização disponível");
            let (v, notes) = (update.version.clone(), update.body.clone().unwrap_or_default());
            *app.state::<UpdaterState>().pending.lock().unwrap_or_else(|e| e.into_inner()) = Some(update);
            set(&app, |s| *s = UpdateState { status: "available", version: v, notes, ..Default::default() })
        }
        Ok(None) => set(&app, |s| *s = UpdateState { status: "current", ..Default::default() }),
        Err(e) => {
            tracing::warn!("conferência de atualização falhou: {e}");
            set(&app, |s| *s = UpdateState { status: "error", reason: format!("update.checkFailed|{e}"), ..Default::default() })
        }
    }
}

/// Execuções em curso nesta máquina. As do serviço só aparecem no banco; o
/// contador deste processo cobre o que não vira execução (compactação).
async fn busy(app: &AppHandle) -> usize {
    use crate::backend::{self, Backend};
    let live = match backend::of(app) {
        Backend::Direct(conn) => kyrios_core::runs::active(&conn).await.map(|r| r.len()).unwrap_or(0),
        // Serviço parado: não há o que interromper.
        Backend::Service(c) => backend::fetch(&c, "GET", "/local/busy", None).await.unwrap_or(0),
    };
    live.max(kyrios_core::scheduler::running_work())
}

/// Baixa, confere a assinatura e roda o instalador (no Windows o app fecha).
#[tauri::command]
pub async fn update_install(app: AppHandle, st: State<'_, UpdaterState>) -> Result<UpdateState, ()> {
    let n = busy(&app).await;
    if n > 0 {
        return Ok(set(&app, |s| s.reason = format!("update.busy|{n}")));
    }
    let Some(update) = st.pending.lock().unwrap_or_else(|e| e.into_inner()).take() else {
        return Ok(set(&app, |s| s.reason = "update.nothingPending".into()));
    };
    let version = update.version.clone();
    set(&app, |s| { s.status = "downloading"; s.percent = 0; s.reason.clear(); });
    let mut got: u64 = 0;
    let h = app.clone();
    let r = update
        .download(
            move |chunk, total| {
                got += chunk as u64;
                if let Some(t) = total.filter(|t| *t > 0) {
                    let pct = ((got * 100) / t).min(100) as u8;
                    set(&h, |s| s.percent = pct);
                }
            },
            || {},
        )
        .await;
    let r = match r {
        Ok(bytes) => {
            // O download demora: um backup agendado pode ter começado.
            let n = busy(&app).await;
            if n > 0 {
                *st.pending.lock().unwrap_or_else(|e| e.into_inner()) = Some(update);
                return Ok(set(&app, |s| { s.status = "available"; s.reason = format!("update.busy|{n}"); }));
            }
            update.install(bytes)
        }
        Err(e) => Err(e),
    };
    match r {
        Ok(()) => {
            tracing::info!(target: "audit", version = %version, "atualização instalada");
            Ok(set(&app, |s| { s.status = "ready"; s.percent = 100; }))
        }
        Err(e) => {
            tracing::error!(version = %version, "atualização falhou: {e}");
            Ok(set(&app, |s| *s = UpdateState { status: "error", reason: format!("update.installFailed|{e}"), ..Default::default() }))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn motivos_de_bloqueio_em_ordem() {
        assert_eq!(block_reason(false, true, true), Some("update.blockedEnv"));
        assert_eq!(block_reason(true, false, true), Some("update.blockedDev"));
        assert_eq!(block_reason(false, false, false), Some("update.notConfigured"));
        assert_eq!(block_reason(false, false, true), None);
    }
}
