//! Execuções ao vivo e agenda pelo painel: só leitura, com o mesmo filtro em
//! todas as rotas — cada item só aparece para quem pode ver a tela dele.
//!
//! O Electron liberava `/api/runs` inteiro com `runs:view`: quem tinha só
//! tarefas via a saída ao vivo de um backup (nomes de banco, servidor,
//! caminhos). Aqui `runs:view` abre a barra e `<tela>:view` abre cada
//! execução; no calendário, `calendar:view` e o tipo do item.

use axum::extract::{Path, Query, State};
use axum::Json;
use chrono::{DateTime, Local, Utc};
use kyrios_core::runs::{self, RunKind};
use kyrios_core::schedule::advisor::{self, Exclude, PendingSchedule};
use kyrios_core::schedule::calendar;
use kyrios_core::schedule::{collect_sources, ScheduleKind};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::error::{internal, ApiError, ApiResult};
use crate::server::{User, WebState};

/// Tela do catálogo de escopos dona de cada tipo.
pub fn run_screen(k: RunKind) -> &'static str {
    match k {
        RunKind::Task => "tasks",
        RunKind::Backup => "backups",
        RunKind::Sync => "sync",
        RunKind::Retention => "retention",
        RunKind::Memory => "memory",
    }
}

pub fn schedule_screen(k: ScheduleKind) -> &'static str {
    match k {
        ScheduleKind::Task => "tasks",
        ScheduleKind::Backup => "backups",
        ScheduleKind::Sync => "sync",
        ScheduleKind::Retention => "retention",
    }
}

fn can(user: &User, screen: &str, action: &str) -> bool {
    user.scopes.contains(&format!("{screen}:{action}"))
}

fn to_json<T: serde::Serialize>(v: T) -> ApiResult<Json<Value>> {
    Ok(Json(serde_json::to_value(v).map_err(internal)?))
}

// ─── Execuções ───

pub async fn runs_active(State(st): State<WebState>, user: User) -> ApiResult<Json<Value>> {
    user.need("runs:view")?;
    let list: Vec<_> = runs::active(st.conn()).await?.into_iter().filter(|r| can(&user, run_screen(r.kind), "view")).collect();
    to_json(list)
}

pub async fn runs_recent(State(st): State<WebState>, user: User) -> ApiResult<Json<Value>> {
    user.need("runs:view")?;
    let list: Vec<_> = runs::recent(st.conn()).await?.into_iter().filter(|r| can(&user, run_screen(r.kind), "view")).collect();
    to_json(list)
}

#[derive(Deserialize)]
pub struct SinceQ {
    since: Option<i64>,
}

/// Execução de um tipo que a conta não vê: 403 auditado (o id é aleatório,
/// então quem pede um id alheio está tentando o que não pode).
pub async fn run_detail(State(st): State<WebState>, user: User, Path(id): Path<String>, Query(q): Query<SinceQ>) -> ApiResult<Json<Value>> {
    user.need("runs:view")?;
    let d = runs::detail(st.conn(), &id, q.since.unwrap_or(0).max(0)).await?;
    if let Some(d) = &d {
        user.need(&format!("{}:view", run_screen(d.summary.kind)))?;
    }
    to_json(d)
}

/// O selo de uma linha da lista. Mesmo id em tipos diferentes (ids vindos do
/// Electron podem repetir) não vaza: o tipo sem escopo vira "nada rodando".
pub async fn run_for_target(State(st): State<WebState>, user: User, Path(target): Path<String>) -> ApiResult<Json<Value>> {
    user.need("runs:view")?;
    let r = runs::for_target(st.conn(), &target).await?.filter(|r| can(&user, run_screen(r.kind), "view"));
    to_json(r)
}

// ─── Agenda ───

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CalendarQ {
    from: DateTime<Utc>,
    to: DateTime<Utc>,
    include_disabled: Option<bool>,
}

/// Mesma conta do `calendar::build`, com as fontes e o passado filtrados
/// pelo tipo antes de montar: totais e carga por hora também não contam o
/// que a conta não vê.
pub async fn calendar_get(State(st): State<WebState>, user: User, Query(q): Query<CalendarQ>) -> ApiResult<Json<Value>> {
    user.need("calendar:view")?;
    let visible = |k: ScheduleKind| can(&user, schedule_screen(k), "view");
    let (from, to) = calendar::normalize_range(q.from, q.to);
    let now = Local::now();
    let sources: Vec<_> = collect_sources(st.conn()).await?.into_iter().filter(|s| visible(s.kind)).collect();
    let past = if from < now {
        calendar::past_occurrences(st.conn(), from.with_timezone(&Utc), to.min(now).with_timezone(&Utc)).await?.into_iter().filter(|o| visible(o.kind)).collect()
    } else {
        vec![]
    };
    to_json(calendar::assemble(&sources, past, from, to, now, q.include_disabled.unwrap_or(false)))
}

#[derive(Deserialize)]
pub struct ConflictBody {
    expression: String,
    exclude: Option<Exclude>,
    pending: Option<Vec<PendingSchedule>>,
}

/// Ajuda do formulário de agenda: pede escrita em alguma das telas com cron.
/// A colisão é calculada contra TODOS os itens (senão a sugestão cairia em
/// cima de um backup invisível), mas nome, id e cron de um tipo que a conta
/// não vê saem em branco: ela sabe que colide, não com o quê.
pub async fn schedule_conflicts(State(st): State<WebState>, user: User, Json(b): Json<ConflictBody>) -> ApiResult<Json<Value>> {
    const EDITORS: [&str; 4] = ["tasks:write", "backups:write", "sync:write", "retention:write"];
    if !EDITORS.iter().any(|s| user.scopes.contains(*s)) {
        user.audit("web.forbidden", json!({ "scope": EDITORS.join("|") }), "denied");
        return Err(ApiError::forbidden());
    }
    let sources = collect_sources(st.conn()).await?;
    let pending: Vec<_> = b.pending.unwrap_or_default().into_iter().take(200).collect();
    let mut advice = advisor::advise(&b.expression, &sources, &pending, b.exclude.as_ref(), Local::now())?;
    for c in advice.conflicts.iter_mut().filter(|c| !c.pending && !can(&user, schedule_screen(c.kind), "view")) {
        c.id.clear();
        c.name.clear();
        c.cron.clear();
    }
    to_json(advice)
}

// ─── Erros do navegador ───

#[derive(Deserialize)]
pub struct RendererError {
    message: String,
    stack: Option<String>,
    source: Option<String>,
}

/// Erro de tela no navegador vai para o mesmo log que o da janela, com autor
/// e IP (quem manda texto para o log do servidor fica identificado).
/// Tamanho cortado e o limite por IP valem: ninguém enche o disco por aqui.
pub async fn renderer_error(user: User, Json(b): Json<RendererError>) -> Json<Value> {
    let cut = |s: &str, n: usize| s.chars().take(n).collect::<String>();
    tracing::error!(
        target: "renderer",
        via = user.via_str(),
        actor = %user.name,
        ip = %user.ip_text(),
        source = %cut(b.source.as_deref().unwrap_or(""), 300),
        stack = %cut(b.stack.as_deref().unwrap_or(""), 4000),
        "erro na tela: {}",
        cut(&b.message, 1000)
    );
    Json(json!(null))
}
