//! Ícone na bandeja e o "fechar esconde".
//!
//! Os rótulos do menu vêm da janela (`set_tray_labels`), traduzidos pelo mesmo
//! i18n da interface: o Rust não guarda texto visível. Até a janela mandar os
//! rótulos, o ícone existe sem menu (clicar abre a janela).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use kyrios_core::backup::repo::BackupRepo;
use kyrios_core::repo::TaskRepo;
use serde::Deserialize;
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem, Submenu};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, Runtime, State};

use crate::backend::{self, AppResult, Backend};

const TRAY_ID: &str = "main";
/// Quanto o menu pode ficar desatualizado em relação às tarefas e backups.
const REFRESH: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrayLabels {
    pub tooltip: String,
    pub show: String,
    pub run_task: String,
    pub no_tasks: String,
    pub run_backup: String,
    pub no_backups: String,
    pub sync: String,
    pub retention: String,
    pub network: String,
    pub logs: String,
    pub settings: String,
    pub close_to_tray: String,
    pub quit: String,
}

#[derive(Default)]
pub struct TrayState {
    labels: Mutex<Option<TrayLabels>>,
    /// Lido no evento de fechar, que é síncrono: espelho do valor no banco.
    pub close_to_tray: AtomicBool,
    pub quitting: AtomicBool,
    /// O ícone subiu. Sem ele, esconder a janela a deixaria sem volta.
    pub available: AtomicBool,
}

impl TrayState {
    pub fn hide_on_close(&self) -> bool {
        self.available.load(Ordering::SeqCst) && self.close_to_tray.load(Ordering::SeqCst) && !self.quitting.load(Ordering::SeqCst)
    }
}

pub fn show_window<R: Runtime>(app: &AppHandle<R>) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
}

fn navigate<R: Runtime>(app: &AppHandle<R>, route: &str) {
    show_window(app);
    let _ = app.emit("tray://navigate", route);
}

pub fn init(app: &AppHandle) -> tauri::Result<()> {
    let mut b = TrayIconBuilder::with_id(TRAY_ID).show_menu_on_left_click(false);
    if let Some(icon) = app.default_window_icon() {
        b = b.icon(icon.clone());
    }
    b.on_tray_icon_event(|tray, e| {
        if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
            show_window(tray.app_handle());
        }
    })
    .on_menu_event(|app, e| on_menu(app, e.id().as_ref()))
    .build(app)?;
    app.state::<TrayState>().available.store(true, Ordering::SeqCst);

    let h = app.clone();
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(REFRESH).await;
            rebuild(&h).await;
        }
    });
    Ok(())
}

fn on_menu(app: &AppHandle, id: &str) {
    match id {
        "show" => show_window(app),
        "quit" => {
            app.state::<TrayState>().quitting.store(true, Ordering::SeqCst);
            app.exit(0);
        }
        "close_to_tray" => {
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                let on = !app.state::<TrayState>().close_to_tray.load(Ordering::SeqCst);
                if backend::set_close_to_tray(&app, on).await.is_ok() {
                    app.state::<TrayState>().close_to_tray.store(on, Ordering::SeqCst);
                    let _ = app.emit("settings://changed", serde_json::json!({ "closeToTray": on }));
                }
                rebuild(&app).await;
            });
        }
        _ => {
            if let Some(route) = id.strip_prefix("nav:") {
                navigate(app, route);
            } else if let Some(task) = id.strip_prefix("task:") {
                // Tarefa e backup não apagam nada: rodam direto, com o mesmo
                // caminho do botão da tela (histórico, eventos, sincronismos
                // presos). Retenção e sincronismo podem apagar e abrem a tela,
                // onde a prévia e a confirmação existem.
                let (app, task) = (app.clone(), task.to_string());
                tauri::async_runtime::spawn(async move {
                    if let Err(e) = run(&app, "tasks", &task).await {
                        tracing::warn!(task, "execução pela bandeja falhou: {} {}", e.code, e.message);
                    }
                });
            } else if let Some(profile) = id.strip_prefix("backup:") {
                let (app, profile) = (app.clone(), profile.to_string());
                tauri::async_runtime::spawn(async move {
                    if let Err(e) = run(&app, "backups", &profile).await {
                        tracing::warn!(profile, "backup pela bandeja falhou: {} {}", e.code, e.message);
                    }
                });
            }
        }
    }
}

async fn run(app: &AppHandle, kind: &str, id: &str) -> AppResult<()> {
    match (backend::of(app), kind) {
        // O mesmo comando da tela: executa e avisa as telas do fim.
        (Backend::Service(_), _) => backend::service_request(app.clone(), "POST".into(), format!("/api/{kind}/{}/run", backend::segment(id)), None).await.map(drop),
        (Backend::Direct(_), "tasks") => Ok(crate::commands::run_task_now(app.clone(), app.state(), id.into()).await.map(drop)?),
        (Backend::Direct(_), _) => Ok(crate::commands::run_backup_now(app.clone(), app.state(), id.into()).await.map(drop)?),
    }
}

#[derive(Deserialize)]
struct Entry {
    id: String,
    name: String,
}

/// Tarefas e backups do menu. O que não der para ler (serviço parado, conta
/// sem o escopo) aparece vazio.
async fn entries(app: &AppHandle) -> (Vec<Entry>, Vec<Entry>) {
    match backend::of(app) {
        Backend::Direct(conn) => (
            TaskRepo(&conn).list().await.unwrap_or_default().into_iter().map(|t| Entry { id: t.id, name: t.name }).collect(),
            BackupRepo(&conn).list().await.unwrap_or_default().into_iter().map(|b| Entry { id: b.id, name: b.name }).collect(),
        ),
        Backend::Service(c) => {
            let (tasks, backups) = tokio::join!(backend::fetch(&c, "GET", "/api/tasks", None), backend::fetch(&c, "GET", "/api/backups", None));
            (tasks.unwrap_or_default(), backups.unwrap_or_default())
        }
    }
}

/// Recria o menu com as tarefas e backups atuais.
pub async fn rebuild(app: &AppHandle) {
    let Some(l) = app.state::<TrayState>().labels.lock().ok().and_then(|g| g.clone()) else { return };
    let Some(tray) = app.tray_by_id(TRAY_ID) else { return };
    let (tasks, backups) = entries(app).await;
    let close = app.state::<TrayState>().close_to_tray.load(Ordering::SeqCst);
    match build_menu(app, &l, &tasks, &backups, close) {
        Ok(menu) => {
            let _ = tray.set_menu(Some(menu));
            let _ = tray.set_tooltip(Some(&l.tooltip));
        }
        Err(e) => tracing::warn!("menu da bandeja: {e}"),
    }
}

fn build_menu(app: &AppHandle, l: &TrayLabels, tasks: &[Entry], backups: &[Entry], close: bool) -> tauri::Result<Menu<tauri::Wry>> {
    let item = |id: String, text: &str, enabled: bool| MenuItem::with_id(app, id, text, enabled, None::<&str>);
    let task_menu = Submenu::with_id(app, "tasks", &l.run_task, true)?;
    if tasks.is_empty() {
        task_menu.append(&item("none-t".into(), &l.no_tasks, false)?)?;
    }
    for t in tasks {
        task_menu.append(&item(format!("task:{}", t.id), &t.name, true)?)?;
    }
    let backup_menu = Submenu::with_id(app, "backups", &l.run_backup, true)?;
    if backups.is_empty() {
        backup_menu.append(&item("none-b".into(), &l.no_backups, false)?)?;
    }
    for b in backups {
        backup_menu.append(&item(format!("backup:{}", b.id), &b.name, true)?)?;
    }
    let sep = || PredefinedMenuItem::separator(app);
    Menu::with_items(
        app,
        &[
            &item("show".into(), &l.show, true)?,
            &sep()?,
            &task_menu,
            &backup_menu,
            &item("nav:sync".into(), &l.sync, true)?,
            &item("nav:retention".into(), &l.retention, true)?,
            &item("nav:network".into(), &l.network, true)?,
            &sep()?,
            &item("nav:logs".into(), &l.logs, true)?,
            &item("nav:settings".into(), &l.settings, true)?,
            &CheckMenuItem::with_id(app, "close_to_tray", &l.close_to_tray, true, close, None::<&str>)?,
            &sep()?,
            &item("quit".into(), &l.quit, true)?,
        ],
    )
}

#[tauri::command]
pub async fn set_tray_labels(app: AppHandle, tray: State<'_, TrayState>, labels: TrayLabels) -> Result<(), ()> {
    if let Ok(mut g) = tray.labels.lock() {
        *g = Some(labels);
    }
    rebuild(&app).await;
    Ok(())
}

// ─── Preferências da janela ───

#[derive(Debug, Clone, serde::Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowPrefs {
    pub close_to_tray: bool,
    /// Iniciar com o Windows (HKCU\...\Run, do usuário — não pede UAC).
    pub autostart: bool,
}

fn autostart_enabled(app: &AppHandle) -> bool {
    use tauri_plugin_autostart::ManagerExt;
    app.autolaunch().is_enabled().unwrap_or(false)
}

#[tauri::command]
pub async fn get_window_prefs(app: AppHandle) -> AppResult<WindowPrefs> {
    Ok(WindowPrefs { close_to_tray: backend::close_to_tray(&app).await?, autostart: autostart_enabled(&app) })
}

#[tauri::command]
pub async fn set_window_prefs(app: AppHandle, prefs: WindowPrefs) -> AppResult<WindowPrefs> {
    use tauri_plugin_autostart::ManagerExt;
    backend::set_close_to_tray(&app, prefs.close_to_tray).await?;
    app.state::<TrayState>().close_to_tray.store(prefs.close_to_tray, Ordering::SeqCst);
    if prefs.autostart != autostart_enabled(&app) {
        let al = app.autolaunch();
        let r = if prefs.autostart { al.enable() } else { al.disable() };
        if let Err(e) = r {
            return Err(std::io::Error::other(e.to_string()).into());
        }
    }
    tracing::info!(target: "audit", close_to_tray = prefs.close_to_tray, autostart = prefs.autostart, "preferências da janela alteradas");
    rebuild(&app).await;
    Ok(WindowPrefs { close_to_tray: prefs.close_to_tray, autostart: autostart_enabled(&app) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sem_icone_nunca_esconde_a_janela() {
        let t = TrayState::default();
        t.close_to_tray.store(true, Ordering::SeqCst);
        assert!(!t.hide_on_close(), "bandeja não subiu");
        t.available.store(true, Ordering::SeqCst);
        assert!(t.hide_on_close());
        t.quitting.store(true, Ordering::SeqCst);
        assert!(!t.hide_on_close(), "Sair fecha de verdade");
    }
}
