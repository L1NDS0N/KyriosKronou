//! Pedidos de "executar agora" vindos de fora do dono do lease (a CLI).
//!
//! Quem pede nunca executa: grava o pedido e o dono do lease (serviço ou
//! janela) o consome no tique seguinte, pelo mesmo `FireGuard` das execuções
//! agendadas. Assim um `cli tasks run` não toma o lease nem roda em paralelo
//! com a mesma tarefa no serviço — o mesmo caminho do `memory_cleanup_request`,
//! mas em tabela, porque aqui cabe mais de um pedido (um por alvo).

use chrono::Utc;
use libsql::{params, Connection, Row};
use serde::{Deserialize, Serialize};

use crate::runs::RunKind;
use crate::Result;

/// Pedido não consumido nesse tempo vence: sem dono vivo, ninguém executaria
/// horas depois algo que a pessoa pediu "agora".
pub const TTL_MS: i64 = 5 * 60 * 1000;
/// Pedidos terminados ficam um dia, para `--wait` e consulta.
const KEEP_MS: i64 = 24 * 60 * 60 * 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RequestStatus {
    Pending,
    /// Consumido pelo dono do lease e em execução.
    Running,
    Done,
    /// O alvo já estava rodando no dono: nada foi executado.
    Busy,
    /// Ninguém consumiu dentro de `TTL_MS`.
    Expired,
    /// O alvo foi removido antes de o pedido ser consumido.
    Missing,
}

impl RequestStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Running => "running",
            Self::Done => "done",
            Self::Busy => "busy",
            Self::Expired => "expired",
            Self::Missing => "missing",
        }
    }
    pub fn parse(s: &str) -> Self {
        match s {
            "running" => Self::Running,
            "done" => Self::Done,
            "busy" => Self::Busy,
            "expired" => Self::Expired,
            "missing" => Self::Missing,
            _ => Self::Pending,
        }
    }
    pub fn is_final(self) -> bool {
        !matches!(self, Self::Pending | Self::Running)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunRequest {
    pub id: String,
    pub kind: RunKind,
    pub target_id: String,
    pub requested_at: i64,
    /// Quem pediu (`cli:<usuário>`), para a auditoria.
    pub requested_by: String,
    pub status: RequestStatus,
    /// Papel e PID do processo que consumiu (`service:4711`).
    pub taken_by: Option<String>,
    /// Status da execução (`success`, `error`, `partial`...), quando terminou.
    pub run_status: Option<String>,
    pub message: Option<String>,
    pub finished_at: Option<i64>,
}

const COLS: &str = "id, kind, target_id, requested_at, requested_by, status, taken_by, run_status, message, finished_at";

fn from_row(r: &Row) -> Result<RunRequest> {
    Ok(RunRequest {
        id: r.get(0)?,
        kind: RunKind::parse(&r.get::<String>(1)?),
        target_id: r.get(2)?,
        requested_at: r.get(3)?,
        requested_by: r.get(4)?,
        status: RequestStatus::parse(&r.get::<String>(5)?),
        taken_by: r.get(6)?,
        run_status: r.get(7)?,
        message: r.get(8)?,
        finished_at: r.get(9)?,
    })
}

fn now_ms() -> i64 {
    Utc::now().timestamp_millis()
}

/// Pedido `running` cujo dono morreu (serviço parado ou reiniciado no meio)
/// nunca seria fechado: o `run` seguinte do mesmo alvo o receberia de volta
/// como "em curso" e o `--wait` esperaria uma execução que não existe.
async fn close_orphans(tx: &Connection, now_ms: i64, pid_alive: impl Fn(u32) -> bool) -> Result<()> {
    let mut rows = tx.query("SELECT id, taken_by FROM run_requests WHERE status = 'running'", ()).await?;
    let mut dead = vec![];
    while let Some(r) = rows.next().await? {
        let pid = r.get::<Option<String>>(1)?.and_then(|t| t.rsplit_once(':').and_then(|(_, p)| p.parse::<u32>().ok()));
        if !pid.is_some_and(&pid_alive) {
            dead.push(r.get::<String>(0)?);
        }
    }
    drop(rows);
    for id in dead {
        tx.execute("UPDATE run_requests SET status = 'done', run_status = 'abandoned', finished_at = ?2 WHERE id = ?1", params![id, now_ms]).await?;
    }
    Ok(())
}

/// Grava o pedido. Já havendo um pendente ou em curso para o mesmo alvo,
/// devolve esse (dois `run` seguidos = uma execução).
pub async fn request(conn: &Connection, kind: RunKind, target_id: &str, by: &str) -> Result<RunRequest> {
    let tx = crate::db::transaction(conn).await?;
    close_orphans(&tx, now_ms(), crate::lease::is_pid_alive).await?;
    let mut rows = tx
        .query(
            &format!("SELECT {COLS} FROM run_requests WHERE kind = ?1 AND target_id = ?2 AND status IN ('pending','running') AND (status = 'running' OR requested_at >= ?3) ORDER BY requested_at DESC LIMIT 1"),
            params![kind.as_str(), target_id, now_ms() - TTL_MS],
        )
        .await?;
    if let Some(r) = rows.next().await? {
        return from_row(&r);
    }
    drop(rows);
    let req = RunRequest {
        id: uuid::Uuid::new_v4().to_string(),
        kind,
        target_id: target_id.to_string(),
        requested_at: now_ms(),
        requested_by: by.to_string(),
        status: RequestStatus::Pending,
        taken_by: None,
        run_status: None,
        message: None,
        finished_at: None,
    };
    tx.execute(
        "INSERT INTO run_requests (id, kind, target_id, requested_at, requested_by, status) VALUES (?1,?2,?3,?4,?5,'pending')",
        params![req.id.clone(), kind.as_str(), req.target_id.clone(), req.requested_at, req.requested_by.clone()],
    )
    .await?;
    tx.commit().await?;
    Ok(req)
}

pub async fn get(conn: &Connection, id: &str) -> Result<Option<RunRequest>> {
    let mut rows = conn.query(&format!("SELECT {COLS} FROM run_requests WHERE id = ?1"), params![id]).await?;
    rows.next().await?.map(|r| from_row(&r)).transpose()
}

/// Mais recentes primeiro.
pub async fn list(conn: &Connection, limit: u32) -> Result<Vec<RunRequest>> {
    let mut rows = conn.query(&format!("SELECT {COLS} FROM run_requests ORDER BY requested_at DESC LIMIT ?1"), params![limit as i64]).await?;
    let mut out = vec![];
    while let Some(r) = rows.next().await? {
        out.push(from_row(&r)?);
    }
    Ok(out)
}

/// Consome os pendentes: marca como `running` numa transação, então GUI e
/// serviço nunca pegam o mesmo pedido na troca de lease. Vencidos viram
/// `expired`; terminados antigos são apagados.
pub async fn take_pending(conn: &Connection, taker: &str, now_ms: i64) -> Result<Vec<RunRequest>> {
    let tx = crate::db::transaction(conn).await?;
    close_orphans(&tx, now_ms, crate::lease::is_pid_alive).await?;
    let taker = format!("{taker}:{}", std::process::id());
    tx.execute("UPDATE run_requests SET status = 'expired', finished_at = ?1 WHERE status = 'pending' AND requested_at < ?2", params![now_ms, now_ms - TTL_MS]).await?;
    tx.execute("DELETE FROM run_requests WHERE status NOT IN ('pending','running') AND COALESCE(finished_at, requested_at) < ?1", params![now_ms - KEEP_MS]).await?;
    let mut rows = tx.query(&format!("SELECT {COLS} FROM run_requests WHERE status = 'pending' ORDER BY requested_at"), ()).await?;
    let mut out = vec![];
    while let Some(r) = rows.next().await? {
        out.push(from_row(&r)?);
    }
    drop(rows);
    for r in &mut out {
        tx.execute("UPDATE run_requests SET status = 'running', taken_by = ?2 WHERE id = ?1", params![r.id.clone(), taker.clone()]).await?;
        r.status = RequestStatus::Running;
        r.taken_by = Some(taker.clone());
    }
    tx.commit().await?;
    Ok(out)
}

/// Fecha o pedido. O de um dono que morreu é fechado por [`close_orphans`].
pub async fn finish(conn: &Connection, id: &str, status: RequestStatus, run_status: Option<&str>, message: &str) -> Result<()> {
    let msg: String = message.chars().take(1000).collect();
    conn.execute(
        "UPDATE run_requests SET status = ?2, run_status = ?3, message = ?4, finished_at = ?5 WHERE id = ?1",
        params![id, status.as_str(), run_status.map(String::from), msg, now_ms()],
    )
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{Db, DbConfig};

    #[tokio::test]
    async fn pedido_duplicado_vira_um_e_consumo_e_unico() {
        let db = Db::open(&DbConfig::Memory).await.unwrap();
        let c = db.conn();
        let a = request(c, RunKind::Task, "t1", "cli:ana").await.unwrap();
        let b = request(c, RunKind::Task, "t1", "cli:ana").await.unwrap();
        assert_eq!(a.id, b.id);
        let other = request(c, RunKind::Backup, "t1", "cli:ana").await.unwrap();
        assert_ne!(a.id, other.id);
        let taken = take_pending(c, "service", now_ms()).await.unwrap();
        assert_eq!(taken.len(), 2);
        assert!(take_pending(c, "gui", now_ms()).await.unwrap().is_empty());
        // Em curso também conta como duplicado.
        assert_eq!(request(c, RunKind::Task, "t1", "cli:bia").await.unwrap().id, a.id);
        finish(c, &a.id, RequestStatus::Done, Some("success"), "ok").await.unwrap();
        let got = get(c, &a.id).await.unwrap().unwrap();
        assert_eq!((got.status, got.run_status.as_deref(), got.taken_by.as_deref()), (RequestStatus::Done, Some("success"), Some(format!("service:{}", std::process::id()).as_str())));
        assert_ne!(request(c, RunKind::Task, "t1", "cli:ana").await.unwrap().id, a.id);
    }

    /// Antes: o pedido ficava `running` para sempre e todo `run` seguinte do
    /// mesmo alvo devolvia esse pedido morto em vez de executar.
    #[tokio::test]
    async fn pedido_de_dono_morto_e_fechado_e_o_alvo_volta_a_rodar() {
        let db = Db::open(&DbConfig::Memory).await.unwrap();
        let c = db.conn();
        let a = request(c, RunKind::Backup, "b1", "cli:ana").await.unwrap();
        take_pending(c, "service", now_ms()).await.unwrap();
        c.execute("UPDATE run_requests SET taken_by = ?1", params![format!("service:{}", u32::MAX - 7)]).await.unwrap();
        let b = request(c, RunKind::Backup, "b1", "cli:ana").await.unwrap();
        assert_ne!(a.id, b.id);
        let old = get(c, &a.id).await.unwrap().unwrap();
        assert_eq!((old.status, old.run_status.as_deref()), (RequestStatus::Done, Some("abandoned")));
    }

    #[tokio::test]
    async fn pedido_vencido_nao_executa() {
        let db = Db::open(&DbConfig::Memory).await.unwrap();
        let c = db.conn();
        let a = request(c, RunKind::Sync, "s1", "cli:ana").await.unwrap();
        assert!(take_pending(c, "service", now_ms() + TTL_MS + 1).await.unwrap().is_empty());
        assert_eq!(get(c, &a.id).await.unwrap().unwrap().status, RequestStatus::Expired);
    }
}
