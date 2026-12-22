//! Banco: libSQL (fork do SQLite mantido pela Turso).
//!
//! - **Local** (padrão): arquivo em `%ProgramData%\KyriosChronos\kyrios.db`.
//!   Mesmo desempenho do SQLite; é o que o agendador usa para escritas
//!   recorrentes (histórico, heartbeat do lease).
//! - **Réplica Turso** (feature `turso-sync`): o mesmo arquivo local vira réplica
//!   embutida de um banco no Turso Cloud. Leituras continuam locais; escritas vão
//!   ao primário remoto e `sync()` traz as mudanças. Útil para ver várias
//!   máquinas num painel só — não para o heartbeat de cada minuto.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};

use libsql::{Builder, Connection, Database, TransactionBehavior};

use crate::Result;

#[derive(Debug, Clone)]
pub enum DbConfig {
    Local { path: std::path::PathBuf },
    /// Só para testes. Vira um arquivo temporário apagado com o `Db`: a
    /// conexão de transações (ver [`transaction`]) precisa enxergar o mesmo
    /// banco, e dois `connect()` de `:memory:` seriam dois bancos.
    Memory,
    #[cfg(feature = "turso-sync")]
    TursoReplica { path: std::path::PathBuf, url: String, auth_token: String },
}

pub struct Db {
    db: Database,
    conn: Connection,
    /// Mantém viva a entrada do registro de transações deste arquivo.
    _tx: Arc<TxConn>,
    /// Por último: campos caem na ordem em que são declarados, e o arquivo só
    /// pode ser apagado depois que as conexões acima fecharam. No Windows não
    /// se apaga arquivo aberto (o `remove_file` falhava calado e o temporário
    /// ficava para trás); no Linux o unlink de arquivo aberto escondia isso.
    _temp: Option<TempFile>,
}

struct TempFile(PathBuf);

impl Drop for TempFile {
    fn drop(&mut self) {
        for suffix in ["", "-wal", "-shm"] {
            let mut f = self.0.clone().into_os_string();
            f.push(suffix);
            let _ = std::fs::remove_file(f);
        }
    }
}

impl Db {
    pub async fn open(config: &DbConfig) -> Result<Self> {
        let mut temp = None;
        let db = match config {
            DbConfig::Local { path } => {
                ensure_parent(path)?;
                if crate::access::denied(path) {
                    return Err(crate::Error::DataAccess(path.display().to_string()));
                }
                Builder::new_local(path).build().await?
            }
            DbConfig::Memory => {
                let path = std::env::temp_dir().join(format!("kyrios-test-{}.db", uuid::Uuid::new_v4()));
                temp = Some(TempFile(path.clone()));
                Builder::new_local(path).build().await?
            }
            #[cfg(feature = "turso-sync")]
            DbConfig::TursoReplica { path, url, auth_token } => {
                ensure_parent(path)?;
                Builder::new_remote_replica(path, url.clone(), auth_token.clone()).build().await?
            }
        };
        let conn = db.connect()?;
        // Antes do WAL e das migrações: sem o `busy_timeout`, GUI e serviço
        // abrindo juntos davam SQLITE_BUSY na hora em vez de esperar a vez.
        setup(&conn).await;
        // WAL: GUI e serviço leem enquanto o outro grava.
        let _ = conn.query("PRAGMA journal_mode=WAL", ()).await?;
        migrate(&conn).await?;
        let tx = register(&db, &conn).await?;
        Ok(Self { db, conn, _tx: tx, _temp: temp })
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

async fn setup(conn: &Connection) {
    conn.execute("PRAGMA busy_timeout=5000", ()).await.ok();
    conn.execute("PRAGMA foreign_keys=ON", ()).await.ok();
}

// ---- Transações ---------------------------------------------------------------
//
// O processo inteiro usa UMA conexão (`Db::conn`, clonada para o agendador, o
// lease, o registro de execuções, o painel web...). No SQLite a transação é da
// conexão, não de quem a abriu: com um `BEGIN IMMEDIATE` aberto nela, qualquer
// escrita de outra tarefa (o flusher de `runs.rs`, o histórico) entra na
// transação alheia e some no rollback, e o `BEGIN` do lease falha com "cannot
// start a transaction within a transaction".
//
// Por isso toda transação do núcleo passa por [`transaction`]: ela roda numa
// segunda conexão ao mesmo arquivo, reservada a transações, uma por vez no
// processo (mutex). Quem escreve pela conexão comum durante a transação espera
// o `busy_timeout` como esperaria o outro processo, em vez de cair dentro dela.
// As assinaturas seguem recebendo `&Connection` (o registro acha a conexão de
// transações pelo arquivo do banco), para não espalhar `Db` pelo código todo.

struct TxConn {
    conn: Arc<tokio::sync::Mutex<Connection>>,
}

/// Arquivo do banco → conexão de transações. `Weak`: some quando o último
/// `Db` daquele arquivo é descartado.
static REGISTRY: Mutex<Vec<(String, Weak<TxConn>)>> = Mutex::new(Vec::new());

async fn main_file(conn: &Connection) -> Result<String> {
    let mut rows = conn.query("PRAGMA database_list", ()).await?;
    while let Some(r) = rows.next().await? {
        if r.get::<String>(1)? == "main" {
            return Ok(r.get::<String>(2).unwrap_or_default());
        }
    }
    Ok(String::new())
}

async fn register(db: &Database, conn: &Connection) -> Result<Arc<TxConn>> {
    let file = main_file(conn).await?;
    if let Some(found) = lookup(&file) {
        return Ok(found);
    }
    let tx_conn = db.connect()?;
    setup(&tx_conn).await;
    let entry = Arc::new(TxConn { conn: Arc::new(tokio::sync::Mutex::new(tx_conn)) });
    let mut reg = REGISTRY.lock().unwrap();
    reg.retain(|(_, w)| w.strong_count() > 0);
    reg.push((file, Arc::downgrade(&entry)));
    Ok(entry)
}

fn lookup(file: &str) -> Option<Arc<TxConn>> {
    if file.is_empty() {
        return None;
    }
    REGISTRY.lock().unwrap().iter().filter(|(f, _)| f == file).find_map(|(_, w)| w.upgrade())
}

/// Transação `IMMEDIATE` isolada da conexão compartilhada (ver acima).
/// Descartada sem `commit`, desfaz.
pub struct Tx {
    // Ordem dos campos = ordem do drop: desfaz antes de liberar a vez.
    tx: libsql::Transaction,
    _turn: tokio::sync::OwnedMutexGuard<Connection>,
}

impl std::ops::Deref for Tx {
    type Target = libsql::Transaction;
    fn deref(&self) -> &libsql::Transaction {
        &self.tx
    }
}

impl Tx {
    pub async fn commit(self) -> Result<()> {
        let Tx { tx, _turn } = self;
        tx.commit().await?;
        Ok(())
    }
}

/// Abre uma transação `IMMEDIATE` no banco de `conn`. Use sempre esta função,
/// nunca `conn.transaction*()` direto.
pub async fn transaction(conn: &Connection) -> Result<Tx> {
    let Some(entry) = lookup(&main_file(conn).await?) else {
        // Conexão que não veio de `Db::open` (não acontece no app): não há
        // conexão de transações para ela.
        return Err(crate::Error::Validation("db.noTransactionConnection".into()));
    };
    let turn = entry.conn.clone().lock_owned().await;
    let tx = turn.transaction_with_behavior(TransactionBehavior::Immediate).await?;
    Ok(Tx { tx, _turn: turn })
}

fn ensure_parent(path: &Path) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    Ok(())
}

/// Migrações em ordem; `user_version` diz até onde o banco já foi.
pub(crate) const MIGRATIONS: &[&str] = &[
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
    // 10: tarefas pré/pós-sincronismo e compactação por pasta da rede. Ficam
    // AQUI, não na pasta do Syncthing: medido no 1.27, ele aceita o PUT e
    // descarta campo desconhecido — no Electron, PostSyncTaskId/Compression
    // nunca persistiam. `*_fired_ms` é a janela mínima entre disparos, comum
    // à GUI e ao serviço (ver hooks.rs). Versões de desenvolvimento gravavam
    // num JSON em `app_meta`; é trazido para cá e apagado.
    r#"
    CREATE TABLE syncthing_folder_hooks (
        folder_id         TEXT PRIMARY KEY,
        pre_task_id       TEXT,
        post_task_id      TEXT,
        pre_blocks        INTEGER NOT NULL DEFAULT 0,
        compression       TEXT NOT NULL DEFAULT '{}',
        pre_fired_ms      INTEGER,
        post_fired_ms     INTEGER,
        compress_fired_ms INTEGER
    );
    INSERT INTO syncthing_folder_hooks (folder_id, pre_task_id, post_task_id, pre_blocks, compression)
        SELECT j.key,
               NULLIF(json_extract(j.value, '$.preTaskId'), ''),
               NULLIF(json_extract(j.value, '$.postTaskId'), ''),
               COALESCE(json_extract(j.value, '$.preBlocks'), 0),
               COALESCE(json_extract(j.value, '$.compression'), '{}')
        FROM app_meta m, json_each(m.value) j
        WHERE m.key = 'syncthing_folder_hooks' AND json_valid(m.value);
    DELETE FROM app_meta WHERE key IN ('syncthing_folder_hooks', 'syncthing_hook_stamps');
    "#,
    // 11: histórico da limpeza de RAM (memory/). A configuração é uma só e
    // mora em `app_meta` (`memory_cleanup`); o pedido de "limpar agora" da
    // janela ao serviço também (`memory_cleanup_request`).
    r#"
    CREATE TABLE memory_history (
        id         TEXT PRIMARY KEY,
        started_at TEXT NOT NULL,
        trigger    TEXT NOT NULL,
        status     TEXT NOT NULL,
        data       TEXT NOT NULL
    );
    CREATE INDEX memory_history_started ON memory_history(started_at DESC);
    "#,
    // 12: "executar agora" pedido pela CLI e consumido pelo dono do lease
    // (requests.rs): a CLI nunca executa nem toma o lease.
    r#"
    CREATE TABLE run_requests (
        id           TEXT PRIMARY KEY,
        kind         TEXT NOT NULL,
        target_id    TEXT NOT NULL,
        requested_at INTEGER NOT NULL,
        requested_by TEXT NOT NULL,
        status       TEXT NOT NULL,
        taken_by     TEXT,
        run_status   TEXT,
        message      TEXT,
        finished_at  INTEGER
    );
    CREATE INDEX run_requests_status ON run_requests(status, requested_at);
    "#,
];

async fn user_version(conn: &Connection) -> Result<usize> {
    let mut rows = conn.query("PRAGMA user_version", ()).await?;
    Ok(match rows.next().await? {
        Some(row) => row.get::<i64>(0)?.max(0) as usize,
        None => 0,
    })
}

/// Roda em `Db::open`, antes de a conexão ser compartilhada: a transação
/// direta na conexão comum não disputa com ninguém deste processo.
///
/// Outro PROCESSO disputa: depois de uma atualização o instalador sobe o
/// serviço e a pessoa abre a janela. A versão é relida dentro da transação
/// `IMMEDIATE`; lida só antes, os dois aplicavam a mesma migração e o segundo
/// morria em "table already exists" (no serviço, sem agendador até alguém ver).
pub(crate) async fn migrate(conn: &Connection) -> Result<()> {
    while user_version(conn).await? < MIGRATIONS.len() {
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate).await?;
        let current = user_version(&tx).await?;
        if let Some(sql) = MIGRATIONS.get(current) {
            tx.execute_batch(sql).await?;
            tx.execute_batch(&format!("PRAGMA user_version = {}", current + 1)).await?;
        }
        tx.commit().await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use libsql::params;

    async fn count(conn: &Connection, key: &str) -> i64 {
        let mut rows = conn.query("SELECT COUNT(*) FROM app_meta WHERE key = ?1", params![key]).await.unwrap();
        rows.next().await.unwrap().unwrap().get(0).unwrap()
    }

    /// Antes, a escrita do flusher feita com a transação de outro aberta na
    /// mesma conexão entrava nela e sumia no rollback.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn escrita_alheia_nao_cai_na_transacao_desfeita() {
        let db = Db::open(&DbConfig::Memory).await.unwrap();
        let tx = transaction(db.conn()).await.unwrap();
        tx.execute("INSERT INTO app_meta (key, value) VALUES ('desfeita', '1')", ()).await.unwrap();
        let conn = db.conn().clone();
        let other = tokio::spawn(async move { conn.execute("INSERT INTO app_meta (key, value) VALUES ('alheia', '1')", ()).await.map(|_| ()) });
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        drop(tx); // rollback
        other.await.unwrap().unwrap();
        assert_eq!(count(db.conn(), "desfeita").await, 0);
        assert_eq!(count(db.conn(), "alheia").await, 1, "a escrita de fora sobrevive ao rollback");
    }

    /// Antes, o segundo BEGIN na conexão compartilhada falhava ("cannot start
    /// a transaction within a transaction") — era o lease caindo.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn transacoes_concorrentes_esperam_a_vez() {
        let db = Db::open(&DbConfig::Memory).await.unwrap();
        let tx = transaction(db.conn()).await.unwrap();
        let conn = db.conn().clone();
        let lease = tokio::spawn(async move { crate::lease::Lease::with_pid(&conn, crate::lease::Role::Gui, 4242).refresh_with(|_| true).await });
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        assert!(!lease.is_finished(), "espera a transação aberta");
        tx.execute("INSERT INTO app_meta (key, value) VALUES ('a', '1')", ()).await.unwrap();
        tx.commit().await.unwrap();
        assert!(lease.await.unwrap().unwrap());
        assert_eq!(count(db.conn(), "a").await, 1);
    }

    /// Janela e serviço abrindo juntos um banco por migrar (depois de uma
    /// atualização). Conexões independentes, como em dois processos.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn migracao_simultanea_nao_aplica_duas_vezes() {
        for _ in 0..10 {
            let d = tempfile::tempdir().unwrap();
            let path = d.path().join("k.db");
            let open = || {
                let path = path.clone();
                tokio::spawn(async move {
                    let db = Builder::new_local(path).build().await.unwrap();
                    let conn = db.connect().unwrap();
                    setup(&conn).await;
                    migrate(&conn).await.map(|_| ())
                })
            };
            let all = [open(), open(), open(), open()];
            for h in all {
                h.await.unwrap().unwrap();
            }
        }
    }

    #[tokio::test]
    async fn memoria_vira_arquivo_temporario_apagado_no_fim() {
        let db = Db::open(&DbConfig::Memory).await.unwrap();
        let file = main_file(db.conn()).await.unwrap();
        assert!(Path::new(&file).is_file());
        drop(db);
        assert!(!Path::new(&file).exists());
        assert!(lookup(&file).is_none());
    }
}
