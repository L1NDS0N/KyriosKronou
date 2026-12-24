//! Casca Tauri: abre o banco, sobe o agendador e expõe os comandos.
//! Regra de negócio não mora aqui — fica em `kyrios-core`.

mod agenda;
mod backend;
mod commands;
mod events;
mod files;
mod links;
mod memory;
mod network;
mod nssm;
mod service;
mod startup;
mod transfer;
mod tray;
mod updater;
mod web;

use std::sync::Arc;

use kyrios_core::db::Db;
use kyrios_core::lease::{Lease, Role};
use kyrios_core::{legacy, paths};
use kyrios_core::scheduler::Scheduler;
use tauri::{Manager, RunEvent};

pub struct AppState {
    pub db: Db,
    pub network: kyrios_core::syncthing::Network,
    /// Conta GitHub verificada pelo Device Flow nesta sessão da janela.
    pub actor: std::sync::Mutex<Option<kyrios_core::syncthing::auth::Actor>>,
}

const AUTOSTART_FLAG: &str = "--minimized";

pub fn run() {
    use tracing_subscriber::prelude::*;
    let via_service = backend::wants_service();
    let log_dir = if via_service { backend::own_log_dir() } else { kyrios_core::logs::log_dir() };
    // Console para desenvolvimento + arquivo compartilhado com o serviço (a
    // tela Logs lê dele).
    tracing_subscriber::registry()
        // Sem filtro o console mostrava TRACE de cada consulta do libsql.
        .with(tracing_subscriber::fmt::layer().with_filter(tracing_subscriber::filter::LevelFilter::INFO))
        .with(kyrios_core::logs::FileLayer::new(log_dir, "gui"))
        .try_init()
        .ok();

    let mut builder = tauri::Builder::default();
    // Sem chave pública no build o plugin nem sobe (exigiria a chave na
    // config e recusaria abrir o app); a tela mostra "não configurado".
    if let Some(p) = updater::plugin() {
        builder = builder.plugin(p);
    }
    // "Iniciar com o Windows" reabre no mesmo modo.
    let mut autostart = vec![AUTOSTART_FLAG];
    if via_service {
        autostart.push(backend::SERVICE_FLAG);
    }
    let app = builder
        // Aberto pelo "Iniciar com o Windows": sobe escondido na bandeja.
        // Diálogo nativo só pelos comandos `browse_*` e dos import/export,
        // abertos pelo Rust: nenhuma permissão
        // `dialog:*` vai para a janela (capabilities/default.json).
        .plugin(tauri_plugin_dialog::init())
        // Navegação da janela restrita ao app; o resto vai para o navegador.
        .plugin(links::plugin())
        .plugin(tauri_plugin_autostart::init(tauri_plugin_autostart::MacosLauncher::LaunchAgent, Some(autostart)))
        .manage(tray::TrayState::default())
        .manage(updater::UpdaterState::default())
        .on_window_event(|w, e| {
            // Fechar esconde: o agendador desta janela continua (sem serviço,
            // é ele que executa as tarefas). "Sair" na bandeja fecha de verdade.
            if let tauri::WindowEvent::CloseRequested { api, .. } = e {
                if w.app_handle().state::<tray::TrayState>().hide_on_close() {
                    api.prevent_close();
                    let _ = w.hide();
                }
            }
        })
        .setup(move |app| {
            if via_service {
                tracing::info!("janela pelo serviço");
                app.manage(kyrios_local::Client::new(kyrios_local::endpoint()));
            } else {
                open_direct(app)?;
            }
            let handle = app.handle().clone();
            let close_to_tray = tauri::async_runtime::block_on(backend::close_to_tray(&handle)).unwrap_or(true);
            app.state::<tray::TrayState>().close_to_tray.store(close_to_tray, std::sync::atomic::Ordering::SeqCst);
            // Bandeja indisponível (ex.: Linux sem appindicator) não impede o
            // app de abrir; só desliga o esconder.
            // Medido: no Linux sem a biblioteca o tray dá panic (dlopen), não
            // erro. catch_unwind segura os dois casos.
            match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| tray::init(&handle))) {
                Ok(Ok(())) => {}
                Ok(Err(e)) => tracing::warn!("bandeja indisponível: {e}"),
                Err(_) => tracing::warn!("bandeja indisponível: a biblioteca do sistema não carregou"),
            }
            if std::env::args().any(|a| a == AUTOSTART_FLAG) && app.state::<tray::TrayState>().hide_on_close() {
                if let Some(w) = app.get_webview_window("main") {
                    let _ = w.hide();
                }
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            backend::window_backend,
            backend::service_request,
            commands::list_tasks,
            commands::create_task,
            commands::update_task,
            commands::delete_task,
            commands::set_task_enabled,
            commands::run_task_now,
            commands::list_history,
            commands::dashboard_stats,
            commands::cron_preview,
            commands::scheduler_status,
            commands::legacy_report,
            commands::list_backup_profiles,
            commands::create_backup_profile,
            commands::update_backup_profile,
            commands::delete_backup_profile,
            commands::set_backup_enabled,
            commands::run_backup_now,
            commands::backup_history,
            commands::test_backup_connection,
            commands::list_backup_databases,
            commands::backup_tools,
            commands::backup_tool_config,
            commands::set_backup_tool_config,
            commands::log_renderer_error,
            commands::test_upload_target,
            memory::memory_config,
            memory::save_memory_config,
            memory::memory_status,
            memory::memory_history,
            memory::request_memory_cleanup,
            commands::list_retention_profiles,
            commands::create_retention_profile,
            commands::update_retention_profile,
            commands::delete_retention_profile,
            commands::set_retention_enabled,
            commands::run_retention_now,
            commands::preview_retention,
            commands::analyze_retention_folder,
            commands::retention_history,
            commands::list_sync_profiles,
            commands::create_sync_profile,
            commands::update_sync_profile,
            commands::delete_sync_profile,
            commands::set_sync_enabled,
            commands::run_sync_now,
            commands::preview_sync,
            commands::sync_history,
            commands::test_sync_destination,
            network::network_status,
            network::network_start,
            network::network_stop,
            network::network_overview,
            network::network_folders,
            network::network_save_folder,
            network::network_delete_folder,
            network::network_rescan,
            network::network_ignores,
            network::network_save_ignores,
            network::network_devices,
            network::network_identity,
            network::network_login_start,
            network::network_login_poll,
            network::network_logout,
            network::network_authorize,
            network::network_revoke,
            network::network_instances,
            network::network_create_instance,
            network::network_remove_instance,
            network::network_start_instance,
            network::network_stop_instance,
            network::network_folder_hooks,
            network::network_save_folder_hooks,
            network::network_compress_folder,
            network::network_restore_folder,
            network::network_resume_folder,
            network::network_install,
            commands::read_logs,
            commands::export_logs,
            nssm::nssm_status,
            nssm::nssm_list,
            nssm::nssm_apply,
            tray::set_tray_labels,
            tray::get_window_prefs,
            tray::set_window_prefs,
            updater::update_state,
            updater::update_check,
            updater::update_install,
            service::service_status,
            service::service_control,
            files::active_runs,
            files::recent_runs,
            files::run_detail,
            files::run_for_target,
            files::browse_folder,
            files::browse_file,
            files::suggest_path,
            files::validate_path,
            files::reveal_backup_artifact,
            files::open_backup_folder,
            files::backup_history_stats,
            files::get_scripts_dir,
            files::read_script_file,
            files::save_script_file,
            links::open_external_link,
            agenda::get_calendar,
            agenda::check_schedule_conflicts,
            transfer::export_tasks,
            transfer::import_tasks,
            transfer::export_backup_profile,
            transfer::import_backup_profile,
            transfer::export_history,
            web::web_access_get,
            web::web_access_set_server,
            web::web_user_add,
            web::web_user_remove,
            web::web_user_set_scopes,
        ])
        .build(tauri::generate_context!())
        .expect("falha ao iniciar o Kyrios Chronos");

    app.run(|handle, event| {
        if let RunEvent::Exit = event {
            // Saída limpa solta o lease: o serviço (ou outra janela) assume na
            // hora, sem esperar três heartbeats.
            if let Some(state) = handle.try_state::<AppState>() {
                let _ = tauri::async_runtime::block_on(Lease::new(state.db.conn(), Role::Gui).release());
            }
        }
    });
}

/// Modo direto: abre o banco, disputa o lease e hospeda o painel web se for a
/// dona dele.
fn open_direct(app: &tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    let db = startup::open_database()?;
    let conn = db.conn().clone();
    // Primeira abertura depois de substituir o Electron: traz tarefas e
    // histórico. Falha aqui não impede o app de abrir; fica no log e o
    // marcador não é gravado, então tenta de novo na próxima.
    if let Err(e) = tauri::async_runtime::block_on(legacy::import_once(&conn, &legacy::legacy_config_dir(&paths::data_dir()))) {
        tracing::error!("importação do Electron falhou: {e}");
    }
    if let Err(e) = tauri::async_runtime::block_on(kyrios_web::access::import_legacy(&conn, &legacy::legacy_config_dir(&paths::data_dir()))) {
        tracing::error!("importação da allowlist do Electron falhou: {e}");
    }
    let network = kyrios_core::syncthing::Network::new(conn.clone(), kyrios_core::syncthing::daemon::Daemon::new(kyrios_core::syncthing::home()));
    app.manage(AppState { db, network, actor: std::sync::Mutex::new(None) });

    // A GUI disputa o lease como `Gui`: executa só se não houver serviço
    // vivo, e fica passiva no instante em que o serviço aparece.
    let hooks = Arc::new(events::WindowHooks(app.handle().clone()));
    // Painel web: esta janela só hospeda quando é dona do lease (sem
    // serviço vivo). Com o serviço, é ele quem abre a porta.
    tauri::async_runtime::spawn(kyrios_web::host(conn.clone(), Role::Gui, kyrios_web::host::default_static_dir(), std::future::pending()));
    tauri::async_runtime::spawn(Scheduler::new(conn, Role::Gui, hooks).run_forever());
    Ok(())
}
