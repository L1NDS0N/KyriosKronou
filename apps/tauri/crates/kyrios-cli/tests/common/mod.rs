//! Banco e pasta de logs temporários, e a CLI rodando contra eles.
#![allow(dead_code)]

use std::time::Duration;

use kyrios_cli::{Ctx, Lang};
use kyrios_core::db::{Db, DbConfig};
use serde_json::Value;

pub struct Env {
    pub db: Db,
    pub dir: tempfile::TempDir,
    pub ctx: Ctx,
}

pub async fn env() -> Env {
    let dir = tempfile::tempdir().unwrap();
    let db = Db::open(&DbConfig::Local { path: dir.path().join("k.db") }).await.unwrap();
    let log_dir = dir.path().join("logs");
    std::fs::create_dir_all(&log_dir).unwrap();
    let ctx = Ctx { conn: db.conn().clone(), log_dir, user: "ana".into(), lang: Lang::Pt, nssm: None, poll: Duration::from_millis(50), rights: kyrios_core::local_access::Rights::full(true), remote: None };
    Env { db, dir, ctx }
}

pub struct Res {
    pub code: i32,
    pub out: String,
    pub err: String,
}

impl Res {
    pub fn json(&self) -> Value {
        serde_json::from_str(&self.out).unwrap_or_else(|e| panic!("JSON inválido ({e}): {}", self.out))
    }
}

pub async fn cli(ctx: &Ctx, args: &[&str]) -> Res {
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = kyrios_cli::run(args.iter().map(|s| s.to_string()), ctx, &mut out, &mut err).await;
    Res { code, out: String::from_utf8(out).unwrap(), err: String::from_utf8(err).unwrap() }
}

/// Auditoria gravada no `log_dir`, como o binário faz (origem `cli`).
pub fn capture_audit(ctx: &Ctx) -> tracing::subscriber::DefaultGuard {
    use tracing_subscriber::prelude::*;
    tracing::subscriber::set_default(tracing_subscriber::registry().with(kyrios_core::logs::FileLayer::new(ctx.log_dir.clone(), "cli")))
}

pub fn audit_lines(ctx: &Ctx) -> Vec<kyrios_core::logs::LogEntry> {
    kyrios_core::logs::read(&ctx.log_dir, kyrios_core::logs::LogKind::Audit, 1, 1000, chrono::Local::now().date_naive())
}

pub fn write_json(dir: &std::path::Path, name: &str, v: &Value) -> String {
    let p = dir.join(name);
    std::fs::write(&p, serde_json::to_string(v).unwrap()).unwrap();
    p.display().to_string()
}
