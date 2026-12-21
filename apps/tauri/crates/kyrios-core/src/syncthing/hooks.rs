//! Tarefa antes/depois do sincronismo de uma pasta e compactação depois dele
//! (porta de `postSync.js`).
//!
//! A configuração mora no banco (tabela `syncthing_folder_hooks`), por id
//! de pasta. No Electron ela viajava dentro do objeto da pasta enviado ao
//! Syncthing, que descarta campo desconhecido no PUT: a tarefa escolhida não
//! sobrevivia à releitura da config.
//!
//! O gatilho é a borda, não o estado: o pós dispara ao passar de incompleto
//! para 100 %; o pré, quando a pasta passa a ter itens a receber. Só o dono do
//! lease verifica (é chamado pelo agendador), e a janela mínima entre dois
//! disparos é reivindicada num UPDATE condicional: na troca de lease a checagem em voo
//! da GUI e a do serviço não disparam a mesma tarefa duas vezes.

use std::collections::{BTreeMap, HashMap};
use std::future::Future;

use libsql::{params, Connection};
use reqwest::Method;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::client::{enc, Client};
use super::compress::{self, Compressor, Mode, Outcome, Policy};
use crate::model::Task;
use crate::repo::TaskRepo;
use crate::{Error, Result};

/// Uma pasta oscilando perto de 100 % enquanto o indexador recalcula não
/// dispara a tarefa duas vezes seguidas.
pub const MIN_INTERVAL_MS: i64 = 5 * 60 * 1000;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct FolderHooks {
    /// Tarefa já cadastrada no Agendador; o sincronismo só a referencia.
    pub pre_task_id: String,
    /// Pré que falha pausa a pasta ("gere o dump e só mande se passou").
    pub pre_blocks: bool,
    pub post_task_id: String,
    pub compression: Policy,
}

impl FolderHooks {
    pub fn is_empty(&self) -> bool {
        self.pre_task_id.is_empty() && self.post_task_id.is_empty() && self.compression.mode == Mode::None
    }
}

/// Tabela `syncthing_folder_hooks` (migração 10), uma linha por pasta.
pub struct HooksRepo<'a>(pub &'a Connection);

impl HooksRepo<'_> {
    pub async fn all(&self) -> Result<BTreeMap<String, FolderHooks>> {
        let mut rows = self.0.query("SELECT folder_id, pre_task_id, post_task_id, pre_blocks, compression FROM syncthing_folder_hooks", ()).await?;
        let mut out = BTreeMap::new();
        while let Some(r) = rows.next().await? {
            let h = FolderHooks {
                pre_task_id: r.get::<Option<String>>(1)?.unwrap_or_default(),
                post_task_id: r.get::<Option<String>>(2)?.unwrap_or_default(),
                pre_blocks: r.get::<i64>(3)? != 0,
                // Política ilegível vira "sem compactação": nunca apaga nada por engano.
                compression: serde_json::from_str(&r.get::<String>(4)?).unwrap_or_default(),
            };
            out.insert(r.get::<String>(0)?, h);
        }
        Ok(out)
    }

    pub async fn get(&self, folder: &str) -> Result<FolderHooks> {
        let mut rows = self.0.query("SELECT pre_task_id, post_task_id, pre_blocks, compression FROM syncthing_folder_hooks WHERE folder_id = ?1", params![folder]).await?;
        Ok(match rows.next().await? {
            Some(r) => FolderHooks {
                pre_task_id: r.get::<Option<String>>(0)?.unwrap_or_default(),
                post_task_id: r.get::<Option<String>>(1)?.unwrap_or_default(),
                pre_blocks: r.get::<i64>(2)? != 0,
                compression: serde_json::from_str(&r.get::<String>(3)?).unwrap_or_default(),
            },
            None => FolderHooks::default(),
        })
    }

    /// Grava (vazio = remove a linha). Quem chama já validou contra a pasta.
    /// Os carimbos de disparo da linha sobrevivem à edição: mudar a tarefa não
    /// reabre a janela mínima.
    pub async fn set(&self, folder: &str, hooks: FolderHooks) -> Result<()> {
        if hooks.is_empty() {
            self.0.execute("DELETE FROM syncthing_folder_hooks WHERE folder_id = ?1", params![folder]).await?;
            return Ok(());
        }
        let opt = |s: &str| (!s.is_empty()).then(|| s.to_string());
        self.0
            .execute(
                "INSERT INTO syncthing_folder_hooks (folder_id, pre_task_id, post_task_id, pre_blocks, compression) VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(folder_id) DO UPDATE SET pre_task_id = excluded.pre_task_id, post_task_id = excluded.post_task_id,
                     pre_blocks = excluded.pre_blocks, compression = excluded.compression",
                params![folder, opt(&hooks.pre_task_id), opt(&hooks.post_task_id), hooks.pre_blocks as i64, serde_json::to_string(&hooks.compression)?],
            )
            .await?;
        Ok(())
    }

    /// Reivindica o disparo de `phase` na pasta: `false` se outro processo (ou
    /// este) disparou há menos de `min_ms`. Um UPDATE condicional só é
    /// atômico no SQLite: na troca de lease a GUI e o serviço não disparam a
    /// mesma tarefa duas vezes. Relógio que voltou (`now < carimbo`) libera.
    pub async fn claim(&self, folder: &str, phase: &str, now_ms: i64, min_ms: i64) -> Result<bool> {
        let col = match phase {
            "pre" => "pre_fired_ms",
            "post" => "post_fired_ms",
            "compress" => "compress_fired_ms",
            _ => return Err(Error::Validation(format!("phase {phase}"))),
        };
        let sql = format!("UPDATE syncthing_folder_hooks SET {col} = ?2 WHERE folder_id = ?1 AND ({col} IS NULL OR ?2 - {col} >= ?3 OR ?2 < {col})");
        Ok(self.0.execute(&sql, params![folder, now_ms, min_ms]).await? > 0)
    }
}

/// Valida antes de gravar: tarefas existem e a compactação não grava dentro
/// da pasta. `folder_path` vem do Syncthing, não da tela.
pub async fn validate(conn: &Connection, hooks: &FolderHooks, folder_path: &str) -> Result<FolderHooks> {
    let mut h = hooks.clone();
    h.pre_task_id = h.pre_task_id.trim().to_string();
    h.post_task_id = h.post_task_id.trim().to_string();
    for id in [&h.pre_task_id, &h.post_task_id] {
        if !id.is_empty() && TaskRepo(conn).get(id).await.is_err() {
            return Err(Error::Network("network.hookTaskNotFound".into()));
        }
    }
    if h.pre_task_id.is_empty() {
        h.pre_blocks = false;
    }
    h.compression = h.compression.normalized();
    compress::validate(&h.compression, folder_path).map_err(|c| Error::Network(c.into()))?;
    Ok(h)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Progress {
    pub completion: f64,
    pub need_items: u64,
}

impl Progress {
    fn complete(&self) -> bool {
        self.completion >= 100.0
    }
}

/// O que o agendador precisa do daemon. Separado para testar sem Syncthing.
#[allow(async_fn_in_trait)]
pub trait Probe {
    async fn progress(&self, folder: &str) -> Option<Progress>;
    async fn pause(&self, folder: &str) -> bool;
    async fn folder_path(&self, folder: &str) -> Option<String>;
}

impl Probe for Client {
    async fn progress(&self, folder: &str) -> Option<Progress> {
        let v = self.get(&format!("/rest/db/completion?folder={}", enc(folder))).await.ok()?;
        Some(Progress { completion: v.get("completion")?.as_f64()?, need_items: v.get("needItems").and_then(Value::as_u64).unwrap_or(0) })
    }
    async fn pause(&self, folder: &str) -> bool {
        self.req(Method::PATCH, &format!("/rest/config/folders/{}", enc(folder)), Some(&json!({ "paused": true }))).await.is_ok()
    }
    async fn folder_path(&self, folder: &str) -> Option<String> {
        let v = self.get(&format!("/rest/config/folders/{}", enc(folder))).await.ok()?;
        v.get("path").and_then(Value::as_str).map(String::from)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Pre,
    Post,
    Compress,
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub fired: Vec<(String, String, bool)>,
    pub blocked: Vec<String>,
    pub compressed: Vec<(String, Outcome)>,
}

/// Memória da última leitura de cada pasta: é ela que transforma estado em
/// borda. Vive no agendador do processo dono do lease.
#[derive(Default)]
pub struct Bridge {
    prev: HashMap<String, Progress>,
}

impl Bridge {
    /// Só a decisão, sem efeito: testável sem daemon.
    pub fn decide(&mut self, folder: &str, h: &FolderHooks, now: Progress) -> Vec<Phase> {
        let prev = self.prev.insert(folder.to_string(), now);
        let mut out = Vec::new();
        // Primeira leitura já com trabalho conta como borda: o processo pode
        // ter acabado de assumir o lease no meio de um surto.
        if !h.pre_task_id.is_empty() && now.need_items > 0 && !prev.is_some_and(|p| p.need_items > 0) {
            out.push(Phase::Pre);
        }
        // Sem leitura anterior não há borda: uma pasta parada em 100 % no
        // primeiro tique não é "acabou de sincronizar".
        if !h.post_task_id.is_empty() && now.complete() && prev.is_some_and(|p| !p.complete()) {
            out.push(Phase::Post);
        }
        // Compactar só com a pasta em 100 %: um arquivo pela metade viraria um
        // container truncado com cara de completo, e o original seria apagado.
        if h.compression.mode != Mode::None && now.complete() {
            out.push(Phase::Compress);
        }
        out
    }

    /// Uma passada. `run_task` executa e registra a tarefa (histórico,
    /// eventos) e diz se deu certo.
    pub async fn check<P, F, Fut>(&mut self, conn: &Connection, probe: &P, compressor: &Compressor, run_task: F) -> Result<Report>
    where
        P: Probe,
        F: Fn(Task) -> Fut,
        Fut: Future<Output = bool>,
    {
        let mut rep = Report::default();
        let all = HooksRepo(conn).all().await?;
        self.prev.retain(|k, _| all.contains_key(k));
        for (folder, h) in all {
            let Some(progress) = probe.progress(&folder).await else { continue };
            let now = chrono::Utc::now().timestamp_millis();
            let mut blocked = false;
            for phase in self.decide(&folder, &h, progress) {
                let (name, task_id) = match phase {
                    Phase::Pre => ("pre", &h.pre_task_id),
                    Phase::Post => ("post", &h.post_task_id),
                    Phase::Compress => ("compress", &h.post_task_id),
                };
                if blocked || !HooksRepo(conn).claim(&folder, name, now, MIN_INTERVAL_MS).await? {
                    continue;
                }
                if phase == Phase::Compress {
                    if let Some(o) = compress_folder(conn, probe, compressor, &folder, &h.compression).await {
                        rep.compressed.push((folder.clone(), o));
                    }
                    continue;
                }
                let ok = match TaskRepo(conn).get(task_id).await {
                    Ok(t) if t.enabled => {
                        tracing::info!(target: "audit", folder = %folder, task = %t.name, phase = name, "tarefa disparada pelo sincronismo da rede");
                        run_task(t).await
                    }
                    Ok(t) => {
                        tracing::warn!(folder = %folder, task = %t.name, phase = name, "tarefa do sincronismo desativada; não executada");
                        false
                    }
                    Err(_) => {
                        tracing::warn!(folder = %folder, task = %task_id, phase = name, "tarefa do sincronismo não existe mais");
                        false
                    }
                };
                rep.fired.push((folder.clone(), name.into(), ok));
                if phase == Phase::Pre && h.pre_blocks && !ok {
                    blocked = true;
                    let paused = probe.pause(&folder).await;
                    tracing::warn!(target: "audit", folder = %folder, paused, "pré-sincronismo falhou; pasta pausada");
                    rep.blocked.push(folder.clone());
                }
            }
        }
        Ok(rep)
    }
}

/// Compacta a pasta com trava por pasta entre processos (manual × automático,
/// GUI × serviço): dois 7-Zip no mesmo container o corromperiam.
pub async fn compress_folder<P: Probe>(conn: &Connection, probe: &P, compressor: &Compressor, folder: &str, policy: &Policy) -> Option<Outcome> {
    let path = probe.folder_path(folder).await?;
    let key = format!("stcompress:{folder}");
    let pid = std::process::id();
    if !crate::retention::repo::try_lock(conn, &key, pid).await.ok()? {
        return Some(Outcome { reason: Some("network.compression.busy".into()), ..Default::default() });
    }
    let _work = crate::scheduler::WorkGuard::new();
    let o = compressor.compress(std::path::Path::new(&path), policy).await;
    let _ = crate::retention::repo::unlock(conn, &key, pid).await;
    if o.ok {
        tracing::info!(target: "audit", folder = %folder, added = o.added, updated = o.updated, "pasta da rede compactada");
    } else {
        tracing::warn!(folder = %folder, reason = ?o.reason, detail = ?o.detail, "compactação da pasta da rede falhou");
    }
    Some(o)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{Db, DbConfig};
    use std::sync::Mutex;

    fn p(completion: f64, need_items: u64) -> Progress {
        Progress { completion, need_items }
    }

    fn hooks(pre: &str, post: &str) -> FolderHooks {
        FolderHooks { pre_task_id: pre.into(), post_task_id: post.into(), ..Default::default() }
    }

    #[test]
    fn pos_so_na_borda_para_100() {
        let mut b = Bridge::default();
        let h = hooks("", "t");
        assert!(b.decide("f", &h, p(100.0, 0)).is_empty(), "primeira leitura em 100 não é borda");
        assert!(b.decide("f", &h, p(100.0, 0)).is_empty());
        assert!(b.decide("f", &h, p(40.0, 3)).is_empty());
        assert_eq!(b.decide("f", &h, p(100.0, 0)), vec![Phase::Post]);
        assert!(b.decide("f", &h, p(100.0, 0)).is_empty(), "parada em 100 não repete");
    }

    #[test]
    fn pre_na_borda_de_trabalho() {
        let mut b = Bridge::default();
        let h = hooks("t", "");
        assert_eq!(b.decide("f", &h, p(90.0, 2)), vec![Phase::Pre]);
        assert!(b.decide("f", &h, p(95.0, 1)).is_empty());
        assert!(b.decide("f", &h, p(100.0, 0)).is_empty());
        assert_eq!(b.decide("f", &h, p(99.0, 5)), vec![Phase::Pre]);
    }

    #[test]
    fn compactacao_so_com_a_pasta_completa() {
        let mut b = Bridge::default();
        let h = FolderHooks { compression: Policy { mode: Mode::PerFile, ..Default::default() }, ..Default::default() };
        assert!(b.decide("f", &h, p(99.9, 1)).is_empty());
        assert_eq!(b.decide("f", &h, p(100.0, 0)), vec![Phase::Compress]);
    }

    struct FakeProbe {
        progress: Mutex<Vec<Progress>>,
        paused: Mutex<Vec<String>>,
    }
    impl Probe for FakeProbe {
        async fn progress(&self, _f: &str) -> Option<Progress> {
            let mut v = self.progress.lock().unwrap();
            if v.len() > 1 { Some(v.remove(0)) } else { v.first().copied() }
        }
        async fn pause(&self, f: &str) -> bool {
            self.paused.lock().unwrap().push(f.into());
            true
        }
        async fn folder_path(&self, _f: &str) -> Option<String> {
            None
        }
    }

    async fn task(db: &Db, name: &str, enabled: bool) -> String {
        let input: crate::model::TaskInput = serde_json::from_value(json!({"name": name, "cronExpression": "0 0 1 1 *", "scriptPath": "x.bat", "scriptKind": "bat", "enabled": enabled})).unwrap();
        TaskRepo(db.conn()).create(input).await.unwrap().id
    }

    #[tokio::test]
    async fn pre_que_falha_pausa_a_pasta_e_segura_o_pos() {
        let db = Db::open(&DbConfig::Memory).await.unwrap();
        let pre = task(&db, "dump", true).await;
        let post = task(&db, "avisar", true).await;
        let h = FolderHooks { pre_task_id: pre, pre_blocks: true, post_task_id: post, ..Default::default() };
        HooksRepo(db.conn()).set("f", h).await.unwrap();
        let probe = FakeProbe { progress: Mutex::new(vec![p(50.0, 3)]), paused: Mutex::default() };
        let ran = Mutex::new(Vec::<String>::new());
        let mut b = Bridge::default();
        let rep = b
            .check(db.conn(), &probe, &Compressor { seven_zip: None }, |t| {
                ran.lock().unwrap().push(t.name.clone());
                async { false }
            })
            .await
            .unwrap();
        assert_eq!(*ran.lock().unwrap(), vec!["dump"]);
        assert_eq!(rep.blocked, vec!["f"]);
        assert_eq!(*probe.paused.lock().unwrap(), vec!["f"]);
    }

    #[tokio::test]
    async fn janela_minima_vale_entre_processos_e_tarefa_desativada_nao_roda() {
        let db = Db::open(&DbConfig::Memory).await.unwrap();
        let r = HooksRepo(db.conn());
        let t = task(&db, "t", true).await;
        assert!(!r.claim("f", "post", 1_000, MIN_INTERVAL_MS).await.unwrap(), "pasta sem gatilho não dispara");
        r.set("f", hooks(&t, &t)).await.unwrap();
        assert!(r.claim("f", "post", 1_000, MIN_INTERVAL_MS).await.unwrap());
        assert!(!r.claim("f", "post", 2_000, MIN_INTERVAL_MS).await.unwrap(), "outro processo logo depois");
        assert!(r.claim("f", "pre", 2_000, MIN_INTERVAL_MS).await.unwrap(), "fase própria");
        assert!(r.claim("f", "post", 1_000 + MIN_INTERVAL_MS, MIN_INTERVAL_MS).await.unwrap());
        r.set("f", FolderHooks::default()).await.unwrap();

        let off = task(&db, "off", false).await;
        r.set("g", hooks(&off, "")).await.unwrap();
        let probe = FakeProbe { progress: Mutex::new(vec![p(10.0, 1)]), paused: Mutex::default() };
        let rep = Bridge::default().check(db.conn(), &probe, &Compressor { seven_zip: None }, |_| async { panic!("não deveria rodar") }).await.unwrap();
        assert_eq!(rep.fired, vec![("g".to_string(), "pre".to_string(), false)]);
        assert!(probe.paused.lock().unwrap().is_empty(), "sem bloquear, não pausa");
    }

    /// Versão de desenvolvimento gravava num JSON em `app_meta`: a migração 10
    /// traz para a tabela e apaga a chave.
    #[tokio::test]
    async fn migracao_traz_o_json_do_app_meta() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("k.db");
        {
            let db = libsql::Builder::new_local(&path).build().await.unwrap();
            let c = db.connect().unwrap();
            // Banco parado na migração 9, como o desta versão de desenvolvimento.
            for m in &crate::db::MIGRATIONS[..9] {
                c.execute_batch(m).await.unwrap();
            }
            c.execute_batch("PRAGMA user_version = 9").await.unwrap();
            let all = json!({ "pasta": { "preTaskId": "t1", "preBlocks": true, "postTaskId": "", "compression": { "mode": "perFile", "level": 7 } } });
            c.execute("INSERT INTO app_meta VALUES ('syncthing_folder_hooks', ?1), ('syncthing_hook_stamps', '{}')", params![all.to_string()]).await.unwrap();
        }
        let db = Db::open(&DbConfig::Local { path }).await.unwrap();
        let h = HooksRepo(db.conn()).get("pasta").await.unwrap();
        assert_eq!((h.pre_task_id.as_str(), h.pre_blocks, h.post_task_id.as_str(), h.compression.mode, h.compression.level), ("t1", true, "", Mode::PerFile, 7));
        let left = db.conn().query("SELECT count(*) FROM app_meta WHERE key LIKE 'syncthing_%'", ()).await.unwrap().next().await.unwrap().unwrap().get::<i64>(0).unwrap();
        assert_eq!(left, 0);
    }

    #[tokio::test]
    async fn validacao_e_gravacao() {
        let abs = crate::testutil::abs;
        let pasta = abs("/d/p");
        let db = Db::open(&DbConfig::Memory).await.unwrap();
        let t = task(&db, "x", true).await;
        let bad = hooks("nao-existe", "");
        assert!(validate(db.conn(), &bad, &pasta).await.is_err());
        let mut h = hooks("", &t);
        h.pre_blocks = true;
        h.compression = Policy { mode: Mode::Archive, archive_path: abs("/d/p/c.7z"), ..Default::default() };
        assert_eq!(validate(db.conn(), &h, &pasta).await.unwrap_err().to_string(), "network.compression.archiveInsideFolder");
        h.compression.archive_path = abs("/bk/c.7z");
        let ok = validate(db.conn(), &h, &pasta).await.unwrap();
        assert!(!ok.pre_blocks, "bloquear sem pré não faz sentido");
        let r = HooksRepo(db.conn());
        r.set("f", ok.clone()).await.unwrap();
        assert_eq!(r.get("f").await.unwrap(), ok);
        r.set("f", FolderHooks::default()).await.unwrap();
        assert!(r.all().await.unwrap().is_empty());
    }
}
