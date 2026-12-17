//! `kyrios-chronos-service` — o agendador sem janela.
//!
//! Roda na sessão 0 como LocalSystem: quando o administrador sai do servidor,
//! o Windows encerra a sessão dele, mas o serviço continua executando as tarefas.
//! Assume o lease no papel `Service`, o que deixa qualquer GUI aberta passiva.
//!
//!   kyrios-chronos-service install     registra no SCM e inicia (admin)
//!   kyrios-chronos-service uninstall   para e remove (admin)
//!   kyrios-chronos-service start|stop|status
//!   kyrios-chronos-service console     mesmo motor em primeiro plano (Ctrl+C para)
//!   kyrios-chronos-service run         ponto de entrada do SCM (não chame à mão)

use tracing_subscriber::prelude::*;
use std::sync::Arc;

use kyrios_core::backup::{BackupObserver, BackupProfile, BackupRun};
use kyrios_core::db::{Db, DbConfig};
use kyrios_core::executor::RunObserver;
use kyrios_core::lease::{Owner, Role};
use kyrios_core::model::HistoryEntry;
use kyrios_core::{legacy, paths};
use kyrios_core::scheduler::{Scheduler, SchedulerHooks};

/// Loga e publica no barramento do painel web (log ao vivo no navegador).
struct ServiceHooks;
use kyrios_web::events::BusHooks;
impl RunObserver for ServiceHooks {
    fn output(&self, task: &kyrios_core::model::Task, stream: kyrios_core::executor::Stream, line: &str) {
        BusHooks.output(task, stream, line);
    }
}
impl BackupObserver for ServiceHooks {
    fn step(&self, p: &BackupProfile, database: &str) {
        tracing::info!(profile = %p.name, database, "backup em andamento");
        BusHooks.step(p, database);
    }
}
impl kyrios_core::sync::run::SyncObserver for ServiceHooks {
    fn progress(&self, p: &kyrios_core::sync::SyncProfile, done: usize, total: usize, rel: &str) {
        BusHooks.progress(p, done, total, rel);
    }
}
impl SchedulerHooks for ServiceHooks {
    fn on_sync_finished(&self, r: &kyrios_core::sync::SyncRun) {
        BusHooks.on_sync_finished(r);
        tracing::info!(profile = %r.profile_name, dest = %r.dest, trigger = %r.trigger, status = %r.status, copied = r.copied, deleted = r.deleted, failed = r.failed.len(), error = ?r.error, "sincronismo concluído");
    }
    fn on_backup_finished(&self, r: &BackupRun) {
        BusHooks.on_backup_finished(r);
        tracing::info!(profile = %r.profile_name, status = r.status.as_str(), ms = r.duration_ms, bytes = r.total_size, "backup concluído");
    }
    fn on_retention_finished(&self, r: &kyrios_core::retention::repo::RetentionRun) {
        BusHooks.on_retention_finished(r);
        tracing::info!(profile = %r.profile_name, folder = %r.folder_path, status = %r.status, deleted = r.deleted, freed = r.freed, "retenção concluída");
    }
    fn on_finished(&self, e: &HistoryEntry) {
        BusHooks.on_finished(e);
        tracing::info!(task = %e.task_name, status = e.status.as_str(), ms = e.duration_ms, "execução concluída");
    }
    fn on_ownership_change(&self, owns: bool, owner: Option<&Owner>) {
        BusHooks.on_ownership_change(owns, owner);
        tracing::info!(owns, owner = ?owner.map(|o| (o.role, o.pid)), "lease");
    }
}

/// O motor, igual em `run` e `console`: termina quando `stop` resolver.
async fn engine(stop: impl std::future::Future<Output = ()>) -> Result<(), Box<dyn std::error::Error>> {
    let db = Db::open(&DbConfig::Local { path: paths::database_file() }).await?;
    tracing::info!(pid = std::process::id(), data = %paths::data_dir().display(), "=== Κύριος Χρόνος service starting ===");
    // Num servidor sem ninguém logado o serviço é o primeiro a abrir o banco
    // depois do upgrade, então é ele quem traz as tarefas do Electron.
    match legacy::import_once(db.conn(), &legacy::legacy_config_dir(&paths::data_dir())).await {
        Ok(Some(rep)) => tracing::info!(?rep, "dados do Electron importados"),
        Ok(None) => {}
        Err(e) => tracing::error!("importação do Electron falhou: {e}"),
    }
    // Antes de subir o painel: ele lê a allowlist já migrada.
    if let Err(e) = kyrios_web::access::import_legacy(db.conn(), &legacy::legacy_config_dir(&paths::data_dir())).await {
        tracing::error!("importação da allowlist do Electron falhou: {e}");
    }
    // O painel web mora no serviço: é ele que fica de pé com ninguém logado.
    // Falha do painel (porta ocupada...) vai para o log e não para o agendador.
    let (web_stop, web_rx) = tokio::sync::oneshot::channel::<()>();
    let web_conn = db.conn().clone();
    let web = tokio::spawn(async move {
        if let Err(e) = kyrios_web::serve(web_conn, async move {
            let _ = web_rx.await;
        })
        .await
        {
            tracing::error!("painel web: {e}");
        }
    });
    let hook_net = Arc::new(kyrios_core::syncthing::Network::new(db.conn().clone(), kyrios_core::syncthing::daemon::Daemon::new(kyrios_core::syncthing::home())));
    Scheduler::new(db.conn().clone(), Role::Service, Arc::new(ServiceHooks)).with_network(hook_net).run_until(stop).await;
    let _ = web_stop.send(());
    let _ = web.await;
    tracing::info!("serviço parado");
    Ok(())
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread().enable_all().build().expect("runtime tokio")
}

/// Log em arquivo: na sessão 0 não há console para onde escrever.
fn init_file_log() {
    let dir = paths::data_dir().join("logs");
    let _ = std::fs::create_dir_all(&dir);
    match std::fs::OpenOptions::new().create(true).append(true).open(dir.join("service.log")) {
        Ok(f) => {
            let _ = tracing_subscriber::registry()
                .with(tracing_subscriber::fmt::layer().with_ansi(false).with_writer(std::sync::Mutex::new(f)).with_filter(tracing_subscriber::filter::LevelFilter::INFO))
                .with(file_layer())
                .try_init();
        }
        Err(_) => {
            let _ = tracing_subscriber::registry().with(tracing_subscriber::fmt::layer().with_filter(tracing_subscriber::filter::LevelFilter::INFO)).with(file_layer()).try_init();
        }
    }
}

/// Mesmo arquivo da GUI: a tela Logs mostra o que o serviço executou.
fn file_layer() -> kyrios_core::logs::FileLayer {
    kyrios_core::logs::FileLayer::new(kyrios_core::logs::log_dir(), "service")
}

fn nssm_op(arg: String) -> Result<(), Box<dyn std::error::Error>> {
    use kyrios_core::nssm::{self, Nssm, Op};
    let op = Op::decode(&arg)?;
    op.validate()?;
    let path = nssm::find().ok_or_else(|| kyrios_core::Error::Services("services.nssmMissing".into()))?;
    let who = std::env::var("USERNAME").unwrap_or_default();
    let r = runtime().block_on(Nssm { path }.apply(&op));
    let result = if r.is_ok() { "success" } else { "failure" };
    // Só o tipo e o nome: AppParameters pode carregar senha do aplicativo.
    let kind = match &op { Op::Install { .. } => "install", Op::Update { .. } => "update", Op::Start { .. } => "start", Op::Stop { .. } => "stop", Op::Restart { .. } => "restart", Op::Remove { .. } => "remove" };
    tracing::info!(target: "audit", op = kind, service = %op.name(), actor = %who, result, "serviço NSSM alterado");
    r.map_err(Into::into)
}

fn main() {
    let cmd = std::env::args().nth(1).unwrap_or_default();
    let result: Result<(), Box<dyn std::error::Error>> = match cmd.as_str() {
        "console" => {
            let _ = tracing_subscriber::registry().with(tracing_subscriber::fmt::layer().with_filter(tracing_subscriber::filter::LevelFilter::INFO)).with(file_layer()).try_init();
            runtime().block_on(engine(async {
                let _ = tokio::signal::ctrl_c().await;
            }))
        }
        #[cfg(windows)]
        "run" => {
            init_file_log();
            kyrios_service::dispatch(|stop| {
                if let Err(e) = runtime().block_on(engine(async {
                    let _ = stop.await;
                })) {
                    tracing::error!("motor falhou: {e}");
                }
            })
            .map_err(Into::into)
        }
        "install" => std::env::current_exe()
            .map_err(Into::into)
            .and_then(|exe| kyrios_service::install(&exe).map_err(Into::into)),
        "uninstall" => kyrios_service::uninstall().map_err(Into::into),
        "start" => kyrios_service::start().map_err(Into::into),
        "stop" => kyrios_service::stop().map_err(Into::into),
        // Chamado elevado pela janela (UAC) para alterar um serviço NSSM. A
        // operação vem em base64 e é validada de novo aqui: este processo é
        // admin e não confia no que a janela já checou.
        "nssm" => {
            init_file_log();
            nssm_op(std::env::args().nth(2).unwrap_or_default())
        }
        // Chamado elevado pela GUI. Sem argumento do usuário: o que roda é decidido
        // aqui (script do Chocolatey conferido por hash, versão fixada).
        "syncthing-install" => {
            init_file_log();
            let who = std::env::var("USERNAME").unwrap_or_default();
            let r = runtime().block_on(kyrios_core::syncthing::installer::install());
            tracing::info!(target: "audit", actor = %who, ok = r.is_ok(), version = ?r.as_ref().ok().map(|i| i.version.clone()), error = ?r.as_ref().err().map(|e| e.to_string()), "instalação do Syncthing");
            r.map(|_| ()).map_err(Into::into)
        }
        "status" => {
            println!("{:?}", kyrios_service::status());
            Ok(())
        }
        _ => {
            eprintln!("uso: kyrios-chronos-service <install|uninstall|start|stop|status|console>");
            std::process::exit(2);
        }
    };
    if let Err(e) = result {
        init_file_log();
        tracing::error!("{cmd}: {e}");
        eprintln!("{cmd}: {e}");
        std::process::exit(1);
    }
}
