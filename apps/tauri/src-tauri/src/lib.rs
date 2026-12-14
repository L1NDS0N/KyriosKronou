//! Casca Tauri: abre o banco, sobe o agendador e expõe os comandos.
//! Regra de negócio não mora aqui — fica em `kyrios-core`.

mod commands;
mod events;
mod network;
mod nssm;
mod service;

use std::sync::Arc;

use kyrios_core::db::{Db, DbConfig};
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

pub fn run() {
    use tracing_subscriber::prelude::*;
    // Console para desenvolvimento + arquivo compartilhado com o serviço (a
    // tela Logs lê dele).
    tracing_subscriber::registry()
        .with(tracing_subscriber::fmt::layer())
        .with(kyrios_core::logs::FileLayer::new(kyrios_core::logs::log_dir(), "gui"))
        .try_init()
        .ok();

    let app = tauri::Builder::default()
        .setup(|app| {
            let db = tauri::async_runtime::block_on(Db::open(&DbConfig::Local { path: paths::database_file() }))?;
            let conn = db.conn().clone();
            // Primeira abertura depois de substituir o Electron: traz tarefas e
            // histórico. Falha aqui não impede o app de abrir; fica no log e o
            // marcador não é gravado, então tenta de novo na próxima.
            if let Err(e) = tauri::async_runtime::block_on(legacy::import_once(&conn, &legacy::legacy_config_dir(&paths::data_dir()))) {
                tracing::error!("importação do Electron falhou: {e}");
            }
            let network = kyrios_core::syncthing::Network::new(conn.clone(), kyrios_core::syncthing::daemon::Daemon::new(kyrios_core::syncthing::home()));
            app.manage(AppState { db, network, actor: std::sync::Mutex::new(None) });

            // A GUI disputa o lease como `Gui`: executa só se não houver serviço
            // vivo, e fica passiva no instante em que o serviço aparece.
            let hooks = Arc::new(events::WindowHooks(app.handle().clone()));
            tauri::async_runtime::spawn(Scheduler::new(conn, Role::Gui, hooks).run_forever());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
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
            commands::test_upload_target,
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
            commands::read_logs,
            commands::export_logs,
            nssm::nssm_status,
            nssm::nssm_list,
            nssm::nssm_apply,
            service::service_status,
            service::service_control,
        ])
        .build(tauri::generate_context!())
        .expect("falha ao iniciar o Kyrios Chronos");

    app.run(|handle, event| {
        if let RunEvent::Exit = event {
            // Saída limpa solta o lease: o serviço (ou outra janela) assume na
            // hora, sem esperar três heartbeats.
            let state = handle.state::<AppState>();
            let _ = tauri::async_runtime::block_on(Lease::new(state.db.conn(), Role::Gui).release());
        }
    });
}
