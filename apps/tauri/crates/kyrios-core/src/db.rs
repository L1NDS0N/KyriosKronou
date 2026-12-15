//! Banco: libSQL (fork do SQLite mantido pela Turso).
//!
//! - **Local** (padrão): arquivo em `%ProgramData%\KyriosChronos\kyrios.db`.
//!   Mesmo desempenho do SQLite; é o que o agendador usa para escritas
//!   recorrentes (histórico, heartbeat do lease).
//! - **Réplica Turso** (feature `turso-sync`): o mesmo arquivo local vira réplica
//!   embutida de um banco no Turso Cloud. Leituras continuam locais; escritas vão
//!   ao primário remoto e `sync()` traz as mudanças. Útil para ver várias
//!   máquinas num painel só — não para o heartbeat de cada minuto.

use std::path::Path;

use libsql::{Builder, Connection, Database};

use crate::Result;

#[derive(Debug, Clone)]
pub enum DbConfig {
    Local { path: std::path::PathBuf },
    /// Só para testes.
    Memory,
    #[cfg(feature = "turso-sync")]
    TursoReplica { path: std::path::PathBuf, url: String, auth_token: String },
}

pub struct Db {
    db: Database,
    conn: Connection,
}

impl Db {
    pub async fn open(config: &DbConfig) -> Result<Self> {
        let db = match config {
            DbConfig::Local { path } => {
                ensure_parent(path)?;
                Builder::new_local(path).build().await?
            }
            DbConfig::Memory => Builder::new_local(":memory:").build().await?,
            #[cfg(feature = "turso-sync")]
            DbConfig::TursoReplica { path, url, auth_token } => {
                ensure_parent(path)?;
                Builder::new_remote_replica(path, url.clone(), auth_token.clone()).build().await?
            }
        };
        let conn = db.connect()?;
        // WAL: GUI e serviço leem enquanto o outro grava.
        if !matches!(config, DbConfig::Memory) {
            let _ = conn.query("PRAGMA journal_mode=WAL", ()).await?;
            conn.execute("PRAGMA busy_timeout=5000", ()).await.ok();
        }
        conn.execute("PRAGMA foreign_keys=ON", ()).await.ok();
        let me = Self { db, conn };
        crate::db::migrate(&me.conn).await?;
        Ok(me)
    }

    pub fn conn(&self) -> &Connection {
        &self.conn
    }

    /// Sincroniza a réplica com o Turso Cloud. Sem a feature, não faz nada.
    pub async fn sync(&self) -> Result<()> {
        #[cfg(feature = "turso-sync")]
        {
            self.db.sync().await?;
        }
        let _ = &self.db;
        Ok(())
    }
}

fn ensure_parent(path: &Path) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    Ok(())
}

/// Migrações em ordem; `user_version` diz até onde o banco já foi.
const MIGRATIONS: &[&str] = &[
    // 1: tarefas e histórico
    r#"
    CREATE TABLE tasks (
        id                TEXT PRIMARY KEY,
        name              TEXT NOT NULL,
        cron_expression   TEXT NOT NULL,
        script_path       TEXT NOT NULL,
        script_kind       TEXT NOT NULL,
        arguments         TEXT NOT NULL DEFAULT '[]',
        working_directory TEXT,
        description       TEXT NOT NULL DEFAULT '',
        enabled           INTEGER NOT NULL DEFAULT 1,
        timeout_secs      INTEGER NOT NULL DEFAULT 300,
        created_at        TEXT NOT NULL,
        updated_at        TEXT NOT NULL
    );
    CREATE TABLE history (
        id          TEXT PRIMARY KEY,
        task_id     TEXT NOT NULL,
        task_name   TEXT NOT NULL,
        started_at  TEXT NOT NULL,
        duration_ms INTEGER NOT NULL,
        status      TEXT NOT NULL,
        exit_code   INTEGER,
        message     TEXT NOT NULL DEFAULT '',
        stdout      TEXT NOT NULL DEFAULT '',
        stderr      TEXT NOT NULL DEFAULT ''
    );
    CREATE INDEX history_started ON history(started_at DESC);
    CREATE INDEX history_task ON history(task_id, started_at DESC);
    "#,
    // 2: lease do agendador (ver lease.rs). Uma linha só, id = 1.
    r#"
    CREATE TABLE scheduler_lease (
        id   INTEGER PRIMARY KEY CHECK (id = 1),
        pid  INTEGER NOT NULL,
        role TEXT NOT NULL,
        host TEXT NOT NULL DEFAULT '',
        ts   INTEGER NOT NULL
    );
    "#,
    // 3: chave/valor do app (marcador e relatório da importação do Electron).
    r#"
    CREATE TABLE app_meta (
        key   TEXT PRIMARY KEY,
        value TEXT NOT NULL
    );
    "#,
    // 4: backups. Colunas para o que o agendador filtra; o resto do perfil
    // em JSON (campos novos não exigem migração). Senha em coluna à parte,
    // sempre cifrada (secrets.rs), nunca dentro do JSON.
    r#"
    CREATE TABLE backup_profiles (
        id              TEXT PRIMARY KEY,
        name            TEXT NOT NULL,
        enabled         INTEGER NOT NULL DEFAULT 1,
        cron_expression TEXT NOT NULL,
        data            TEXT NOT NULL,
        password        TEXT NOT NULL DEFAULT '',
        last_run        TEXT,
        last_status     TEXT
    );
    CREATE TABLE backup_history (
        id           TEXT PRIMARY KEY,
        profile_id   TEXT NOT NULL,
        profile_name TEXT NOT NULL,
        started_at   TEXT NOT NULL,
        duration_ms  INTEGER NOT NULL,
        status       TEXT NOT NULL,
        total_size   INTEGER NOT NULL DEFAULT 0,
        results      TEXT NOT NULL DEFAULT '[]'
    );
    CREATE INDEX backup_history_started ON backup_history(started_at DESC);
    "#,
    // 5: destinos de upload dos perfis de backup. Mesma regra do perfil:
    // dados em JSON, senha cifrada em coluna própria.
    r#"
    CREATE TABLE backup_targets (
        id         TEXT PRIMARY KEY,
        profile_id TEXT NOT NULL REFERENCES backup_profiles(id) ON DELETE CASCADE,
        position   INTEGER NOT NULL,
        data       TEXT NOT NULL,
        password   TEXT NOT NULL DEFAULT ''
    );
    CREATE INDEX backup_targets_profile ON backup_targets(profile_id, position);
    "#,
    // 6: retenção. Política em JSON; colunas para o que o agendador filtra.
    // `retention_locks`: uma execução por pasta entre GUI e serviço (o
    // Electron usava arquivo .lock; aqui vale a mesma transação IMMEDIATE
    // do lease).
    r#"
    CREATE TABLE retention_profiles (
        id              TEXT PRIMARY KEY,
        name            TEXT NOT NULL,
        enabled         INTEGER NOT NULL DEFAULT 1,
        cron_expression TEXT NOT NULL,
        data            TEXT NOT NULL,
        last_run        TEXT,
        last_status     TEXT
    );
    CREATE TABLE retention_history (
        id           TEXT PRIMARY KEY,
        profile_id   TEXT NOT NULL,
        profile_name TEXT NOT NULL,
        started_at   TEXT NOT NULL,
        status       TEXT NOT NULL,
        data         TEXT NOT NULL
    );
    CREATE INDEX retention_history_started ON retention_history(started_at DESC);
    CREATE TABLE retention_locks (
        folder_key TEXT PRIMARY KEY,
        pid        INTEGER NOT NULL,
        ts         INTEGER NOT NULL
    );
    "#,
    // 7: sincronismo de pastas. Senha do destino cifrada (DPAPI) em coluna
    // própria, fora do JSON que a UI recebe. A trava de execução reaproveita
    // `retention_locks` com chave `sync:<id>`.
    r#"
    CREATE TABLE sync_profiles (
        id              TEXT PRIMARY KEY,
        name            TEXT NOT NULL,
        enabled         INTEGER NOT NULL DEFAULT 1,
        cron_expression TEXT NOT NULL DEFAULT '',
        trigger_task_id TEXT,
        data            TEXT NOT NULL,
        password        TEXT NOT NULL DEFAULT '',
        last_run        TEXT,
        last_status     TEXT
    );
    CREATE INDEX sync_profiles_trigger ON sync_profiles(trigger_task_id);
    CREATE TABLE sync_history (
        id           TEXT PRIMARY KEY,
        profile_id   TEXT NOT NULL,
        profile_name TEXT NOT NULL,
        started_at   TEXT NOT NULL,
        status       TEXT NOT NULL,
        data         TEXT NOT NULL
    );
    CREATE INDEX sync_history_started ON sync_history(started_at DESC);
    "#,
    // 8: dispositivos autorizados na rede Syncthing. github_id é o id
    // numérico do GitHub (imutável); o login é só para exibir.
    r#"
    CREATE TABLE syncthing_devices (
        device_id     TEXT PRIMARY KEY,
        github_id     INTEGER NOT NULL CHECK (github_id > 0),
        github_login  TEXT NOT NULL,
        name          TEXT NOT NULL DEFAULT '',
        authorized_by TEXT NOT NULL,
        authorized_at TEXT NOT NULL
    );
    "#,
    // 9: execuções em andamento (runs.rs). No banco, e não em memória como
    // no Electron, porque quem executa pode ser o serviço: a janela lê daqui.
    r#"
    CREATE TABLE live_runs (
        id         TEXT PRIMARY KEY,
        kind       TEXT NOT NULL,
        target_id  TEXT NOT NULL,
        name       TEXT NOT NULL,
        status     TEXT NOT NULL,
        percent    INTEGER NOT NULL DEFAULT 0,
        started_at INTEGER NOT NULL,
        ended_at   INTEGER,
        updated_at INTEGER NOT NULL,
        pid        INTEGER NOT NULL,
        steps      TEXT NOT NULL DEFAULT '[]',
        message    TEXT NOT NULL DEFAULT '',
        line_seq   INTEGER NOT NULL DEFAULT 0
    );
    CREATE INDEX live_runs_status ON live_runs(status, started_at DESC);
    CREATE TABLE live_run_lines (
        run_id TEXT NOT NULL,
        seq    INTEGER NOT NULL,
        at     INTEGER NOT NULL,
        stream TEXT NOT NULL,
        text   TEXT NOT NULL,
        PRIMARY KEY (run_id, seq)
    );
    "#,
];

pub(crate) async fn migrate(conn: &Connection) -> Result<()> {
    let mut rows = conn.query("PRAGMA user_version", ()).await?;
    let current: i64 = match rows.next().await? {
        Some(row) => row.get(0)?,
        None => 0,
    };
    drop(rows);
    for (i, sql) in MIGRATIONS.iter().enumerate().skip(current as usize) {
        let tx = conn.transaction().await?;
        tx.execute_batch(sql).await?;
        tx.execute_batch(&format!("PRAGMA user_version = {}", i + 1)).await?;
        tx.commit().await?;
    }
    Ok(())
}
