//! `kyrios-chronos-service` — o agendador sem janela.
//!
//! Roda na sessão 0 como LocalSystem: quando o administrador sai do servidor,
//! o Windows encerra a sessão dele, mas o serviço continua executando as tarefas.
//! Assume o lease no papel `Service`, o que deixa qualquer GUI aberta passiva.
//!
//!   kyrios-chronos-service install [SID]   registra no SCM, libera a conta na pasta de dados e inicia (admin)
//!   kyrios-chronos-service grant-access [SID]   libera uma conta na pasta de dados (admin)
//!   kyrios-chronos-service uninstall   para e remove (admin)
//!   kyrios-chronos-service start|stop|status
//!   kyrios-chronos-service console     mesmo motor em primeiro plano (Ctrl+C para)
//!   kyrios-chronos-service run         ponto de entrada do SCM (não chame à mão)
//!   kyrios-chronos-service syncthing-install   Syncthing pelo Chocolatey (admin)
//!   kyrios-chronos-service cli ...     linha de comando (crate kyrios-cli; `cli --help`); com o serviço
//!                                      de pé, roda dentro dele, com a conta de quem digitou

use tracing_subscriber::prelude::*;
use std::sync::Arc;

use kyrios_core::backup::{BackupObserver, BackupProfile, BackupRun};
use kyrios_core::db::{Db, DbConfig};
use kyrios_core::executor::RunObserver;
use kyrios_core::lease::{Owner, Role};
use kyrios_core::model::HistoryEntry;
use kyrios_core::{legacy, paths};
use kyrios_core::scheduler::{Scheduler, SchedulerHooks};

struct ServiceHooks;
impl RunObserver for ServiceHooks {}
impl BackupObserver for ServiceHooks {
    fn step(&self, p: &BackupProfile, database: &str) {
        tracing::info!(profile = %p.name, database, "backup em andamento");
    }
}
impl kyrios_core::sync::run::SyncObserver for ServiceHooks {}
impl SchedulerHooks for ServiceHooks {
    fn on_sync_finished(&self, r: &kyrios_core::sync::SyncRun) {
        tracing::info!(profile = %r.profile_name, dest = %r.dest, trigger = %r.trigger, status = %r.status, copied = r.copied, deleted = r.deleted, failed = r.failed.len(), error = ?r.error, "sincronismo concluído");
    }
    fn on_backup_finished(&self, r: &BackupRun) {
        tracing::info!(profile = %r.profile_name, status = r.status.as_str(), ms = r.duration_ms, bytes = r.total_size, "backup concluído");
    }
    fn on_retention_finished(&self, r: &kyrios_core::retention::repo::RetentionRun) {
        tracing::info!(profile = %r.profile_name, folder = %r.folder_path, status = %r.status, deleted = r.deleted, freed = r.freed, "retenção concluída");
    }
    fn on_finished(&self, e: &HistoryEntry) {
        tracing::info!(task = %e.task_name, status = e.status.as_str(), ms = e.duration_ms, "execução concluída");
    }
    fn on_ownership_change(&self, owns: bool, owner: Option<&Owner>) {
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
    // O painel web segue o lease (ver kyrios-web/host.rs): com o serviço de
    // pé, é ele quem hospeda. Falha do painel vai para o log, não para o agendador.
    let (web_stop, web_rx) = tokio::sync::oneshot::channel::<()>();
    let web = tokio::spawn(kyrios_web::host(db.conn().clone(), Role::Service, kyrios_web::host::default_static_dir(), async move {
        let _ = web_rx.await;
    }));
    // A CLI fala por aqui: a conta não precisa de acesso à pasta de dados.
    let (local_stop, local_rx) = tokio::sync::oneshot::channel::<()>();
    let local = tokio::spawn(kyrios_web::local::serve(db.conn().clone(), kyrios_local::endpoint(), async move {
        let _ = local_rx.await;
    }));
    Scheduler::new(db.conn().clone(), Role::Service, Arc::new(ServiceHooks)).run_until(stop).await;
    let _ = web_stop.send(());
    let _ = web.await;
    let _ = local_stop.send(());
    let _ = local.await;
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
    // Processo elevado: nunca o nssm do PATH/KYRIOS_NSSM do usuário comum.
    let path = nssm::find_trusted()?;
    let who = std::env::var("USERNAME").unwrap_or_default();
    let r = runtime().block_on(Nssm { path }.apply(&op));
    let result = if r.is_ok() { "success" } else { "failure" };
    // Só o tipo e o nome: AppParameters pode carregar senha do aplicativo.
    let kind = match &op { Op::Install { .. } => "install", Op::Update { .. } => "update", Op::Start { .. } => "start", Op::Stop { .. } => "stop", Op::Restart { .. } => "restart", Op::Remove { .. } => "remove" };
    tracing::info!(target: "audit", op = kind, service = %op.name(), actor = %who, result, "serviço NSSM alterado");
    r.map_err(Into::into)
}

/// Tranca a pasta de dados e libera uma conta (a deste processo, sem SID).
fn grant_access(sid: Option<String>) -> Result<(), Box<dyn std::error::Error>> {
    use kyrios_core::access;
    // SYSTEM (instalação por ferramenta de implantação) não é conta de pessoa:
    // só tranca, e mantém quem já estava liberado.
    let user = sid.or_else(|| access::current_user().filter(|s| access::is_account_sid(s)));
    let r = access::lock_data_dir(user.as_deref())?;
    for (path, why) in &r.failed {
        tracing::warn!(path = %path.display(), why, "permissão não alterada");
    }
    let who = std::env::var("USERNAME").unwrap_or_default();
    tracing::info!(target: "audit", actor = %who, users = ?r.users, changed = r.changed, failed = r.failed.len(), "acesso à pasta de dados definido");
    println!("{}", r.users.join("\n"));
    Ok(())
}

fn main() {
    let cmd = std::env::args().nth(1).unwrap_or_default();
    // A CLI escreve na saída padrão e devolve o próprio código de saída;
    // só a auditoria dela vai para o arquivo de log (origem `cli`).
    if cmd == "cli" {
        // (dentro do serviço, quem audita é ele).
        std::process::exit(kyrios_cli::main_with_args(std::env::args().skip(2).collect(), || {
            let _ = tracing_subscriber::registry().with(kyrios_core::logs::FileLayer::new(kyrios_core::logs::log_dir(), "cli")).try_init();
        }));
    }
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
                let r = runtime().block_on(engine(async {
                    let _ = stop.await;
                }));
                if let Err(e) = &r {
                    tracing::error!("motor falhou: {e}");
                }
                r.is_ok()
            })
            .map_err(Into::into)
        }
        // A janela passa o SID de quem clicou: com o UAC respondido por outra
        // conta, a deste processo é a do administrador, não a da janela.
        "install" => {
            init_file_log();
            // Antes de iniciar o serviço: o que ele criar já nasce com a
            // permissão certa. Falha aqui não impede instalar; a janela avisa
            // se depois não conseguir abrir o banco.
            if let Err(e) = grant_access(std::env::args().nth(2)) {
                tracing::error!("permissões da pasta de dados: {e}");
            }
            std::env::current_exe().map_err(Into::into).and_then(|exe| kyrios_service::install(&exe).map_err(Into::into))
        }
        "grant-access" => {
            init_file_log();
            grant_access(std::env::args().nth(2))
        }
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
        // Instala o Syncthing pelo Chocolatey, elevado pela janela (UAC). Não
        // recebe argumento nenhum: versão e script são resolvidos aqui.
        "syncthing-install" => {
            init_file_log();
            let who = std::env::var("USERNAME").unwrap_or_default();
            let r = runtime().block_on(kyrios_core::syncthing::installer::install());
            // A janela só vê o código de saída; o motivo (hash divergente,
            // rede...) vai num arquivo que ela lê depois do UAC.
            kyrios_core::syncthing::installer::write_result(&r);
            match r {
                Ok(r) => {
                    tracing::info!(target: "audit", actor = %who, version = %r.version, chocolatey = r.bootstrapped_chocolatey, "Syncthing instalado pelo Chocolatey");
                    Ok(())
                }
                Err(e) => {
                    tracing::warn!(target: "audit", actor = %who, error = %e, "instalação do Syncthing falhou");
                    Err(e.into())
                }
            }
        }
        "status" => {
            println!("{:?}", kyrios_service::status());
            Ok(())
        }
        _ => {
            eprintln!("uso: kyrios-chronos-service <install|grant-access|uninstall|start|stop|status|console|cli>");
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
