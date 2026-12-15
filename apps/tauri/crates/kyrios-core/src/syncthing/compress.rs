//! Compactação das pastas sincronizadas (porta de `folderCompressor.js`).
//!
//! Dois modos, nenhum ligado por padrão:
//!
//! - `perFile`: cada arquivo vira um `.7z` ao lado; reversível arquivo a
//!   arquivo, e apagar o original libera o espaço na hora.
//! - `archive`: tudo num container por pasta, incremental (`u` anexa sem
//!   reescrever, `d` remove de verdade — medido no Electron com o 7-Zip 25).
//!
//! O original só sai DEPOIS do container conferido. O container nunca fica
//! dentro da pasta sincronizada: sincronizaria junto e a cópia dele seria
//! arquivada de novo dentro dele, um ciclo sem fim.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::process;

pub const DEFAULT_LEVEL: u8 = 5;
const TIMEOUT: Duration = Duration::from_secs(600);
/// O manifest é o que permite reverter: sem ele o container não diz de onde
/// veio cada entrada, nem qual apagar quando a origem some.
pub const MANIFEST_SUFFIX: &str = ".kyrios-manifest.json";

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub enum Mode {
    #[default]
    None,
    PerFile,
    Archive,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Policy {
    pub mode: Mode,
    pub level: u8,
    /// Só no modo `archive`.
    pub archive_path: String,
    /// Vazio = todas. Com ponto e minúsculas (`.log`).
    pub extensions: Vec<String>,
    /// Segmento (`node_modules`) ou caminho relativo (`a/b`).
    pub excludes: Vec<String>,
    pub min_size_bytes: u64,
}

impl Default for Policy {
    fn default() -> Self {
        Self { mode: Mode::None, level: DEFAULT_LEVEL, archive_path: String::new(), extensions: vec![], excludes: vec![], min_size_bytes: 0 }
    }
}

impl Policy {
    pub fn normalized(mut self) -> Self {
        if !(1..=9).contains(&self.level) {
            self.level = DEFAULT_LEVEL;
        }
        self.archive_path = self.archive_path.trim().to_string();
        self.extensions = self
            .extensions
            .iter()
            .map(|e| e.trim().to_lowercase())
            .filter(|e| !e.is_empty())
            .map(|e| if e.starts_with('.') { e } else { format!(".{e}") })
            .collect();
        self.excludes = self.excludes.iter().map(|e| e.trim().trim_matches(['/', '\\']).replace('\\', "/")).filter(|e| !e.is_empty()).collect();
        self
    }
}

/// Recusa a configuração que faria o container sincronizar para dentro dele
/// mesmo — o ciclo só apareceria depois de horas de transferência.
pub fn validate(policy: &Policy, folder: &str) -> std::result::Result<(), &'static str> {
    if policy.mode != Mode::Archive {
        return Ok(());
    }
    let a = policy.archive_path.trim();
    if a.is_empty() {
        return Err("network.compression.archivePathRequired");
    }
    if !Path::new(a).is_absolute() {
        return Err("network.compression.archivePathNotAbsolute");
    }
    let a = super::model::lexical(Path::new(a)).display().to_string();
    let f = super::model::lexical(Path::new(folder)).display().to_string();
    if crate::sync::repo::is_within(&a, &f) {
        return Err("network.compression.archiveInsideFolder");
    }
    Ok(())
}

/// O que o próprio compactador produz não entra no ciclo seguinte: o `.7z`
/// por arquivo seria compactado de novo e o manifest arquivado nele mesmo.
fn own_artifact(rel: &str, p: &Policy) -> bool {
    let name = rel.rsplit('/').next().unwrap_or(rel).to_lowercase();
    name.ends_with(MANIFEST_SUFFIX) || (p.mode == Mode::PerFile && name.ends_with(".7z"))
}

/// `rel` em notação `/`. Exclusão sem barra casa um segmento inteiro:
/// `node_modules` pega `a/node_modules/b.txt` (prefixo ou sufixo não pegariam).
pub fn excluded(rel: &str, p: &Policy) -> bool {
    p.excludes.iter().any(|x| if x.contains('/') { rel == x || rel.starts_with(&format!("{x}/")) } else { rel.split('/').any(|s| s == x) })
}

fn ext_ok(rel: &str, p: &Policy) -> bool {
    if p.extensions.is_empty() {
        return true;
    }
    let name = rel.rsplit('/').next().unwrap_or(rel).to_lowercase();
    match name.rfind('.') {
        Some(i) if i > 0 => p.extensions.iter().any(|e| *e == name[i..]),
        _ => false,
    }
}

#[derive(Debug, Clone)]
pub struct Entry {
    pub full: PathBuf,
    /// Relativo à pasta, com `/`: o nome dentro do container e no manifest.
    pub rel: String,
    pub size: u64,
    pub mtime_ms: i64,
}

/// Arquivos que a política compacta. Links e junções não são seguidos: um
/// link para fora da pasta faria o compactador apagar o que não é dela.
pub fn walk(root: &Path, p: &Policy) -> Vec<Entry> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let full = e.path();
            let Ok(rel) = full.strip_prefix(root) else { continue };
            let rel = rel.to_string_lossy().replace('\\', "/");
            if excluded(&rel, p) {
                continue;
            }
            let Ok(meta) = std::fs::symlink_metadata(&full) else { continue };
            if meta.file_type().is_symlink() {
                continue;
            }
            if meta.is_dir() {
                stack.push(full);
            } else if meta.is_file() && !own_artifact(&rel, p) && ext_ok(&rel, p) && meta.len() >= p.min_size_bytes {
                let mtime_ms = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as i64).unwrap_or(0);
                out.push(Entry { full, rel, size: meta.len(), mtime_ms });
            }
        }
    }
    out.sort_by(|a, b| a.rel.cmp(&b.rel));
    out
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Manifest {
    pub entries: BTreeMap<String, ManifestEntry>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct ManifestEntry {
    pub mtime: i64,
    pub size: u64,
}

pub fn manifest_path(archive: &Path) -> PathBuf {
    PathBuf::from(format!("{}{MANIFEST_SUFFIX}", archive.display()))
}

/// Sem manifest (primeira vez ou apagado) começa vazio: o próximo ciclo
/// reconstrói comparando com o disco.
fn read_manifest(archive: &Path) -> Manifest {
    std::fs::read_to_string(manifest_path(archive)).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

fn write_manifest(archive: &Path, m: &Manifest) -> std::io::Result<()> {
    if let Some(d) = archive.parent() {
        std::fs::create_dir_all(d)?;
    }
    let path = manifest_path(archive);
    let tmp = PathBuf::from(format!("{}.part", path.display()));
    std::fs::write(&tmp, serde_json::to_vec_pretty(m).unwrap_or_default())?;
    std::fs::rename(tmp, path)
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Outcome {
    pub ok: bool,
    pub mode: Option<Mode>,
    /// Código i18n da falha (`network.compression.*`).
    pub reason: Option<String>,
    pub detail: Option<String>,
    pub file: Option<String>,
    pub added: u32,
    pub updated: u32,
    pub removed: u32,
    pub bytes_before: u64,
    pub bytes_after: u64,
    /// Entradas que o `d` não conseguiu tirar do container (resultado parcial).
    pub failed: Vec<String>,
}

impl Outcome {
    fn fail(mut self, reason: &str, detail: impl Into<String>, file: Option<&str>) -> Self {
        self.ok = false;
        self.reason = Some(reason.into());
        self.detail = Some(detail.into());
        self.file = file.map(String::from);
        self
    }
}

pub struct Compressor {
    pub seven_zip: Option<PathBuf>,
}

impl Compressor {
    /// 7-Zip escolhido em Configurações → Ferramentas, ou o encontrado.
    pub async fn configured(conn: &libsql::Connection) -> Self {
        let c = crate::backup::tools::load(conn).await.unwrap_or_default();
        Self { seven_zip: crate::backup::compress::find_7z(Some(&c.seven_zip).filter(|s| !s.is_empty()).map(String::as_str)) }
    }

    /// O 7-Zip sai com 1 em "avisou mas comprimiu"; só zero é sucesso.
    async fn seven(&self, args: Vec<String>) -> std::result::Result<String, String> {
        let exe = self.seven_zip.as_ref().ok_or("sevenZipMissing")?;
        let out = process::run(exe, &args, TIMEOUT).await.map_err(|e| e.to_string())?;
        if out.success() { Ok(out.stdout) } else { Err(out.message()) }
    }

    pub async fn compress(&self, folder: &Path, policy: &Policy) -> Outcome {
        let p = policy.clone().normalized();
        let base = Outcome { mode: Some(p.mode), ..Default::default() };
        if let Err(code) = validate(&p, &folder.display().to_string()) {
            return base.fail(code, "", None);
        }
        if p.mode == Mode::None {
            return Outcome { ok: true, ..base };
        }
        if !folder.is_dir() {
            return base.fail("network.compression.folderMissing", folder.display().to_string(), None);
        }
        if self.seven_zip.is_none() {
            return base.fail("network.compression.sevenZipMissing", "", None);
        }
        let (root, pc) = (folder.to_path_buf(), p.clone());
        let files = tokio::task::spawn_blocking(move || walk(&root, &pc)).await.unwrap_or_default();
        match p.mode {
            Mode::PerFile => self.per_file(files, &p, base).await,
            Mode::Archive => self.archive(folder, files, &p, base).await,
            Mode::None => base,
        }
    }

    async fn per_file(&self, files: Vec<Entry>, p: &Policy, mut r: Outcome) -> Outcome {
        for f in files {
            let target = PathBuf::from(format!("{}.7z", f.full.display()));
            if let Ok(m) = std::fs::metadata(&target) {
                // Container mais novo que a origem já é o compactado.
                let t = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as i64).unwrap_or(0);
                if t >= f.mtime_ms {
                    continue;
                }
                r.updated += 1;
            } else {
                r.added += 1;
            }
            // `--` antes dos nomes: um arquivo chamado `-sdel` viraria opção.
            let args = vec!["a".into(), "-t7z".into(), format!("-mx={}", p.level), "-bd".into(), "-y".into(), "--".into(), target.display().to_string(), f.full.display().to_string()];
            if let Err(e) = self.seven(args).await {
                return r.fail("network.compression.failed", e, Some(&f.rel));
            }
            // O 7-Zip já saiu com 0 deixando o arquivo pela metade; conferir
            // ANTES de apagar o original.
            let size = std::fs::metadata(&target).map(|m| m.len()).unwrap_or(0);
            if size == 0 {
                let _ = std::fs::remove_file(&target);
                return r.fail("network.compression.failed", "empty container", Some(&f.rel));
            }
            r.bytes_before += f.size;
            r.bytes_after += size;
            if let Err(e) = std::fs::remove_file(&f.full) {
                return r.fail("network.compression.failed", e.to_string(), Some(&f.rel));
            }
        }
        r.ok = true;
        r
    }

    /// Primeiro sai do container o que sumiu da origem, depois entra o novo:
    /// na ordem inversa o `u` reescreveria um arquivo que estava saindo.
    async fn archive(&self, folder: &Path, files: Vec<Entry>, p: &Policy, mut r: Outcome) -> Outcome {
        let archive = super::model::lexical(Path::new(&p.archive_path));
        let mut m = read_manifest(&archive);
        let on_disk: std::collections::HashSet<&str> = files.iter().map(|f| f.rel.as_str()).collect();
        let gone: Vec<String> = m.entries.keys().filter(|k| !on_disk.contains(k.as_str())).cloned().collect();
        for rel in gone {
            if !archive.is_file() {
                break;
            }
            if let Err(e) = self.seven(vec!["d".into(), "-y".into(), "--".into(), archive.display().to_string(), rel.clone()]).await {
                // Ou o 7z recusou, ou a entrada já não estava lá (queda entre
                // o `d` e o manifest). Listar distingue; sem isso uma entrada
                // órfã faria toda execução futura falhar para sempre.
                if self.contains(&archive, &rel).await {
                    tracing::warn!(entry = %rel, "compactação: não removeu do container: {e}");
                    r.failed.push(rel);
                    continue;
                }
            }
            m.entries.remove(&rel);
            r.removed += 1;
            let _ = write_manifest(&archive, &m);
        }
        for f in files {
            let known = m.entries.get(&f.rel).copied();
            if known.is_some_and(|k| k.mtime >= f.mtime_ms) {
                continue;
            }
            let verb = if known.is_some() { "u" } else { "a" };
            // Caminho relativo com cwd na pasta: o absoluto dentro do .7z
            // faria a extração recriar C:\Users\... sob o destino.
            let args = vec![verb.into(), "-t7z".into(), format!("-mx={}", p.level), "-bd".into(), "-y".into(), "--".into(), archive.display().to_string(), f.rel.clone()];
            let res = self.seven_in(folder, args).await;
            if let Err(e) = res {
                return r.fail("network.compression.failed", e, Some(&f.rel));
            }
            if !archive.is_file() {
                return r.fail("network.compression.failed", "container not created", Some(&f.rel));
            }
            if known.is_some() { r.updated += 1 } else { r.added += 1 }
            m.entries.insert(f.rel.clone(), ManifestEntry { mtime: f.mtime_ms, size: f.size });
            // Manifest gravado a cada arquivo: uma queda deixa no máximo um
            // arquivo para trás, que só é recolocado (inofensivo).
            if let Err(e) = write_manifest(&archive, &m).and_then(|_| std::fs::remove_file(&f.full)) {
                return r.fail("network.compression.failed", e.to_string(), Some(&f.rel));
            }
        }
        if r.failed.is_empty() {
            r.ok = true;
        } else {
            let detail = r.failed.join(", ");
            r = r.fail("network.compression.partial", detail, None);
        }
        r
    }

    async fn seven_in(&self, cwd: &Path, args: Vec<String>) -> std::result::Result<String, String> {
        let exe = self.seven_zip.as_ref().ok_or("sevenZipMissing")?;
        let mut cmd = tokio::process::Command::new(exe);
        cmd.args(&args).current_dir(cwd).stdin(std::process::Stdio::null()).kill_on_drop(true);
        #[cfg(windows)]
        {
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let out = tokio::time::timeout(TIMEOUT, cmd.output()).await.map_err(|_| "timeout".to_string())?.map_err(|e| e.to_string())?;
        if out.status.success() { Ok(String::from_utf8_lossy(&out.stdout).into()) } else { Err(String::from_utf8_lossy(&out.stderr).trim().chars().take(2000).collect()) }
    }

    /// O 7z lista data, hora, atributos e tamanho antes do nome: o que
    /// identifica a entrada é o fim da linha.
    async fn contains(&self, archive: &Path, rel: &str) -> bool {
        let Ok(out) = self.seven(vec!["l".into(), "-ba".into(), "--".into(), archive.display().to_string()]).await else { return false };
        list_contains(&out, rel)
    }

    /// Extrai o container de volta na pasta: o único caminho de volta.
    pub async fn restore(&self, folder: &Path, policy: &Policy) -> Outcome {
        let p = policy.clone().normalized();
        let base = Outcome { mode: Some(p.mode), ..Default::default() };
        if p.mode != Mode::Archive {
            return base.fail("network.compression.archivePathRequired", "", None);
        }
        if let Err(code) = validate(&p, &folder.display().to_string()) {
            return base.fail(code, "", None);
        }
        let archive = super::model::lexical(Path::new(&p.archive_path));
        if !archive.is_file() {
            return base.fail("network.compression.archiveMissing", archive.display().to_string(), None);
        }
        if let Err(e) = std::fs::create_dir_all(folder) {
            return base.fail("network.compression.failed", e.to_string(), None);
        }
        if let Err(e) = self.seven(vec!["x".into(), "-y".into(), "-bd".into(), format!("-o{}", folder.display()), "--".into(), archive.display().to_string()]).await {
            return base.fail("network.compression.failed", e, None);
        }
        Outcome { ok: true, added: read_manifest(&archive).entries.len() as u32, ..base }
    }
}

pub fn list_contains(listing: &str, rel: &str) -> bool {
    let alvo = rel.replace('\\', "/");
    listing.lines().any(|l| {
        let l = l.trim().replace('\\', "/");
        l == alvo || l.ends_with(&format!(" {alvo}"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pol(mode: Mode) -> Policy {
        Policy { mode, archive_path: "/bk/c.7z".into(), ..Default::default() }.normalized()
    }

    #[test]
    fn container_dentro_da_pasta_e_recusado() {
        let mut p = pol(Mode::Archive);
        assert!(validate(&p, "/dados/pasta").is_ok());
        p.archive_path = "/dados/pasta/sub/c.7z".into();
        assert_eq!(validate(&p, "/dados/pasta"), Err("network.compression.archiveInsideFolder"));
        p.archive_path = "/dados/pasta/../pasta/c.7z".into();
        assert_eq!(validate(&p, "/dados/pasta"), Err("network.compression.archiveInsideFolder"), "`..` não escapa");
        p.archive_path = "/dados/pasta-bk/c.7z".into();
        assert!(validate(&p, "/dados/pasta").is_ok(), "prefixo de nome não é dentro");
        p.archive_path = "rel/c.7z".into();
        assert_eq!(validate(&p, "/dados/pasta"), Err("network.compression.archivePathNotAbsolute"));
        p.archive_path = "".into();
        assert_eq!(validate(&p, "/dados/pasta"), Err("network.compression.archivePathRequired"));
        assert!(validate(&pol(Mode::PerFile), "/x").is_ok());
    }

    #[test]
    fn exclusao_por_segmento_e_por_caminho() {
        let p = Policy { excludes: vec!["node_modules".into(), "/a/b/".into()], ..pol(Mode::PerFile) }.normalized();
        assert!(excluded("x/node_modules/y.txt", &p));
        assert!(excluded("node_modules", &p));
        assert!(!excluded("x/node_modules2/y.txt", &p));
        assert!(excluded("a/b/c.txt", &p));
        assert!(!excluded("a/bc.txt", &p));
    }

    #[test]
    fn varredura_pula_artefatos_links_e_filtros() {
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        std::fs::create_dir_all(r.join("sub/node_modules")).unwrap();
        std::fs::write(r.join("a.LOG"), "x".repeat(10)).unwrap();
        std::fs::write(r.join("b.txt"), "x").unwrap();
        std::fs::write(r.join("sub/c.log"), "x".repeat(10)).unwrap();
        std::fs::write(r.join("sub/node_modules/d.log"), "x".repeat(10)).unwrap();
        std::fs::write(r.join("old.log.7z"), "x").unwrap();
        std::fs::write(r.join(format!("c.7z{MANIFEST_SUFFIX}")), "{}").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("/etc/hostname", r.join("link.log")).unwrap();
        let p = Policy { extensions: vec!["LOG".into()], excludes: vec!["node_modules".into()], min_size_bytes: 5, ..pol(Mode::PerFile) }.normalized();
        let rels: Vec<String> = walk(r, &p).into_iter().map(|e| e.rel).collect();
        assert_eq!(rels, vec!["a.LOG", "sub/c.log"]);
        let all: Vec<String> = walk(r, &pol(Mode::PerFile)).into_iter().map(|e| e.rel).collect();
        assert!(!all.iter().any(|x| x.ends_with(".7z") || x.ends_with(MANIFEST_SUFFIX) || x == "link.log"), "{all:?}");
    }

    #[test]
    fn listagem_do_7z_casa_pelo_fim_da_linha() {
        let l = "2026-10-01 10:00:00 ....A           12           10  fotos/viagem/a b.jpg\n2026-10-01 10:00:00 ....A 3 3  x.txt";
        assert!(list_contains(l, "fotos/viagem/a b.jpg"));
        assert!(list_contains(l, "fotos\\viagem\\a b.jpg"));
        assert!(!list_contains(l, "b.jpg/x"));
        assert!(!list_contains(l, "viagem"));
    }

    #[tokio::test]
    async fn sem_7zip_nao_toca_em_nada() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("a.txt"), "x").unwrap();
        let c = Compressor { seven_zip: None };
        let o = c.compress(d.path(), &pol(Mode::PerFile)).await;
        assert_eq!(o.reason.as_deref(), Some("network.compression.sevenZipMissing"));
        assert!(d.path().join("a.txt").exists());
        assert!(c.compress(d.path(), &Policy::default()).await.ok, "modo desligado é no-op");
    }

    /// 7z falso (shell): cria o container com o conteúdo e registra os
    /// argumentos. Confere a ordem "container conferido, depois apaga".
    #[cfg(unix)]
    #[tokio::test]
    async fn por_arquivo_apaga_so_depois_do_container() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let bin = d.path().join("7z");
        let log = d.path().join("args.log");
        std::fs::write(&bin, format!("#!/bin/sh\necho \"$@\" >> '{}'\nfor last; do :; done\ncase \"$*\" in *vazio*) : > \"$7\";; *) cat \"$last\" > \"$7\";; esac\n", log.display())).unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let folder = d.path().join("pasta");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("-sdel.txt"), "dados").unwrap();
        std::fs::write(folder.join("vazio.txt"), "dados").unwrap();
        let c = Compressor { seven_zip: Some(bin) };
        let o = c.compress(&folder, &pol(Mode::PerFile)).await;
        // `-sdel.txt` vem antes de `vazio.txt` e entra; o vazio falha e fica.
        assert!(!o.ok);
        assert_eq!(o.file.as_deref(), Some("vazio.txt"));
        assert!(folder.join("-sdel.txt.7z").exists() && !folder.join("-sdel.txt").exists());
        assert!(folder.join("vazio.txt").exists(), "falha não apaga o original");
        let args = std::fs::read_to_string(&log).unwrap();
        assert!(args.lines().next().unwrap().contains("-y -- "), "{args}");
    }
}
