//! Execução: planejar → conectar → copiar/apagar → retenção no destino.

use std::time::Instant;

use chrono::Utc;
use libsql::Connection;
use serde::Serialize;

use super::dest::Session;
use super::planner::{self, compile_excludes, SyncPlan};
use super::repo::{check_paths, SyncProfile, SyncRepo, SyncRun};
use crate::model::{HistoryEntry, RunStatus};
use crate::retention::fs::{scan_all, validate_folder, Failure, Scan};
use crate::retention::plan::{plan_deletion, Verdict};
use crate::retention::policy::{compile, Policy};
use crate::retention::repo::{try_lock, unlock};
use crate::{secrets, Error, Result};

const FAILED_KEEP: usize = 200;

/// Quem acompanha a execução (janela: barra de progresso; serviço: log).
pub trait SyncObserver: Send + Sync {
    fn progress(&self, _p: &SyncProfile, _done: usize, _total: usize, _rel: &str) {}
}
pub struct NoObserver;
impl SyncObserver for NoObserver {}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncPreview {
    pub plan: SyncPlan,
    /// O que a retenção apagaria no destino DEPOIS da cópia (destino atual,
    /// menos o espelho, mais o que a cópia levaria com a data da origem).
    pub retention: Vec<Verdict>,
    pub retention_bytes: u64,
}

async fn scan_source(path: &str) -> Result<Scan> {
    let root = validate_folder(path).map_err(|c| Error::Sync(c.replace("retention.folder", "sync.source")))?;
    tokio::task::spawn_blocking(move || scan_all(&root)).await.map_err(|e| Error::Sync(e.to_string()))?.map_err(Error::Io)
}

fn password(p: &SyncProfile) -> Result<String> {
    secrets::unprotect(&p.password)
}

async fn make_plan(p: &SyncProfile, session: &mut Session) -> Result<SyncPlan> {
    check_paths(&p.source_path, &p.dest).map_err(Error::Sync)?;
    let source = scan_source(&p.source_path).await?;
    let dest = session.list().await.map_err(Error::Sync)?;
    let plan = planner::plan(source, dest, p.mode, p.mirror, &compile_excludes(&p.excludes));
    // Origem vazia com espelho = apagar o destino inteiro. Quase sempre é
    // disco desmontado ou pasta errada, nunca a intenção: recusa.
    if p.mirror && plan.total_source == 0 && !plan.delete.is_empty() {
        return Err(Error::Sync("sync.mirrorEmptySource".into()));
    }
    Ok(plan)
}

fn retention_after(plan: &SyncPlan, dest_now: Vec<crate::retention::plan::FileEntry>, policy: &Policy) -> Result<Vec<Verdict>> {
    let c = compile(policy).map_err(|e| Error::Sync(e.code()))?;
    let gone: std::collections::HashSet<&str> = plan.delete.iter().map(|d| d.rel.as_str()).collect();
    let mut files: std::collections::BTreeMap<String, crate::retention::plan::FileEntry> =
        dest_now.into_iter().filter(|f| !gone.contains(f.rel.as_str())).map(|f| (f.rel.clone(), f)).collect();
    for c in &plan.copy {
        files.insert(c.rel.clone(), crate::retention::plan::FileEntry { rel: c.rel.clone(), size: c.size, mtime_ms: c.mtime_ms });
    }
    Ok(plan_deletion(files.into_values().collect(), &c, Utc::now().timestamp_millis()).delete)
}

/// Simulação completa, sem escrever nada (nem no destino remoto).
pub async fn preview(p: &SyncProfile) -> Result<SyncPreview> {
    let pw = password(p)?;
    let (mut s, _) = Session::open(&p.dest, &pw).await.map_err(Error::Sync)?;
    let res = async {
        let plan = make_plan(p, &mut s).await?;
        let retention = if p.retention.enabled { retention_after(&plan, s.list().await.map_err(Error::Sync)?, &p.retention)? } else { vec![] };
        let retention_bytes = retention.iter().map(|v| v.size).sum();
        Ok(SyncPreview { plan, retention, retention_bytes })
    }
    .await;
    s.close().await;
    res
}

fn fail(run: &mut SyncRun, rel: &str, message: String) {
    if run.failed.len() < FAILED_KEEP {
        run.failed.push(Failure { rel: rel.into(), message });
    } else {
        run.failed_truncated = true;
    }
}

async fn execute(p: &SyncProfile, run: &mut SyncRun, obs: &dyn SyncObserver) -> Result<Option<String>> {
    let pw = password(p)?;
    let (mut s, learned) = Session::open(&p.dest, &pw).await.map_err(Error::Sync)?;
    let outcome = async {
        let plan = make_plan(p, &mut s).await?;
        (run.skipped, run.total_source) = (plan.skipped, plan.total_source);
        for u in &plan.unreadable {
            fail(run, u, "sync.sourceUnreadable".into());
        }
        let total = plan.copy.len() + plan.delete.len();
        let root = std::path::PathBuf::from(&p.source_path);
        for (i, c) in plan.copy.iter().enumerate() {
            obs.progress(p, i, total, &c.rel);
            match s.put(&root.join(&c.rel), &c.rel, c.mtime_ms).await {
                Ok(()) => (run.copied, run.copied_bytes) = (run.copied + 1, run.copied_bytes + c.size),
                Err(m) => fail(run, &c.rel, m),
            }
        }
        for (i, d) in plan.delete.iter().enumerate() {
            obs.progress(p, plan.copy.len() + i, total, &d.rel);
            match s.delete(&d.rel).await {
                Ok(()) => {
                    run.deleted += 1;
                    tracing::info!(target: "audit", profile = %p.name, rel = %d.rel, "sincronismo espelhou exclusão");
                }
                Err(m) => fail(run, &d.rel, m),
            }
        }
        // Retenção depois da cópia: o que acabou de chegar nunca é apagado
        // pelo espelho da mesma execução. Falha aqui não desfaz a cópia; vira
        // aviso na execução.
        if p.retention.enabled {
            let doomed = match s.list().await.map_err(Error::Sync).and_then(|now| {
                let c = compile(&p.retention).map_err(|e| Error::Sync(e.code()))?;
                Ok(plan_deletion(now, &c, Utc::now().timestamp_millis()).delete)
            }) {
                Ok(d) => d,
                Err(e) => {
                    run.retention_error = Some(code_of(e));
                    vec![]
                }
            };
            for v in doomed {
                match s.delete(&v.rel).await {
                    Ok(()) => {
                        (run.retention_deleted, run.retention_freed) = (run.retention_deleted + 1, run.retention_freed + v.size);
                        tracing::info!(target: "audit", profile = %p.name, rel = %v.rel, reason = %v.reason, "retenção do sincronismo apagou");
                    }
                    Err(m) => fail(run, &v.rel, m),
                }
            }
        }
        Ok(())
    }
    .await;
    s.close().await;
    outcome.map(|()| learned.host_key)
}

fn code_of(e: Error) -> String {
    match e {
        Error::Sync(c) | Error::Retention(c) => c,
        other => other.code().into(),
    }
}

/// Executa e grava. Erro do trabalho vira execução `error` no histórico;
/// só falha de banco sobe como `Err`.
pub async fn run_and_record(conn: &Connection, p: &SyncProfile, trigger: &str, obs: &dyn SyncObserver) -> Result<SyncRun> {
    let _work = crate::scheduler::WorkGuard::new();
    let clock = Instant::now();
    let mut run = SyncRun {
        id: uuid::Uuid::new_v4().to_string(), profile_id: p.id.clone(), profile_name: p.name.clone(), dest: p.dest.label(), started_at: Utc::now(),
        duration_ms: 0, trigger: trigger.into(), status: "error".into(), copied: 0, copied_bytes: 0, deleted: 0, skipped: 0, total_source: 0,
        failed: vec![], failed_truncated: false, retention_deleted: 0, retention_freed: 0, retention_error: None, error: None,
    };
    let key = format!("sync:{}", p.id);
    let pid = std::process::id();
    let live = crate::runs::start(conn, crate::runs::RunKind::Sync, &p.id, &p.name).await;
    live.step(&format!("runs.step.sync|{}", run.dest));
    // Erros de banco (trava, chave) só sobem depois do `finish`: saindo por
    // `?` antes, a execução ficava "rodando" até virar abandonada.
    let mut db_result = Ok(());
    let locked = match try_lock(conn, &key, pid).await {
        Ok(l) => l,
        Err(e) => {
            live.finish(crate::runs::LiveStatus::Failed, e.code()).await;
            return Err(e);
        }
    };
    if !locked {
        (run.status, run.error) = ("busy".into(), Some("sync.busy".into()));
    } else {
        let outcome = execute(p, &mut run, &crate::runs::Tap { inner: obs, live: &live }).await;
        db_result = unlock(conn, &key, pid).await;
        match outcome {
            Ok(learned) => {
                run.status = if run.failed.is_empty() && run.retention_error.is_none() { "success" } else { "partial" }.into();
                if let (Some(k), Ok(())) = (learned, &db_result) {
                    db_result = SyncRepo(conn).pin_host_key(&p.id, &k).await;
                }
            }
            Err(e) => run.error = Some(code_of(e)),
        }
    }
    run.duration_ms = clock.elapsed().as_millis() as u64;
    for f in &run.failed {
        live.output(crate::executor::Stream::Stderr, &format!("{}: {}", f.rel, f.message));
    }
    let status = match run.status.as_str() {
        "success" => crate::runs::LiveStatus::Success,
        "partial" => crate::runs::LiveStatus::Partial,
        _ => crate::runs::LiveStatus::Failed,
    };
    live.finish(status, run.error.as_deref().or(run.retention_error.as_deref()).unwrap_or("")).await;
    db_result?;
    SyncRepo(conn).record(&run).await?;
    Ok(run)
}

/// Sincronismos presos a uma tarefa que acabou de rodar. Só com sucesso,
/// salvo `trigger_on_failure`: um build quebrado não sobrescreve artefatos
/// bons.
pub async fn after_task(conn: &Connection, entry: &HistoryEntry, obs: &dyn SyncObserver) -> Result<Vec<SyncRun>> {
    let mut out = vec![];
    for p in SyncRepo(conn).for_task(&entry.task_id).await? {
        if !p.enabled || (entry.status != RunStatus::Success && !p.trigger_on_failure) {
            continue;
        }
        out.push(run_and_record(conn, &p, "task", obs).await?);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{Db, DbConfig};
    use crate::sync::{Destination, EngineKind, SyncInput};

    fn input(src: &str, dst: &str, mirror: bool) -> SyncInput {
        serde_json::from_value(serde_json::json!({
            "name": "Docs", "sourcePath": src, "dest": {"engine": "local", "path": dst},
            "mirror": mirror, "excludes": ["*.tmp"], "cronExpression": ""
        }))
        .unwrap()
    }

    fn w(p: &std::path::Path, body: &str) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, body).unwrap();
    }

    #[tokio::test]
    async fn sincroniza_incremental_espelha_e_registra() {
        let db = Db::open(&DbConfig::Memory).await.unwrap();
        let c = db.conn().clone();
        let (src, dst) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        w(&src.path().join("a.txt"), "1");
        w(&src.path().join("sub/b.txt"), "22");
        w(&src.path().join("lixo.tmp"), "x");
        w(&dst.path().join("velho.txt"), "old");
        w(&dst.path().join("guardado.tmp"), "x");
        let p = SyncRepo(&c).create(input(&src.path().display().to_string(), &dst.path().display().to_string(), true)).await.unwrap();

        let pv = preview(&p).await.unwrap();
        assert_eq!((pv.plan.copy.len(), pv.plan.delete.len()), (2, 1));

        let r = run_and_record(&c, &p, "manual", &NoObserver).await.unwrap();
        assert_eq!((r.status.as_str(), r.copied, r.deleted, r.copied_bytes), ("success", 2, 1, 3));
        assert!(dst.path().join("sub/b.txt").exists());
        assert!(!dst.path().join("velho.txt").exists());
        assert!(dst.path().join("guardado.tmp").exists(), "excluído não é espelhado");
        assert!(!dst.path().join("lixo.tmp").exists());

        let r2 = run_and_record(&c, &p, "manual", &NoObserver).await.unwrap();
        assert_eq!((r2.copied, r2.skipped), (0, 2), "segunda vez nada muda");
        assert_eq!(SyncRepo(&c).get(&p.id).await.unwrap().last_status.as_deref(), Some("success"));
        assert_eq!(SyncRepo(&c).history(10).await.unwrap().len(), 2);
    }

    /// Antes, o `?` da trava saía antes do `finish` e a execução ficava
    /// "rodando" até virar abandonada.
    #[tokio::test]
    async fn erro_de_banco_na_trava_termina_a_execucao() {
        let db = Db::open(&DbConfig::Memory).await.unwrap();
        let c = db.conn().clone();
        let (src, dst) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let p = SyncRepo(&c).create(input(&src.path().display().to_string(), &dst.path().display().to_string(), false)).await.unwrap();
        c.execute("DROP TABLE retention_locks", ()).await.unwrap();
        assert!(run_and_record(&c, &p, "manual", &NoObserver).await.is_err());
        assert!(crate::runs::active(&c).await.unwrap().is_empty());
        assert_eq!(crate::runs::recent(&c).await.unwrap()[0].status, crate::runs::LiveStatus::Failed);
    }

    #[tokio::test]
    async fn espelho_com_origem_vazia_nao_apaga_o_destino() {
        let db = Db::open(&DbConfig::Memory).await.unwrap();
        let c = db.conn().clone();
        let (src, dst) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        w(&dst.path().join("precioso.txt"), "x");
        let p = SyncRepo(&c).create(input(&src.path().display().to_string(), &dst.path().display().to_string(), true)).await.unwrap();
        let r = run_and_record(&c, &p, "manual", &NoObserver).await.unwrap();
        assert_eq!((r.status.as_str(), r.error.as_deref()), ("error", Some("sync.mirrorEmptySource")));
        assert!(dst.path().join("precioso.txt").exists());
    }

    /// Pasta sem permissão na origem: antes contava como apagada, e o espelho
    /// levava embora a cópia dela no destino, com status de sucesso.
    #[cfg(unix)]
    #[tokio::test]
    async fn espelho_com_subpasta_ilegivel_preserva_a_copia_e_avisa() {
        use std::os::unix::fs::PermissionsExt;
        let db = Db::open(&DbConfig::Memory).await.unwrap();
        let c = db.conn().clone();
        let (src, dst) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        w(&src.path().join("a.txt"), "1");
        w(&src.path().join("fechada/x.txt"), "1");
        w(&dst.path().join("fechada/x.txt"), "1");
        let closed = src.path().join("fechada");
        std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(0o000)).unwrap();
        if std::fs::read_dir(&closed).is_ok() {
            return; // root lê tudo; o planejador tem o teste puro
        }
        let p = SyncRepo(&c).create(input(&src.path().display().to_string(), &dst.path().display().to_string(), true)).await.unwrap();
        let r = run_and_record(&c, &p, "manual", &NoObserver).await.unwrap();
        std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!((r.status.as_str(), r.copied, r.deleted), ("partial", 1, 0));
        assert_eq!((r.failed[0].rel.as_str(), r.failed[0].message.as_str()), ("fechada", "sync.sourceUnreadable"));
        assert!(dst.path().join("fechada/x.txt").exists());
    }

    #[tokio::test]
    async fn recusa_caminhos_que_se_destroem() {
        let db = Db::open(&DbConfig::Memory).await.unwrap();
        let c = db.conn().clone();
        let root = tempfile::tempdir().unwrap();
        let (a, b) = (root.path().join("a"), root.path().join("a/b"));
        std::fs::create_dir_all(&b).unwrap();
        let repo = SyncRepo(&c);
        let err = |r: Result<crate::sync::SyncProfile>| r.unwrap_err().to_string();
        assert_eq!(err(repo.create(input(&a.display().to_string(), &b.display().to_string(), false)).await), "sync.destInsideSource");
        assert_eq!(err(repo.create(input(&b.display().to_string(), &a.display().to_string(), true)).await), "sync.sourceInsideDest");
        assert_eq!(err(repo.create(input(&a.display().to_string(), &crate::testutil::abs("/"), true)).await), "sync.destIsRoot");
        assert_eq!(err(repo.create(input(&root.path().join("x").display().to_string(), "/tmp/y", true)).await), "sync.sourceMissing");
        let mut ftp = input(&a.display().to_string(), "/bk", false);
        ftp.dest = Destination { engine: EngineKind::Ftp, path: "/bk".into(), ..Default::default() };
        assert_eq!(err(repo.create(ftp).await), "sync.hostRequired");
    }

    #[tokio::test]
    async fn retencao_no_destino_depois_da_copia_e_gatilho_de_tarefa() {
        let db = Db::open(&DbConfig::Memory).await.unwrap();
        let c = db.conn().clone();
        let (src, dst) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        w(&src.path().join(format!("bk-{}.zip", Utc::now().format("%Y%m%d"))), "novo");
        for d in ["20200101", "20200102"] {
            w(&dst.path().join(format!("bk-{d}.zip")), "velho");
        }
        let mut i = input(&src.path().display().to_string(), &dst.path().display().to_string(), false);
        i.retention = serde_json::from_value(serde_json::json!({"enabled": true, "dateSource": "names", "byAge": true, "keepDays": 30, "minKeep": 0})).unwrap();
        i.trigger_task_id = Some("t1".into());
        let p = SyncRepo(&c).create(i).await.unwrap();

        let pv = preview(&p).await.unwrap();
        assert_eq!(pv.retention.len(), 2);

        let mut entry = HistoryEntry { id: "h".into(), task_id: "t1".into(), task_name: "T".into(), started_at: Utc::now(), duration_ms: 1, status: RunStatus::Error, exit_code: Some(1), message: String::new(), stdout: String::new(), stderr: String::new() };
        assert!(after_task(&c, &entry, &NoObserver).await.unwrap().is_empty(), "tarefa falhou: não sincroniza");
        entry.status = RunStatus::Success;
        let runs = after_task(&c, &entry, &NoObserver).await.unwrap();
        assert_eq!((runs[0].trigger.as_str(), runs[0].copied, runs[0].retention_deleted, runs[0].retention_freed), ("task", 1, 2, 10));
        assert_eq!(std::fs::read_dir(dst.path()).unwrap().count(), 1);
    }

    #[tokio::test]
    async fn senha_nao_sai_no_json_e_edicao_mantem() {
        let db = Db::open(&DbConfig::Memory).await.unwrap();
        let c = db.conn().clone();
        let (src, dst) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let mut i = input(&src.path().display().to_string(), &dst.path().display().to_string(), false);
        i.password = Some("Sénh@".into());
        let p = SyncRepo(&c).create(i).await.unwrap();
        let json = serde_json::to_string(&p).unwrap();
        assert!(!json.contains("Sénh@") && !json.contains("dpapi") && !json.contains("plain:"), "{json}");
        assert!(p.has_password);
        let p2 = SyncRepo(&c).update(&p.id, input(&src.path().display().to_string(), &dst.path().display().to_string(), false)).await.unwrap();
        assert_eq!(secrets::unprotect(&p2.password).unwrap(), "Sénh@");
    }
}
