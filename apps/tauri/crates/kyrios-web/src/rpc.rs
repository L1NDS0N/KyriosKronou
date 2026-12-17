//! `POST /api/rpc/<comando>`: os mesmos comandos e argumentos do app Tauri.
//!
//! O React do app é o frontend do painel; só o transporte muda (`invoke` →
//! `fetch`). Cada comando declara o escopo exigido; o que não está nesta tabela
//! não existe pela web (bandeja, atualização, controle do serviço, exportar
//! para um caminho do servidor).

use chrono::{Local, Utc};
use kyrios_core::backup::repo::BackupRepo;
use kyrios_core::backup::{BackupProfileView, ToolPaths};
use kyrios_core::cron::CronSchedule;
use kyrios_core::lease::{Lease, Role};
use kyrios_core::logs;
use kyrios_core::model::HistoryEntry;
use kyrios_core::repo::{self, HistoryRepo, TaskRepo};
use kyrios_core::retention::repo::RetentionRepo;
use kyrios_core::sync::SyncRepo;
use kyrios_core::{forms, scheduler, Error};
use libsql::Connection;
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::{json, Value};

/// "Executar agora" pelo painel publica no mesmo barramento que o agendador.
use crate::events::BusHooks as WebHooks;
use kyrios_core::scheduler::SchedulerHooks;

/// Escopo exigido por comando; `None` = comando inexistente pela web.
pub fn scope(cmd: &str) -> Option<&'static str> {
    Some(match cmd {
        "list_tasks" | "cron_preview" => "tasks:view",
        "create_task" | "update_task" | "set_task_enabled" => "tasks:write",
        "delete_task" => "tasks:delete",
        "run_task_now" => "tasks:run",
        "list_history" => "history:view",
        "dashboard_stats" | "scheduler_status" | "legacy_report" => "monitor:view",
        "list_backup_profiles" | "backup_history" | "backup_tools" => "backups:view",
        // Usam a senha guardada contra um host escolhido por quem chama: escrita, não leitura.
        "create_backup_profile" | "update_backup_profile" | "set_backup_enabled" | "test_backup_connection" | "list_backup_databases" | "test_upload_target" => "backups:write",
        "delete_backup_profile" => "backups:delete",
        "run_backup_now" => "backups:run",
        "list_retention_profiles" | "retention_history" => "retention:view",
        // Prévia e análise leem uma pasta qualquer do servidor.
        "create_retention_profile" | "update_retention_profile" | "set_retention_enabled" | "preview_retention" | "analyze_retention_folder" => "retention:write",
        "delete_retention_profile" => "retention:delete",
        "run_retention_now" => "retention:run",
        "list_sync_profiles" | "sync_history" | "preview_sync" => "sync:view",
        "create_sync_profile" | "update_sync_profile" | "set_sync_enabled" | "test_sync_destination" => "sync:write",
        "delete_sync_profile" => "sync:delete",
        "run_sync_now" => "sync:run",
        "read_logs" => "logs:view",
        "network_status" | "network_overview" | "network_folders" | "network_ignores" | "network_devices" | "network_identity" | "network_folder_hooks" => "network:view",
        "network_save_folder" | "network_delete_folder" | "network_save_ignores" | "network_authorize" | "network_revoke" | "network_save_folder_hooks" => "network:write",
        "network_start" | "network_stop" | "network_rescan" | "network_install" | "network_compress_now" | "network_restore_archive" => "network:run",
        "nssm_status" | "nssm_list" => "services:view",
        "nssm_apply" => "services:run",
        _ => return None,
    })
}

pub fn mutates(cmd: &str) -> bool {
    !(cmd.starts_with("list_") || cmd.ends_with("_history") || cmd.starts_with("preview_") || cmd.starts_with("analyze_") || matches!(cmd, "cron_preview" | "dashboard_stats" | "scheduler_status" | "legacy_report" | "backup_tools" | "read_logs" | "network_status" | "network_overview" | "network_folders" | "network_ignores" | "network_devices" | "network_identity" | "network_folder_hooks" | "nssm_status" | "nssm_list"))
}

fn arg<T: DeserializeOwned>(args: &Value, key: &str) -> Result<T, Error> {
    serde_json::from_value(args.get(key).cloned().unwrap_or(Value::Null)).map_err(|e| Error::Validation(format!("{key}: {e}")))
}

fn out<T: Serialize>(v: T) -> Result<Value, Error> {
    Ok(serde_json::to_value(v)?)
}

/// O que cada chamada enxerga: banco, rede Syncthing e quem pediu.
pub struct Ctx<'a> {
    pub conn: &'a Connection,
    pub network: &'a kyrios_core::syncthing::Network,
    /// Conta GitHub da sessão: na Rede, autoriza dispositivos em nome dela.
    pub actor: &'a kyrios_core::syncthing::auth::Actor,
}

fn nssm_tool() -> Result<kyrios_core::nssm::Nssm, Error> {
    kyrios_core::nssm::find().map(|path| kyrios_core::nssm::Nssm { path }).ok_or_else(|| Error::Services("services.nssmMissing".into()))
}

pub async fn dispatch(ctx: &Ctx<'_>, cmd: &str, a: &Value) -> Result<Value, Error> {
    let conn = ctx.conn;
    let net = ctx.network;
    let id = || arg::<String>(a, "id");
    let limit = |def: u32, max: u32| arg::<Option<u32>>(a, "limit").map(|l| l.unwrap_or(def).min(max));
    match cmd {
        "list_tasks" => out(TaskRepo(conn).list().await?),
        "create_task" => out(TaskRepo(conn).create(arg(a, "input")?).await?),
        "update_task" => out(TaskRepo(conn).update(&id()?, arg(a, "input")?).await?),
        "set_task_enabled" => out(TaskRepo(conn).set_enabled(&id()?, arg(a, "enabled")?).await?),
        "delete_task" => out(TaskRepo(conn).delete(&id()?).await?),
        "run_task_now" => {
            let task = TaskRepo(conn).get(&id()?).await?;
            let entry: HistoryEntry = scheduler::run_and_record(conn, &task, &WebHooks).await?;
            WebHooks.on_finished(&entry);
            let (c2, e2) = (conn.clone(), entry.clone());
            tokio::spawn(async move { scheduler::run_task_syncs(&c2, &e2, &WebHooks).await });
            out(entry)
        }
        "cron_preview" => {
            let cron = CronSchedule::parse(&arg::<String>(a, "expression")?)?;
            let count = arg::<Option<usize>>(a, "count")?.unwrap_or(5).min(20);
            out(json!({ "description": cron.describe(), "nextRuns": cron.next_n(Local::now(), count) }))
        }
        "list_history" => out(HistoryRepo(conn).recent(limit(200, 5000)?, arg::<Option<String>>(a, "taskId")?.as_deref()).await?),
        "dashboard_stats" => {
            let midnight = Local::now().date_naive().and_hms_opt(0, 0, 0).expect("meia-noite").and_local_timezone(Local).earliest();
            out(repo::dashboard_stats(conn, midnight.map(|t| t.with_timezone(&Utc)).unwrap_or_else(Utc::now)).await?)
        }
        "scheduler_status" => {
            // Pela web nenhuma "janela" é dona: quem executa é o serviço ou a GUI.
            let owner = Lease::new(conn, Role::Gui).owner().await?;
            out(json!({ "thisWindowOwns": false, "owner": owner }))
        }
        "legacy_report" => out(kyrios_core::legacy::report(conn).await?),

        "list_backup_profiles" => out(BackupRepo(conn).list().await?.into_iter().map(BackupProfileView::from).collect::<Vec<_>>()),
        "create_backup_profile" => out(BackupProfileView::from(BackupRepo(conn).create(arg(a, "input")?).await?)),
        "update_backup_profile" => out(BackupProfileView::from(BackupRepo(conn).update(&id()?, arg(a, "input")?).await?)),
        "set_backup_enabled" => out(BackupProfileView::from(BackupRepo(conn).set_enabled(&id()?, arg(a, "enabled")?).await?)),
        "delete_backup_profile" => out(BackupRepo(conn).delete(&id()?).await?),
        "run_backup_now" => {
            let p = BackupRepo(conn).get(&id()?).await?;
            let run = scheduler::run_backup_and_record(conn, &p, &ToolPaths::default(), &WebHooks).await?;
            WebHooks.on_backup_finished(&run);
            out(run)
        }
        "backup_history" => out(BackupRepo(conn).history(limit(200, 2000)?).await?),
        "backup_tools" => out(forms::backup_tools()),
        "test_backup_connection" => out(forms::test_backup_connection(conn, arg(a, "conn")?).await?),
        "list_backup_databases" => out(forms::list_backup_databases(conn, arg(a, "conn")?).await?),
        "test_upload_target" => out(forms::test_upload_target(conn, arg(a, "profileId")?, arg(a, "target")?).await?),

        "list_retention_profiles" => out(RetentionRepo(conn).list().await?),
        "create_retention_profile" => out(RetentionRepo(conn).create(arg(a, "input")?).await?),
        "update_retention_profile" => out(RetentionRepo(conn).update(&id()?, arg(a, "input")?).await?),
        "set_retention_enabled" => out(RetentionRepo(conn).set_enabled(&id()?, arg(a, "enabled")?).await?),
        "delete_retention_profile" => out(RetentionRepo(conn).delete(&id()?).await?),
        "run_retention_now" => {
            let p = RetentionRepo(conn).get(&id()?).await?;
            let run = kyrios_core::retention::repo::run_and_record(conn, &p).await?;
            WebHooks.on_retention_finished(&run);
            out(run)
        }
        "preview_retention" => out(kyrios_core::retention::repo::preview(&arg::<String>(a, "folder")?, &arg(a, "policy")?).await?),
        "analyze_retention_folder" => out(kyrios_core::retention::repo::analyze_folder(&arg::<String>(a, "folder")?, &arg(a, "policy")?).await?),
        "retention_history" => out(RetentionRepo(conn).history(limit(200, 1000)?).await?),

        "list_sync_profiles" => out(SyncRepo(conn).list().await?),
        "create_sync_profile" => out(SyncRepo(conn).create(arg(a, "input")?).await?),
        "update_sync_profile" => out(SyncRepo(conn).update(&id()?, arg(a, "input")?).await?),
        "set_sync_enabled" => out(SyncRepo(conn).set_enabled(&id()?, arg(a, "enabled")?).await?),
        "delete_sync_profile" => out(SyncRepo(conn).delete(&id()?).await?),
        "run_sync_now" => {
            let p = SyncRepo(conn).get(&id()?).await?;
            let run = kyrios_core::sync::run::run_and_record(conn, &p, "web", &WebHooks).await?;
            WebHooks.on_sync_finished(&run);
            out(run)
        }
        "preview_sync" => out(kyrios_core::sync::run::preview(&SyncRepo(conn).get(&id()?).await?).await?),
        "sync_history" => out(SyncRepo(conn).history(limit(200, 1000)?).await?),
        "test_sync_destination" => out(forms::test_sync_destination(conn, arg(a, "dest")?, arg(a, "password")?, arg(a, "profileId")?).await?),

        "read_logs" => {
            let kind: logs::LogKind = arg(a, "kind")?;
            let days = arg::<Option<u32>>(a, "days")?.unwrap_or(7).min(logs::KEEP_DAYS as u32);
            let lim = arg::<Option<usize>>(a, "limit")?.unwrap_or(2000).min(20_000);
            let entries = tokio::task::spawn_blocking(move || logs::read(&logs::log_dir(), kind, days, lim, Local::now().date_naive()))
                .await
                .map_err(|e| Error::Io(std::io::Error::other(e)))?;
            out(entries)
        }
        "network_status" => out(net.status().await),
        "network_start" => out(net.start().await?),
        "network_stop" => out(net.stop().await?),
        "network_overview" => out(net.overview().await?),
        "network_folders" => out(net.folders().await?),
        "network_save_folder" => out(net.save_folder(&arg::<Value>(a, "folder")?).await?),
        "network_delete_folder" => out(net.delete_folder(&id()?).await?),
        "network_rescan" => out(net.rescan(&id()?).await?),
        "network_ignores" => out(net.ignores(&id()?).await?),
        "network_save_ignores" => out(net.save_ignores(&id()?, &arg::<Vec<String>>(a, "lines")?).await?),
        "network_devices" => out(net.devices().await?),
        // No painel a identidade é a da sessão: não há segundo login nem logout da rede.
        "network_identity" => out(Some(ctx.actor)),
        // O serviço é LocalSystem: instala direto, com o mesmo script conferido por hash.
        "network_install" => {
            kyrios_core::syncthing::installer::install().await?;
            out(net.status().await)
        }
        "network_folder_hooks" => out(kyrios_core::syncthing::hooks::HooksRepo(conn).get(&id()?).await?),
        "network_save_folder_hooks" => out(net.save_folder_hooks(&arg(a, "hooks")?).await?),
        "network_compress_now" => out(net.compress_now(&id()?).await?),
        "network_restore_archive" => out(net.restore_archive(&id()?).await?),
        "network_authorize" => out(net.authorize(&arg::<String>(a, "deviceId")?, &arg::<String>(a, "name")?, ctx.actor).await?),
        "network_revoke" => out(net.revoke(&arg::<String>(a, "deviceId")?, Some(ctx.actor)).await?),

        "nssm_status" => out(match kyrios_core::nssm::find() {
            Some(path) => {
                let version = kyrios_core::nssm::Nssm { path: path.clone() }.version().await;
                kyrios_core::nssm::NssmStatus { installed: true, path: Some(path), version }
            }
            None => kyrios_core::nssm::NssmStatus { installed: false, path: None, version: String::new() },
        }),
        "nssm_list" => out(nssm_tool()?.list().await?),
        "nssm_apply" => {
            // O serviço já roda como LocalSystem: sem UAC, mas com a mesma validação
            // (e o serviço do próprio Kyrios continua protegido por ela).
            let op: kyrios_core::nssm::Op = arg(a, "op")?;
            op.validate()?;
            let t = nssm_tool()?;
            t.apply(&op).await?;
            out(t.info(op.name()).await)
        }
        _ => Err(Error::Validation(format!("unknown command {cmd}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn todo_comando_conhecido_tem_escopo_do_catalogo() {
        let all = crate::perms::expand(&["*"]);
        for c in ["list_tasks", "run_task_now", "delete_backup_profile", "read_logs", "test_sync_destination", "preview_retention"] {
            assert!(all.contains(scope(c).unwrap()), "{c}");
        }
        assert!(scope("update_install").is_none() && scope("service_control").is_none() && scope("export_logs").is_none());
        assert!(mutates("run_task_now") && mutates("test_backup_connection"));
        assert!(!mutates("list_tasks") && !mutates("read_logs") && !mutates("sync_history"));
    }
}
