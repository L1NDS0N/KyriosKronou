//! Tarefas, backups, sincronismos e retenções: listar, mostrar, ligar,
//! criar, editar e remover pelos repositórios do núcleo (a mesma validação da
//! janela). Serviços NSSM: só leitura.

use std::collections::HashMap;
use std::path::Path;

use chrono::{DateTime, Utc};
use libsql::Connection;
use serde_json::{json, Value};

use kyrios_core::backup::repo::BackupRepo;
use kyrios_core::backup::{BackupProfileInput, BackupProfileView};
use kyrios_core::model::TaskInput;
use kyrios_core::repo::{HistoryRepo, TaskRepo};
use kyrios_core::retention::repo::{RetentionInput, RetentionRepo};
use kyrios_core::retarget;
use kyrios_core::runs::RunKind;
use kyrios_core::sync::{SyncInput, SyncRepo};

use crate::i18n::t;
use crate::{audit, csv, emit_export, exit, fmt_time, parse_input, read_input, CliError, CliResult, Ctx, Export, Lang, Out};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Task,
    Backup,
    Sync,
    Retention,
}

impl Kind {
    pub fn label_key(self) -> &'static str {
        match self {
            Kind::Task => "kind.task",
            Kind::Backup => "kind.backup",
            Kind::Sync => "kind.sync",
            Kind::Retention => "kind.retention",
        }
    }
    pub fn run_kind(self) -> RunKind {
        match self {
            Kind::Task => RunKind::Task,
            Kind::Backup => RunKind::Backup,
            Kind::Sync => RunKind::Sync,
            Kind::Retention => RunKind::Retention,
        }
    }
    /// Tela do catálogo de escopos (`kyrios_core::perms`).
    pub fn screen(self) -> &'static str {
        match self {
            Kind::Task => "tasks",
            Kind::Backup => "backups",
            Kind::Sync => "sync",
            Kind::Retention => "retention",
        }
    }
    /// Nome na auditoria (`cli.task.run`...), estável.
    pub fn audit_name(self) -> &'static str {
        match self {
            Kind::Task => "task",
            Kind::Backup => "backup",
            Kind::Sync => "sync",
            Kind::Retention => "retention",
        }
    }
}

/// O que as listas mostram de cada tipo, mais o JSON completo (sem senha).
pub struct Item {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub cron: String,
    pub last_run: Option<DateTime<Utc>>,
    pub last_status: Option<String>,
    pub value: Value,
}

fn to_value<T: serde::Serialize>(v: &T) -> CliResult<Value> {
    serde_json::to_value(v).map_err(|e| CliError::new(exit::ERROR, "error.json", e.to_string()))
}

pub async fn items(conn: &Connection, kind: Kind) -> CliResult<Vec<Item>> {
    let mut out = vec![];
    match kind {
        Kind::Task => {
            // A tarefa não guarda a última execução; vem do histórico.
            let mut last: HashMap<String, (DateTime<Utc>, String)> = HashMap::new();
            for h in HistoryRepo(conn).recent(kyrios_core::scheduler::HISTORY_KEEP, None).await? {
                last.entry(h.task_id.clone()).or_insert((h.started_at, h.status.as_str().into()));
            }
            for t in TaskRepo(conn).list().await? {
                let l = last.get(&t.id).cloned();
                out.push(Item { id: t.id.clone(), name: t.name.clone(), enabled: t.enabled, cron: t.cron_expression.clone(), last_run: l.as_ref().map(|l| l.0), last_status: l.map(|l| l.1), value: to_value(&t)? });
            }
        }
        Kind::Backup => {
            for p in BackupRepo(conn).list().await? {
                let (id, name, enabled, cron, last_run, last_status) = (p.id.clone(), p.name.clone(), p.enabled, p.cron_expression.clone(), p.last_run, p.last_status.clone());
                out.push(Item { id, name, enabled, cron, last_run, last_status, value: to_value(&BackupProfileView::from(p.clone()))? });
            }
        }
        Kind::Sync => {
            for p in SyncRepo(conn).list().await? {
                out.push(Item { id: p.id.clone(), name: p.name.clone(), enabled: p.enabled, cron: p.cron_expression.clone(), last_run: p.last_run, last_status: p.last_status.clone(), value: to_value(&p)? });
            }
        }
        Kind::Retention => {
            for p in RetentionRepo(conn).list().await? {
                out.push(Item { id: p.id.clone(), name: p.name.clone(), enabled: p.enabled, cron: p.cron_expression.clone(), last_run: p.last_run, last_status: p.last_status.clone(), value: to_value(&p)? });
            }
        }
    }
    Ok(out)
}

/// Por ID exato, senão por nome exato (sem diferenciar maiúsculas).
pub async fn resolve(conn: &Connection, kind: Kind, target: &str, lang: Lang) -> CliResult<Item> {
    let mut all = items(conn, kind).await?;
    if let Some(i) = all.iter().position(|i| i.id == target) {
        return Ok(all.swap_remove(i));
    }
    let lower = target.to_lowercase();
    let mut hits: Vec<Item> = all.into_iter().filter(|i| i.name.to_lowercase() == lower).collect();
    match hits.len() {
        1 => Ok(hits.pop().expect("um")),
        0 => Err(CliError::new(exit::NOT_FOUND, "cli.notFound", t(lang, "err.notFound", &[&t(lang, kind.label_key(), &[]), target]))),
        _ => Err(CliError::new(exit::USAGE, "cli.ambiguous", t(lang, "err.ambiguous", &[target]))),
    }
}

fn row(o: &Out<'_>, i: &Item) -> Vec<String> {
    let yn = if i.enabled { o.t("yes", &[]) } else { o.t("no", &[]) };
    let none = o.t("none", &[]);
    let last = match (&i.last_run, &i.last_status) {
        (Some(t), Some(s)) => format!("{} {s}", fmt_time(*t)),
        (Some(t), None) => fmt_time(*t),
        _ => none.clone(),
    };
    vec![i.name.clone(), yn, if i.cron.is_empty() { none } else { i.cron.clone() }, last, i.id.clone()]
}

const HEADERS: [&str; 5] = ["col.name", "col.enabled", "col.schedule", "col.lastRun", "col.id"];

pub async fn list(kind: Kind, ctx: &Ctx, o: &mut Out<'_>, export: Export) -> CliResult {
    let all = items(&ctx.conn, kind).await?;
    if export.csv {
        let rows: Vec<Vec<String>> = all
            .iter()
            .map(|i| vec![i.id.clone(), i.name.clone(), i.enabled.to_string(), i.cron.clone(), i.last_run.map(|t| t.to_rfc3339()).unwrap_or_default(), i.last_status.clone().unwrap_or_default()])
            .collect();
        return emit_export(ctx, o, &export, csv(&["id", "name", "enabled", "cronExpression", "lastRun", "lastStatus"], &rows));
    }
    if o.json {
        let v = crate::scrub(Value::Array(all.into_iter().map(|i| i.value).collect()));
        return match &export.output {
            Some(_) => emit_export(ctx, o, &export, serde_json::to_string_pretty(&v).unwrap_or_default() + "\n"),
            None => o.value(v),
        };
    }
    let rows: Vec<Vec<String>> = all.iter().map(|i| row(o, i)).collect();
    o.table(&HEADERS, &rows)
}

pub async fn show(kind: Kind, ctx: &Ctx, o: &mut Out<'_>, target: &str) -> CliResult {
    let item = resolve(&ctx.conn, kind, target, o.lang).await?;
    if o.json {
        return o.value(item.value);
    }
    // Humano: o JSON completo também, que é o que `update --from-file` aceita.
    let r = row(o, &item);
    o.table(&HEADERS, &[r])?;
    let body = serde_json::to_string_pretty(&crate::scrub(item.value)).unwrap_or_default();
    o.line(&body)
}

async fn set_enabled_core(conn: &Connection, kind: Kind, id: &str, enabled: bool) -> kyrios_core::Result<()> {
    match kind {
        Kind::Task => TaskRepo(conn).set_enabled(id, enabled).await.map(drop),
        Kind::Backup => BackupRepo(conn).set_enabled(id, enabled).await.map(drop),
        Kind::Sync => SyncRepo(conn).set_enabled(id, enabled).await.map(drop),
        Kind::Retention => RetentionRepo(conn).set_enabled(id, enabled).await.map(drop),
    }
}

/// Resultado do núcleo para a auditoria e depois para a saída.
fn audited<T>(ctx: &Ctx, action: &str, detail: Value, r: kyrios_core::Result<T>) -> CliResult<T> {
    match r {
        Ok(v) => {
            audit(ctx, action, detail, "success");
            Ok(v)
        }
        Err(e) => {
            audit(ctx, action, json!({ "target": detail, "error": e.code() }), "failure");
            Err(e.into())
        }
    }
}

async fn finish_with(kind: Kind, ctx: &Ctx, o: &mut Out<'_>, id: &str, msg_key: &str) -> CliResult {
    let item = resolve(&ctx.conn, kind, id, o.lang).await?;
    if o.json {
        return o.value(item.value);
    }
    let msg = o.t(msg_key, &[&o.t(kind.label_key(), &[]), &item.name, &item.id]);
    o.line(&msg)
}

pub async fn set_enabled(kind: Kind, ctx: &Ctx, o: &mut Out<'_>, target: &str, enabled: bool) -> CliResult {
    let item = resolve(&ctx.conn, kind, target, o.lang).await?;
    let action = format!("cli.{}.enabled", kind.audit_name());
    audited(ctx, &action, json!({ "id": item.id, "name": item.name, "enabled": enabled }), set_enabled_core(&ctx.conn, kind, &item.id, enabled).await)?;
    finish_with(kind, ctx, o, &item.id, if enabled { "done.enabled" } else { "done.disabled" }).await
}

/// Valida e grava pelo repositório do tipo; devolve (id, nome).
async fn save(ctx: &Ctx, kind: Kind, id: Option<&str>, text: &str, lang: Lang) -> CliResult<kyrios_core::Result<(String, String)>> {
    let conn = &ctx.conn;
    // Conta com escopos não leva a senha guardada para outro servidor
    // (`kyrios_core::retarget`), igual ao painel web.
    let retype = |needs: bool| match needs && !ctx.rights.is_full() {
        true => Err(CliError::new(exit::REFUSED, "cli.passwordRequired", t(lang, "err.passwordRequired", &[]))),
        false => Ok(()),
    };
    Ok(match kind {
        Kind::Task => {
            let input: TaskInput = parse_input(lang, text)?;
            let repo = TaskRepo(conn);
            match id {
                Some(id) => repo.update(id, input).await,
                None => repo.create(input).await,
            }
            .map(|t| (t.id, t.name))
        }
        Kind::Backup => {
            let input: BackupProfileInput = parse_input(lang, text)?;
            let repo = BackupRepo(conn);
            match id {
                Some(id) => {
                    retype(retarget::backup_needs_password(&repo.get(id).await?, &input))?;
                    repo.update(id, input).await
                }
                None => repo.create(input).await,
            }
            .map(|p| (p.id, p.name))
        }
        Kind::Sync => {
            let input: SyncInput = parse_input(lang, text)?;
            let repo = SyncRepo(conn);
            match id {
                Some(id) => {
                    retype(retarget::sync_needs_password(&repo.get(id).await?, &input))?;
                    repo.update(id, input).await
                }
                None => repo.create(input).await,
            }
            .map(|p| (p.id, p.name))
        }
        Kind::Retention => {
            let input: RetentionInput = parse_input(lang, text)?;
            let repo = RetentionRepo(conn);
            match id {
                Some(id) => repo.update(id, input).await,
                None => repo.create(input).await,
            }
            .map(|p| (p.id, p.name))
        }
    })
}

/// Nome que vai para a auditoria: só o `name` do JSON, nunca o corpo.
fn input_name(text: &str) -> Value {
    serde_json::from_str::<Value>(text).ok().and_then(|v| v.get("name").cloned()).unwrap_or(Value::Null)
}

pub async fn create(kind: Kind, ctx: &Ctx, o: &mut Out<'_>, file: &Path) -> CliResult {
    let text = read_input(ctx, o.lang, file)?;
    let action = format!("cli.{}.create", kind.audit_name());
    let r = save(ctx, kind, None, &text, o.lang).await?;
    let (id, _) = audited(ctx, &action, json!({ "name": input_name(&text) }), r)?;
    finish_with(kind, ctx, o, &id, "done.created").await
}

pub async fn update(kind: Kind, ctx: &Ctx, o: &mut Out<'_>, target: &str, file: &Path) -> CliResult {
    let item = resolve(&ctx.conn, kind, target, o.lang).await?;
    let text = read_input(ctx, o.lang, file)?;
    let action = format!("cli.{}.update", kind.audit_name());
    let r = save(ctx, kind, Some(&item.id), &text, o.lang).await?;
    audited(ctx, &action, json!({ "id": item.id, "name": input_name(&text) }), r)?;
    finish_with(kind, ctx, o, &item.id, "done.updated").await
}

pub async fn delete(kind: Kind, ctx: &Ctx, o: &mut Out<'_>, target: &str, yes: bool) -> CliResult {
    let item = resolve(&ctx.conn, kind, target, o.lang).await?;
    if !yes {
        return Err(CliError::new(exit::REFUSED, "cli.deleteNeedsYes", o.t("err.deleteNeedsYes", &[])));
    }
    let action = format!("cli.{}.delete", kind.audit_name());
    let r = match kind {
        Kind::Task => TaskRepo(&ctx.conn).delete(&item.id).await,
        Kind::Backup => BackupRepo(&ctx.conn).delete(&item.id).await,
        Kind::Sync => SyncRepo(&ctx.conn).delete(&item.id).await,
        Kind::Retention => RetentionRepo(&ctx.conn).delete(&item.id).await,
    };
    audited(ctx, &action, json!({ "id": item.id, "name": item.name }), r)?;
    if o.json {
        return o.value(json!({ "deleted": item.id }));
    }
    let msg = o.t("done.deleted", &[&o.t(kind.label_key(), &[]), &item.name]);
    o.line(&msg)
}

/// Serviços NSSM, só leitura. A linha de argumentos (AppParameters) não sai:
/// pode levar senha do aplicativo; a saída diz só se existe.
pub async fn services(ctx: &Ctx, o: &mut Out<'_>, name: Option<String>) -> CliResult {
    use kyrios_core::nssm::{validate_name, Nssm};
    ctx.need(o, "services", "view")?;
    let path = ctx.nssm.clone().ok_or_else(|| CliError::new(exit::REFUSED, "services.nssmNotFound", o.t("err.nssmMissing", &[])))?;
    let nssm = Nssm { path };
    let list = match &name {
        Some(n) => {
            validate_name(n)?;
            match nssm.info(n).await {
                Some(i) => vec![i],
                None => return Err(CliError::new(exit::NOT_FOUND, "cli.notFound", o.t("err.notFound", &["NSSM", n]))),
            }
        }
        None => nssm.list().await?,
    };
    let values: Vec<Value> = list
        .iter()
        .map(|s| {
            let p = &s.params;
            json!({
                "name": s.name, "state": s.state, "application": p.application, "hasParameters": !p.parameters.is_empty(),
                "directory": p.directory, "displayName": p.display_name, "description": p.description,
                "stdout": p.stdout, "stderr": p.stderr, "startup": p.startup,
            })
        })
        .collect();
    if o.json {
        return o.value(if name.is_some() { values.into_iter().next().unwrap_or(Value::Null) } else { Value::Array(values) });
    }
    let str_of = |v: &Value| v.as_str().map(String::from).unwrap_or_else(|| v.to_string().trim_matches('"').to_string());
    let rows: Vec<Vec<String>> = values.iter().map(|v| vec![str_of(&v["name"]), str_of(&v["state"]), str_of(&v["startup"]), str_of(&v["application"])]).collect();
    o.table(&["col.name", "col.state", "col.startup", "col.application"], &rows)
}
