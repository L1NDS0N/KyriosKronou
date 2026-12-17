//! Compactação das pastas sincronizadas (porta do folderCompressor.js).
//!
//! Dois modos, nenhum ligado por padrão:
//!  - `perFile`: cada arquivo vira um `.7z` ao lado; reversível arquivo a arquivo.
//!  - `archive`: tudo num container por pasta, incremental (`a`/`u`), com
//!    manifesto para reverter. O container só cresce e atualiza: NUNCA remove
//!    entrada sozinho (ver `archive`).
//!
//! O original só é apagado DEPOIS de o container existir e não estar vazio: o
//! 7-Zip sai com 0 em casos que deixam o arquivo pela metade.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::process::run_in;
use crate::{Error, Result};

const TIMEOUT: Duration = Duration::from_secs(600);
pub const MANIFEST_SUFFIX: &str = ".kyrios-manifest.json";

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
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
    /// Só o modo `archive`: caminho absoluto do container, FORA da pasta.
    pub archive_path: String,
    /// Vazio = todas. Com ponto e em minúsculas depois de `normalized`.
    pub extensions: Vec<String>,
    /// Segmento (`node_modules`) ou caminho relativo (`a/b`); nunca compactados.
    pub excludes: Vec<String>,
    pub min_size_bytes: u64,
}

impl Default for Policy {
    fn default() -> Self {
        Self { mode: Mode::None, level: 5, archive_path: String::new(), extensions: Vec::new(), excludes: Vec::new(), min_size_bytes: 0 }
    }
}

impl Policy {
    pub fn normalized(mut self) -> Self {
        if !(1..=9).contains(&self.level) {
            self.level = 5;
        }
        self.archive_path = self.archive_path.trim().into();
        self.extensions = self
            .extensions
            .iter()
            .map(|e| e.trim().to_lowercase())
            .filter(|e| !e.is_empty() && e != ".")
            .map(|e| if e.starts_with('.') { e } else { format!(".{e}") })
            .collect();
        self.excludes = self.excludes.iter().map(|e| e.trim().trim_matches('/').to_string()).filter(|e| !e.is_empty()).collect();
        self
    }
}

fn err(key: &str) -> Error {
    Error::Network(format!("network.compression.{key}"))
}

/// Normalização léxica (`..` e `.`) para comparar caminhos sem tocar no disco.
fn lexical(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn is_within(child: &Path, parent: &Path) -> bool {
    let (c, p) = (lexical(child), lexical(parent));
    #[cfg(windows)]
    let (c, p) = (PathBuf::from(c.to_string_lossy().to_lowercase()), PathBuf::from(p.to_string_lossy().to_lowercase()));
    c != p && c.starts_with(&p)
}

/// Recusa a configuração que faria o container sincronizar para dentro de si
/// mesmo — o ciclo só apareceria depois de horas de transferência.
pub fn validate(policy: Policy, folder: &Path) -> Result<Policy> {
    let p = policy.normalized();
    if p.mode == Mode::Archive {
        if p.archive_path.is_empty() {
            return Err(err("archivePathRequired"));
        }
        let a = Path::new(&p.archive_path);
        if !a.is_absolute() {
            return Err(err("archivePathNotAbsolute"));
        }
        if is_within(a, folder) || lexical(a) == lexical(folder) {
            return Err(err("archiveInsideFolder"));
        }
    }
    Ok(p)
}

fn has_segment(posix: &str, seg: &str) -> bool {
    posix.split('/').any(|s| s == seg)
}

fn excluded(posix: &str, p: &Policy) -> bool {
    p.excludes.iter().any(|ex| if ex.contains('/') { posix == ex || posix.starts_with(&format!("{ex}/")) } else { has_segment(posix, ex) })
}

/// O que o próprio compactador produz não entra no próximo ciclo.
fn own_artifact(posix: &str, p: &Policy) -> bool {
    let name = posix.rsplit('/').next().unwrap_or("").to_lowercase();
    name.ends_with(MANIFEST_SUFFIX) || (p.mode == Mode::PerFile && name.ends_with(".7z") && !p.extensions.iter().any(|e| e == ".7z"))
}

pub fn file_matches(posix: &str, p: &Policy) -> bool {
    if own_artifact(posix, p) || excluded(posix, p) {
        return false;
    }
    let ext = posix.rsplit('/').next().and_then(|n| n.rfind('.').map(|i| n[i..].to_lowercase())).unwrap_or_default();
    p.extensions.is_empty() || p.extensions.contains(&ext)
}

#[derive(Debug, Clone)]
pub struct Entry {
    pub full: PathBuf,
    /// Relativo à pasta, com `/`: o nome dentro do container e no manifesto.
    pub rel: String,
    pub size: u64,
    pub mtime_ms: i64,
}

/// Arquivos a compactar. Pastas passam só pelo filtro de exclusão — no Electron
/// o filtro de extensão valia para pasta também (que não tem extensão), e com
/// extensões configuradas nenhuma subpasta era percorrida.
pub fn walk(root: &Path, p: &Policy) -> Vec<Entry> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let full = e.path();
            let Ok(rel) = full.strip_prefix(root) else { continue };
            let posix = rel.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/");
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() {
                if !excluded(&posix, p) {
                    stack.push(full);
                }
            } else if ft.is_file() && file_matches(&posix, p) {
                let Ok(md) = e.metadata() else { continue };
                if md.len() < p.min_size_bytes {
                    continue;
                }
                let mtime_ms = md.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as i64).unwrap_or(0);
                out.push(Entry { full, rel: posix, size: md.len(), mtime_ms });
            }
        }
    }
    out.sort_by(|a, b| a.rel.cmp(&b.rel));
    out
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Manifest {
    pub entries: BTreeMap<String, ManifestEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManifestEntry {
    pub mtime: i64,
    pub size: u64,
}

fn manifest_path(archive: &Path) -> PathBuf {
    PathBuf::from(format!("{}{MANIFEST_SUFFIX}", archive.display()))
}

fn read_manifest(archive: &Path) -> Manifest {
    // Sem manifesto (primeira vez ou apagado) começa vazio: seguro.
    std::fs::read_to_string(manifest_path(archive)).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

fn write_manifest(archive: &Path, m: &Manifest) -> Result<()> {
    if let Some(d) = archive.parent() {
        std::fs::create_dir_all(d)?;
    }
    std::fs::write(manifest_path(archive), serde_json::to_vec_pretty(m)?)?;
    Ok(())
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Outcome {
    pub ok: bool,
    pub reason: Option<String>,
    pub detail: Option<String>,
    pub added: u32,
    pub updated: u32,
    pub bytes_before: u64,
    pub bytes_after: u64,
}

impl Outcome {
    fn fail(mut self, detail: impl Into<String>, file: &str) -> Self {
        self.ok = false;
        self.reason = Some("network.compression.failed".into());
        self.detail = Some(format!("{file}: {}", detail.into()));
        self
    }
}

pub struct Compressor {
    pub seven_zip: PathBuf,
}

impl Compressor {
    pub fn find() -> Option<Self> {
        crate::backup::compress::find_7z(None).map(|seven_zip| Self { seven_zip })
    }

    async fn seven(&self, args: &[String], cwd: Option<&Path>) -> std::result::Result<String, String> {
        let out = run_in(&self.seven_zip, args, TIMEOUT, cwd).await.map_err(|e| e.to_string())?;
        // 7z sai com 1 em "avisou"; só o zero é sucesso.
        if out.success() {
            Ok(out.stdout)
        } else {
            Err(out.message())
        }
    }

    pub async fn compress(&self, folder: &Path, policy: Policy) -> Result<Outcome> {
        let p = validate(policy, folder)?;
        if p.mode == Mode::None {
            return Ok(Outcome { ok: true, ..Default::default() });
        }
        if !folder.is_dir() {
            return Err(err("folderMissing"));
        }
        let files = walk(folder, &p);
        Ok(match p.mode {
            Mode::PerFile => self.per_file(&files, &p).await,
            _ => self.archive(folder, &files, &p).await?,
        })
    }

    async fn per_file(&self, files: &[Entry], p: &Policy) -> Outcome {
        let mut o = Outcome::default();
        for f in files {
            let target = PathBuf::from(format!("{}.7z", f.full.display()));
            if let Ok(md) = std::fs::metadata(&target) {
                let t = md.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as i64).unwrap_or(0);
                // .7z mais novo que a origem já é o compactado.
                if t >= f.mtime_ms {
                    continue;
                }
                o.updated += 1;
                let _ = std::fs::remove_file(&target);
            } else {
                o.added += 1;
            }
            let args = vec!["a".into(), "-t7z".into(), format!("-mx={}", p.level), "-bd".into(), target.display().to_string(), f.full.display().to_string()];
            if let Err(e) = self.seven(&args, None).await {
                return o.fail(e, &f.rel);
            }
            let size = std::fs::metadata(&target).map(|m| m.len()).unwrap_or(0);
            if !target.exists() || (size == 0 && f.size > 0) {
                let _ = std::fs::remove_file(&target);
                return o.fail("container", &f.rel);
            }
            o.bytes_before += f.size;
            o.bytes_after += size;
            if let Err(e) = std::fs::remove_file(&f.full) {
                return o.fail(e.to_string(), &f.rel);
            }
        }
        o.ok = true;
        o
    }

    /// Entra o que é novo, atualiza o que mudou; nada sai do container.
    ///
    /// O Electron tirava do container (`d`) toda entrada do manifesto que não
    /// estivesse no disco. Mas quem apaga o original depois de arquivar é o
    /// próprio compactador: na passada seguinte tudo o que acabara de ser
    /// arquivado "sumira da origem" e era apagado do container — perda total na
    /// segunda execução (reproduzido aqui contra o 7-Zip real). Do disco local
    /// não há como distinguir "apagado na origem" de "arquivado por nós".
    ///
    /// Manifesto gravado a cada arquivo: um crash deixa no máximo um atrás.
    async fn archive(&self, folder: &Path, files: &[Entry], p: &Policy) -> Result<Outcome> {
        let archive = PathBuf::from(&p.archive_path);
        let mut m = read_manifest(&archive);
        let mut o = Outcome::default();
        for f in files {
            let known = m.entries.get(&f.rel);
            if known.is_some_and(|k| k.mtime >= f.mtime_ms) {
                continue;
            }
            let verb = if known.is_some() { "u" } else { "a" };
            // Caminho relativo com cwd na pasta: o container guarda `a/b.txt`,
            // não `C:\Users\...` (que a extração recriaria sob o destino).
            let args = vec![verb.into(), "-t7z".into(), format!("-mx={}", p.level), "-bd".into(), archive.display().to_string(), f.rel.clone()];
            if let Err(e) = self.seven(&args, Some(folder)).await {
                return Ok(o.fail(e, &f.rel));
            }
            if !archive.exists() {
                return Ok(o.fail("container", &f.rel));
            }
            if known.is_some() {
                o.updated += 1;
            } else {
                o.added += 1;
            }
            m.entries.insert(f.rel.clone(), ManifestEntry { mtime: f.mtime_ms, size: f.size });
            std::fs::remove_file(&f.full)?;
            write_manifest(&archive, &m)?;
        }
        write_manifest(&archive, &m)?;
        o.ok = true;
        Ok(o)
    }

    /// Reverter: extrai o container de volta na pasta.
    pub async fn restore(&self, folder: &Path, policy: Policy) -> Result<u32> {
        let p = policy.normalized();
        if p.mode != Mode::Archive || p.archive_path.is_empty() {
            return Err(err("archivePathRequired"));
        }
        let archive = PathBuf::from(&p.archive_path);
        if !archive.exists() {
            return Err(err("archiveMissing"));
        }
        std::fs::create_dir_all(folder)?;
        self.seven(&["x".into(), archive.display().to_string(), format!("-o{}", folder.display()), "-y".into(), "-bd".into()], None)
            .await
            .map_err(|e| Error::Network(format!("network.compression.failed|{e}")))?;
        Ok(read_manifest(&archive).entries.len() as u32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pol(mode: Mode) -> Policy {
        Policy { mode, ..Default::default() }
    }

    #[test]
    fn filtros_e_validacao() {
        let p = Policy { extensions: vec!["LOG".into(), ".txt".into()], excludes: vec!["node_modules".into(), "/a/b/".into()], ..pol(Mode::PerFile) }.normalized();
        assert_eq!(p.extensions, vec![".log", ".txt"]);
        assert!(file_matches("x/y.log", &p));
        assert!(!file_matches("x/y.bin", &p));
        assert!(!file_matches("x/node_modules/y.txt", &p));
        assert!(!file_matches("a/b/c.txt", &p));
        assert!(file_matches("a/bc/c.txt", &p));
        assert!(!file_matches("r.txt.kyrios-manifest.json", &pol(Mode::Archive)));
        assert!(!file_matches("foto.jpg.7z", &pol(Mode::PerFile)));

        let base = std::env::temp_dir().join("kyr-pasta");
        let inside = Policy { archive_path: base.join("sub/../c.7z").display().to_string(), ..pol(Mode::Archive) };
        assert!(validate(inside, &base).is_err());
        assert!(validate(Policy { archive_path: "rel/c.7z".into(), ..pol(Mode::Archive) }, &base).is_err());
        assert!(validate(pol(Mode::Archive), &base).is_err());
        let outside = Policy { archive_path: std::env::temp_dir().join("kyr-arquivo/c.7z").display().to_string(), ..pol(Mode::Archive) };
        assert!(validate(outside, &base).is_ok());
        assert_eq!(validate(Policy { level: 42, ..pol(Mode::None) }, &base).unwrap().level, 5);
    }

    #[test]
    fn com_extensoes_ainda_percorre_subpastas() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("sub/fundo")).unwrap();
        std::fs::write(d.path().join("sub/fundo/a.log"), b"x").unwrap();
        std::fs::write(d.path().join("b.bin"), b"x").unwrap();
        let p = Policy { extensions: vec![".log".into()], ..pol(Mode::PerFile) }.normalized();
        assert_eq!(walk(d.path(), &p).iter().map(|e| e.rel.as_str()).collect::<Vec<_>>(), vec!["sub/fundo/a.log"]);
    }

    impl Compressor {
        async fn archive_contains_for_test(&self, archive: &Path, rel: &str) -> bool {
            self.seven(&["l".into(), "-ba".into(), archive.display().to_string()], None)
                .await
                .map(|out| out.lines().any(|l| l.trim().replace('\\', "/").ends_with(&format!(" {rel}"))))
                .unwrap_or(false)
        }
    }

    /// Contra o 7-Zip de verdade quando houver um (`KYRIOS_TEST_7Z` ou no PATH).
    #[tokio::test]
    async fn ciclo_real_com_7zip() {
        let Some(c) = std::env::var("KYRIOS_TEST_7Z").ok().map(|p| Compressor { seven_zip: p.into() }).or_else(Compressor::find) else { return };
        let d = tempfile::tempdir().unwrap();
        let folder = d.path().join("pasta");
        std::fs::create_dir_all(folder.join("sub")).unwrap();
        std::fs::write(folder.join("sub/um.txt"), "conteúdo um".repeat(100)).unwrap();
        std::fs::write(folder.join("dois.txt"), "dois").unwrap();

        // Por arquivo: .7z ao lado, original some.
        let pf = d.path().join("pf");
        std::fs::create_dir_all(&pf).unwrap();
        std::fs::write(pf.join("a.txt"), "a".repeat(5000)).unwrap();
        let o = c.compress(&pf, pol(Mode::PerFile)).await.unwrap();
        assert!(o.ok && o.added == 1, "{o:?}");
        assert!(pf.join("a.txt.7z").exists() && !pf.join("a.txt").exists());
        assert_eq!(c.compress(&pf, pol(Mode::PerFile)).await.unwrap().added, 0, "não recompacta o próprio .7z");

        // Container: entra tudo, sai o que sumiu da origem, e a restauração devolve.
        let archive = d.path().join("fora/pasta.7z");
        let policy = Policy { archive_path: archive.display().to_string(), ..pol(Mode::Archive) };
        let o = c.compress(&folder, policy.clone()).await.unwrap();
        assert!(o.ok && o.added == 2, "{o:?}");
        assert!(!folder.join("dois.txt").exists() && archive.exists());
        assert!(c.archive_contains_for_test(&archive, "sub/um.txt").await, "caminho relativo dentro do container");
        std::fs::write(folder.join("tres.txt"), "três").unwrap();
        // Segunda passada: o que já foi arquivado (e apagado do disco por nós)
        // continua no container. No Electron, aqui tudo era removido com `d`.
        let o = c.compress(&folder, policy.clone()).await.unwrap();
        assert!(o.ok && o.added == 1 && o.updated == 0, "{o:?}");
        assert!(c.archive_contains_for_test(&archive, "sub/um.txt").await && c.archive_contains_for_test(&archive, "dois.txt").await);
        // Arquivo que volta à origem com conteúdo novo atualiza a entrada.
        std::fs::write(folder.join("dois.txt"), "dois, versão nova").unwrap();
        let o = c.compress(&folder, policy.clone()).await.unwrap();
        assert_eq!((o.added, o.updated), (0, 1));
        let restored = d.path().join("volta");
        assert_eq!(c.restore(&restored, policy).await.unwrap(), 3);
        assert_eq!(std::fs::read_to_string(restored.join("tres.txt")).unwrap(), "três");
        assert_eq!(std::fs::read_to_string(restored.join("dois.txt")).unwrap(), "dois, versão nova");
        assert!(restored.join("sub/um.txt").exists());
    }
}
