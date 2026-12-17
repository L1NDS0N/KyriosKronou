//! Tarefas pré/pós-sincronismo por pasta da rede.
//!
//! A direção inversa do gatilho por tarefa do sincronismo: aqui uma tarefa já
//! cadastrada roda por causa da pasta. O gatilho é a BORDA, não o estado —
//! disparar enquanto a pasta já está em 100% tornaria a tarefa periódica.

use std::collections::HashMap;
use std::path::PathBuf;

use libsql::{params, Connection};
use reqwest::Method;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::client::{enc, Client};
use crate::model::RunStatus;
use crate::repo::TaskRepo;
use crate::scheduler::{run_and_record, SchedulerHooks};
use crate::Result;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct FolderHooks {
    pub folder_id: String,
    pub pre_task_id: Option<String>,
    pub post_task_id: Option<String>,
    /// Pré que falha pausa a pasta: "gere o dump, e só mande se o dump passou".
    pub pre_blocks: bool,
    /// Compactação depois do pós, só com a pasta em 100%.
    pub compression: super::compress::Policy,
}

impl FolderHooks {
    fn is_empty(&self) -> bool {
        self.pre_task_id.is_none() && self.post_task_id.is_none() && self.compression.mode == super::compress::Mode::None
    }
}

pub struct HooksRepo<'a>(pub &'a Connection);

impl HooksRepo<'_> {
    pub async fn list(&self) -> Result<Vec<FolderHooks>> {
        let mut rows = self.0.query("SELECT folder_id, pre_task_id, post_task_id, pre_blocks, compression FROM syncthing_folder_hooks ORDER BY folder_id", ()).await?;
        let mut out = Vec::new();
        while let Some(r) = rows.next().await? {
            let compression = serde_json::from_str(&r.get::<String>(4)?).unwrap_or_default();
            out.push(FolderHooks { folder_id: r.get(0)?, pre_task_id: r.get(1)?, post_task_id: r.get(2)?, pre_blocks: r.get::<i64>(3)? != 0, compression });
        }
        Ok(out)
    }

    pub async fn get(&self, folder_id: &str) -> Result<FolderHooks> {
        Ok(self.list().await?.into_iter().find(|h| h.folder_id == folder_id).unwrap_or_else(|| FolderHooks { folder_id: folder_id.into(), ..Default::default() }))
    }

    /// Grava; sem tarefa nem compactação, apaga a linha. `folder_path` valida a
    /// política (o container nunca pode ficar dentro da pasta).
    pub async fn save(&self, h: &FolderHooks, folder_path: Option<&std::path::Path>) -> Result<FolderHooks> {
        let clean = |s: &Option<String>| s.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(String::from);
        let compression = match folder_path {
            Some(p) => super::compress::validate(h.compression.clone(), p)?,
            None => h.compression.clone().normalized(),
        };
        let h = FolderHooks { folder_id: h.folder_id.trim().into(), pre_task_id: clean(&h.pre_task_id), post_task_id: clean(&h.post_task_id), pre_blocks: h.pre_blocks, compression };
        if h.folder_id.is_empty() {
            return Err(crate::Error::Validation("folderId".into()));
        }
        for id in [&h.pre_task_id, &h.post_task_id].into_iter().flatten() {
            TaskRepo(self.0).get(id).await?;
        }
        if h.is_empty() {
            self.delete(&h.folder_id).await?;
            return Ok(h);
        }
        self.0
            .execute(
                "INSERT INTO syncthing_folder_hooks (folder_id, pre_task_id, post_task_id, pre_blocks, compression) VALUES (?1,?2,?3,?4,?5)
                 ON CONFLICT(folder_id) DO UPDATE SET pre_task_id=excluded.pre_task_id, post_task_id=excluded.post_task_id, pre_blocks=excluded.pre_blocks, compression=excluded.compression",
                params![h.folder_id.clone(), h.pre_task_id.clone(), h.post_task_id.clone(), h.pre_blocks as i64, serde_json::to_string(&h.compression)?],
            )
            .await?;
        Ok(h)
    }

    pub async fn delete(&self, folder_id: &str) -> Result<()> {
        self.0.execute("DELETE FROM syncthing_folder_hooks WHERE folder_id = ?1", params![folder_id]).await?;
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Pre,
    Post,
}

impl Phase {
    fn as_str(self) -> &'static str {
        match self {
            Phase::Pre => "pre",
            Phase::Post => "post",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Fired {
    pub folder_id: String,
    pub task_id: String,
    pub phase: &'static str,
    pub ok: bool,
    pub reason: Option<String>,
}

/// Decide quando disparar. Estado em memória para a borda, carimbo em disco
/// para a carência: GUI e serviço são dois processos, e na troca de lease o
/// segundo não pode repetir o disparo que o primeiro acabou de fazer.
pub struct Bridge {
    completion: HashMap<String, f64>,
    had_work: HashMap<String, bool>,
    min_interval_ms: i64,
    stamp_dir: PathBuf,
}

impl Bridge {
    pub fn new(stamp_dir: PathBuf) -> Self {
        Self { completion: HashMap::new(), had_work: HashMap::new(), min_interval_ms: 5 * 60_000, stamp_dir }
    }

    fn stamp(&self, folder: &str, phase: Phase) -> PathBuf {
        // Id de pasta do Syncthing é texto livre: só o seguro vai para o nome do arquivo.
        let safe: String = folder.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
        self.stamp_dir.join(format!(".hook-{}-{safe}.stamp", phase.as_str()))
    }

    fn recently_fired(&self, folder: &str, phase: Phase, now_ms: i64) -> bool {
        let last = std::fs::read_to_string(self.stamp(folder, phase)).ok().and_then(|s| s.trim().parse::<i64>().ok()).unwrap_or(0);
        last > 0 && now_ms - last < self.min_interval_ms
    }

    fn mark(&self, folder: &str, phase: Phase, now_ms: i64) {
        let _ = std::fs::create_dir_all(&self.stamp_dir);
        let _ = std::fs::write(self.stamp(folder, phase), now_ms.to_string());
    }

    /// Pós: só na passagem de incompleto para completo. A primeira leitura não
    /// conta (não sabemos de onde a pasta veio).
    pub fn post_due(&mut self, folder: &str, completion: f64, now_ms: i64) -> bool {
        let prev = self.completion.insert(folder.into(), completion);
        let due = completion >= 100.0 && matches!(prev, Some(p) if p < 100.0) && !self.recently_fired(folder, Phase::Post, now_ms);
        if due {
            self.mark(folder, Phase::Post, now_ms);
        }
        due
    }

    /// Pré: quando a pasta passa a ter trabalho e antes não tinha.
    pub fn pre_due(&mut self, folder: &str, need_items: u64, now_ms: i64) -> bool {
        let has = need_items > 0;
        let prev = self.had_work.get(folder).copied();
        if !has || prev == Some(true) {
            self.had_work.insert(folder.into(), has);
            return false;
        }
        // Surto que começou dentro da carência não consome a borda: dispara
        // quando ela passar, se ainda houver trabalho. (No Electron ele era
        // marcado como visto e a tarefa de pré nunca rodava para ele.)
        if self.recently_fired(folder, Phase::Pre, now_ms) {
            return false;
        }
        self.had_work.insert(folder.into(), true);
        self.mark(folder, Phase::Pre, now_ms);
        true
    }

    /// Uma varredura: pré antes do pós, e pré bloqueante que falha pausa a pasta.
    pub async fn check<H: SchedulerHooks>(&mut self, conn: &Connection, client: &Client, hooks: &H) -> Vec<Fired> {
        let mut fired = Vec::new();
        let list = match HooksRepo(conn).list().await {
            Ok(l) => l,
            Err(e) => {
                tracing::warn!("hooks da rede: {e}");
                return fired;
            }
        };
        for h in list {
            let st = match client.get(&format!("/rest/db/completion?folder={}", enc(&h.folder_id))).await {
                Ok(v) => v,
                Err(e) => {
                    tracing::warn!(folder = %h.folder_id, "progresso da pasta: {e}");
                    continue;
                }
            };
            let now = chrono::Utc::now().timestamp_millis();
            if let Some(task) = h.pre_task_id.as_deref() {
                if self.pre_due(&h.folder_id, st.get("needItems").and_then(Value::as_u64).unwrap_or(0), now) {
                    let f = run(conn, &h.folder_id, task, Phase::Pre, hooks).await;
                    if h.pre_blocks && !f.ok {
                        tracing::warn!(folder = %h.folder_id, task, reason = ?f.reason, "pré-sincronismo falhou: pasta pausada");
                        if let Err(e) = client.req(Method::PATCH, &format!("/rest/config/folders/{}", enc(&h.folder_id)), Some(&json!({ "paused": true }))).await {
                            tracing::warn!(folder = %h.folder_id, "não consegui pausar: {e}");
                        }
                    }
                    fired.push(f);
                }
            }
            let completion = st.get("completion").and_then(Value::as_f64).unwrap_or(0.0);
            if let Some(task) = h.post_task_id.as_deref() {
                if self.post_due(&h.folder_id, completion, now) {
                    fired.push(run(conn, &h.folder_id, task, Phase::Post, hooks).await);
                }
            }
            // Compactar DEPOIS do pós e só em 100%: arquivo ainda chegando viraria
            // um container truncado com cara de completo, e o original seria apagado.
            if h.compression.mode != super::compress::Mode::None && completion >= 100.0 {
                compress_folder(client, &h).await;
            }
        }
        fired
    }
}

async fn folder_path(client: &Client, id: &str) -> Option<PathBuf> {
    client.get(&format!("/rest/config/folders/{}", enc(id))).await.ok().and_then(|f| f.get("path").and_then(Value::as_str).map(PathBuf::from))
}

async fn compress_folder(client: &Client, h: &FolderHooks) {
    let (Some(path), Some(c)) = (folder_path(client, &h.folder_id).await, super::compress::Compressor::find()) else {
        tracing::warn!(folder = %h.folder_id, "compactação: pasta ou 7-Zip não encontrados");
        return;
    };
    match c.compress(&path, h.compression.clone()).await {
        Ok(o) if o.ok => {
            if o.added + o.updated > 0 {
                tracing::info!(folder = %h.folder_id, added = o.added, updated = o.updated, before = o.bytes_before, after = o.bytes_after, "pasta da rede compactada");
            }
        }
        Ok(o) => tracing::warn!(folder = %h.folder_id, reason = ?o.reason, detail = ?o.detail, "compactação falhou"),
        Err(e) => tracing::warn!(folder = %h.folder_id, "compactação: {e}"),
    }
}

async fn run<H: SchedulerHooks>(conn: &Connection, folder: &str, task_id: &str, phase: Phase, hooks: &H) -> Fired {
    let mut f = Fired { folder_id: folder.into(), task_id: task_id.into(), phase: phase.as_str(), ok: false, reason: None };
    let task = match TaskRepo(conn).get(task_id).await {
        Ok(t) => t,
        Err(_) => {
            f.reason = Some("network.hookTaskMissing".into());
            return f;
        }
    };
    if !task.enabled {
        f.reason = Some("network.hookTaskDisabled".into());
        return f;
    }
    tracing::info!(target: "audit", phase = phase.as_str(), folder, task = %task.name, "tarefa disparada pela rede");
    match run_and_record(conn, &task, hooks).await {
        Ok(entry) => {
            f.ok = entry.status == RunStatus::Success;
            if !f.ok {
                f.reason = Some(entry.message.clone());
            }
            hooks.on_finished(&entry);
        }
        Err(e) => f.reason = Some(e.to_string()),
    }
    f
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn borda_e_carencia_compartilhada_entre_processos() {
        let dir = tempfile::tempdir().unwrap();
        // Relógio real nunca vale 0; carimbo 0 é "nunca disparou".
        const T: i64 = 1_700_000_000_000;
        let mut a = Bridge::new(dir.path().into());
        // Primeira leitura já em 100: não dispara (não houve transição vista).
        assert!(!a.post_due("f", 100.0, T + 0));
        assert!(!a.post_due("f", 40.0, T + 1_000));
        assert!(a.post_due("f", 100.0, T + 2_000));
        // Parada em 100: não repete.
        assert!(!a.post_due("f", 100.0, T + 3_000));
        // Outro processo (troca de lease) vê a mesma transição: a carência em disco segura.
        let mut b = Bridge::new(dir.path().into());
        b.post_due("f", 50.0, T + 4_000);
        assert!(!b.post_due("f", 100.0, T + 5_000));
        // Passada a carência, dispara de novo.
        b.post_due("f", 50.0, T + 400_000);
        assert!(b.post_due("f", 100.0, T + 400_001));

        assert!(a.pre_due("g", 3, T + 0));
        assert!(!a.pre_due("g", 5, T + 1_000), "surto em andamento não repete");
        assert!(!a.pre_due("g", 0, T + 2_000));
        assert!(!a.pre_due("g", 2, T + 3_000), "dentro da carência");
        assert!(a.pre_due("g", 2, T + 400_000));
    }

    #[tokio::test]
    async fn grava_valida_tarefa_e_apaga_quando_vazio() {
        let db = crate::db::Db::open(&crate::db::DbConfig::Memory).await.unwrap();
        let repo = HooksRepo(db.conn());
        let bad = FolderHooks { folder_id: "f".into(), post_task_id: Some("nao-existe".into()), ..Default::default() };
        assert!(repo.save(&bad, None).await.is_err());
        let task = TaskRepo(db.conn()).create(serde_json::from_value(json!({ "name": "t", "cronExpression": "0 0 * * *", "scriptPath": "/bin/true" })).unwrap()).await.unwrap();
        repo.save(&FolderHooks { folder_id: "f".into(), pre_task_id: Some(task.id.clone()), post_task_id: Some(" ".into()), pre_blocks: true, ..Default::default() }, None).await.unwrap();
        let h = repo.get("f").await.unwrap();
        assert_eq!((h.pre_task_id.as_deref(), h.post_task_id.as_deref(), h.pre_blocks), (Some(task.id.as_str()), None, true));
        repo.save(&FolderHooks { folder_id: "f".into(), ..Default::default() }, None).await.unwrap();
        assert!(repo.list().await.unwrap().is_empty());
        // Só compactação também é motivo para guardar; container dentro da pasta é recusado.
        let dir = tempfile::tempdir().unwrap();
        let inside = super::super::compress::Policy { mode: super::super::compress::Mode::Archive, archive_path: dir.path().join("c.7z").display().to_string(), ..Default::default() };
        assert!(repo.save(&FolderHooks { folder_id: "f".into(), compression: inside, ..Default::default() }, Some(dir.path())).await.is_err());
        let per_file = super::super::compress::Policy { mode: super::super::compress::Mode::PerFile, level: 0, ..Default::default() };
        repo.save(&FolderHooks { folder_id: "f".into(), compression: per_file, ..Default::default() }, Some(dir.path())).await.unwrap();
        assert_eq!(repo.get("f").await.unwrap().compression.level, 5);
    }
}
