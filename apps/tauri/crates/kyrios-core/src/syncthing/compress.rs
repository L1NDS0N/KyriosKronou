//! Compactação das pastas sincronizadas (porta de `folderCompressor.js`).
//!
//! Dois modos, nenhum ligado por padrão:
//!
//! - `perFile`: cada arquivo vira um `.7z` ao lado; reversível arquivo a
//!   arquivo, e apagar o original libera o espaço na hora.
//! - `archive`: tudo num container por pasta, incremental (`a` anexa, `u`
//!   atualiza). O container só cresce e atualiza: NUNCA remove entrada
//!   sozinho (ver `archive`).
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
/// Folgado de propósito: a cada arquivo o 7-Zip reescreve o container, e um
/// container de dezenas de GB passava dos 10 min de antes e nunca terminava.
const TIMEOUT: Duration = Duration::from_secs(2 * 60 * 60);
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
                out.push(Entry { full, rel, size: meta.len(), mtime_ms: mtime_ms(&meta) });
            }
        }
    }
    out.sort_by(|a, b| a.rel.cmp(&b.rel));
    out
}

impl Entry {
    /// O arquivo ainda é o que foi listado? Compactar demora, e apagar um
    /// original gravado nesse meio-tempo levaria a versão nova junto.
    fn unchanged(&self) -> bool {
        std::fs::symlink_metadata(&self.full).is_ok_and(|m| m.is_file() && m.len() == self.size && mtime_ms(&m) == self.mtime_ms)
    }
}

fn mtime_ms(m: &std::fs::Metadata) -> i64 {
    m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as i64).unwrap_or(0)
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
    /// Restauração: já existiam na pasta e ficaram como estavam.
    pub kept: u32,
    pub bytes_before: u64,
    pub bytes_after: u64,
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
                if mtime_ms(&m) >= f.mtime_ms {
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
            if !f.unchanged() {
                // Mudou enquanto comprimia: o original fica, e o container
                // recebe a data antiga para o próximo ciclo atualizá-lo.
                let old = std::time::UNIX_EPOCH + Duration::from_millis((f.mtime_ms - 1).max(0) as u64);
                let _ = std::fs::File::options().write(true).open(&target).and_then(|t| t.set_modified(old));
                continue;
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

    /// Entra o que é novo, atualiza o que mudou; nada sai do container.
    ///
    /// O Electron tirava do container (`d`) toda entrada do manifest que não
    /// estivesse no disco. Mas quem apaga o original depois de arquivar é o
    /// próprio compactador: na passada seguinte tudo o que acabara de ser
    /// arquivado "sumira da origem" e era apagado do container — perda total
    /// na segunda execução (reproduzido contra o 7-Zip real, ver testes). Do
    /// disco local não há como distinguir "apagado na origem" de "arquivado
    /// por nós".
    async fn archive(&self, folder: &Path, files: Vec<Entry>, p: &Policy, mut r: Outcome) -> Outcome {
        let archive = super::model::lexical(Path::new(&p.archive_path));
        let mut m = read_manifest(&archive);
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
            // Se o original mudou enquanto comprimia, fica: a data nova é
            // maior que a do manifest e o próximo ciclo atualiza a entrada.
            if let Err(e) = write_manifest(&archive, &m).and_then(|_| if f.unchanged() { std::fs::remove_file(&f.full) } else { Ok(()) }) {
                return r.fail("network.compression.failed", e.to_string(), Some(&f.rel));
            }
        }
        r.ok = true;
        r
    }

    async fn seven_in(&self, cwd: &Path, args: Vec<String>) -> std::result::Result<String, String> {
        let exe = self.seven_zip.as_ref().ok_or("sevenZipMissing")?;
        let out = process::run_in(exe, &args, TIMEOUT, Some(cwd)).await.map_err(|e| e.to_string())?;
        if out.success() { Ok(out.stdout) } else { Err(out.message()) }
    }

    /// O 7z lista data, hora, atributos e tamanho antes do nome: o que
    /// identifica a entrada é o fim da linha.
    #[cfg(test)]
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
        // Extrair direto na pasta sobrescrevia a versão mais nova que
        // estivesse lá, e uma extração interrompida deixava arquivo pela
        // metade — que o próximo ciclo arquivaria por cima da cópia boa.
        // Por isso: extrai ao lado do container (fora da pasta sincronizada)
        // e só então move, inteiro, o que ainda não existe.
        let staging = Staging(archive.with_file_name(format!(".kyrios-restore-{}", uuid::Uuid::new_v4())));
        if let Err(e) = std::fs::create_dir(&staging.0) {
            return base.fail("network.compression.failed", e.to_string(), None);
        }
        if let Err(e) = self.seven(vec!["x".into(), "-y".into(), "-bd".into(), format!("-o{}", staging.0.display()), "--".into(), archive.display().to_string()]).await {
            return base.fail("network.compression.failed", e, None);
        }
        let dest = folder.to_path_buf();
        // `staging` vai junto e é apagado no fim, com erro ou não.
        match tokio::task::spawn_blocking(move || place(&staging.0, &dest)).await {
            Ok(Ok((added, kept))) => Outcome { ok: true, added, kept, ..base },
            Ok(Err((rel, e))) => base.fail("network.compression.failed", e.to_string(), Some(&rel)),
            Err(e) => base.fail("network.compression.failed", e.to_string(), None),
        }
    }
}

/// Pasta da extração; some no `Drop`.
struct Staging(PathBuf);
impl Drop for Staging {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Leva os arquivos extraídos para a pasta sem tocar nos que já estão lá.
/// Devolve (restaurados, mantidos).
fn place(from: &Path, folder: &Path) -> std::result::Result<(u32, u32), (String, std::io::Error)> {
    let (mut added, mut kept) = (0, 0);
    let all = Policy { mode: Mode::Archive, ..Default::default() };
    for f in walk(from, &all) {
        let target = folder.join(&f.rel);
        if std::fs::symlink_metadata(&target).is_ok() {
            kept += 1;
            continue;
        }
        move_file(&f, &target).map_err(|e| (f.rel.clone(), e))?;
        added += 1;
    }
    Ok((added, kept))
}

/// Renomeia; em outro volume, copia para um `.part` e só então dá o nome.
fn move_file(f: &Entry, target: &Path) -> std::io::Result<()> {
    if let Some(d) = target.parent() {
        std::fs::create_dir_all(d)?;
    }
    if std::fs::rename(&f.full, target).is_ok() {
        return Ok(());
    }
    let part = PathBuf::from(format!("{}.part", target.display()));
    let copied = std::fs::copy(&f.full, &part).and_then(|_| {
        // A data é o que diz ao próximo ciclo que este arquivo já está no
        // container.
        let t = std::fs::metadata(&f.full)?.modified()?;
        std::fs::File::options().write(true).open(&part)?.set_modified(t)?;
        std::fs::rename(&part, target)
    });
    if copied.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    copied
}

#[cfg(test)]
fn list_contains(listing: &str, rel: &str) -> bool {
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
        let abs = crate::testutil::abs;
        let pasta = abs("/dados/pasta");
        let mut p = Policy { archive_path: abs("/bk/c.7z"), ..pol(Mode::Archive) };
        assert!(validate(&p, &pasta).is_ok());
        p.archive_path = abs("/dados/pasta/sub/c.7z");
        assert_eq!(validate(&p, &pasta), Err("network.compression.archiveInsideFolder"));
        p.archive_path = abs("/dados/pasta/../pasta/c.7z");
        assert_eq!(validate(&p, &pasta), Err("network.compression.archiveInsideFolder"), "`..` não escapa");
        p.archive_path = abs("/dados/pasta-bk/c.7z");
        assert!(validate(&p, &pasta).is_ok(), "prefixo de nome não é dentro");
        p.archive_path = "rel/c.7z".into();
        assert_eq!(validate(&p, &pasta), Err("network.compression.archivePathNotAbsolute"));
        p.archive_path = "".into();
        assert_eq!(validate(&p, &pasta), Err("network.compression.archivePathRequired"));
        assert!(validate(&pol(Mode::PerFile), &abs("/x")).is_ok());
        #[cfg(windows)]
        {
            p.archive_path = r"d:\DADOS\Pasta\c.7z".into();
            assert_eq!(validate(&p, r"D:\dados\pasta"), Err("network.compression.archiveInsideFolder"), "Windows não diferencia maiúsculas");
            p.archive_path = r"\bk\c.7z".into();
            assert_eq!(validate(&p, &pasta), Err("network.compression.archivePathNotAbsolute"), "sem unidade não é absoluto");
        }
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

    /// Alguém grava no arquivo enquanto o 7-Zip trabalha: a versão nova só
    /// existe no original, que era apagado do mesmo jeito.
    #[cfg(unix)]
    #[tokio::test]
    async fn original_alterado_durante_a_compactacao_fica() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let bin = d.path().join("7z");
        std::fs::write(&bin, "#!/bin/sh\nfor last; do :; done\ncat \"$last\" > \"$7\"\necho versao nova >> \"$last\"\n").unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let c = Compressor { seven_zip: Some(bin) };
        for mode in [Mode::PerFile, Mode::Archive] {
            let folder = d.path().join(format!("{mode:?}"));
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join("a.txt"), "dados").unwrap();
            let policy = Policy { archive_path: d.path().join("c.7z").display().to_string(), ..pol(mode) };
            let o = c.compress(&folder, &policy).await;
            assert!(o.ok, "{o:?}");
            assert!(std::fs::read_to_string(folder.join("a.txt")).unwrap().contains("versao nova"), "{mode:?}");
            assert_eq!(c.compress(&folder, &policy).await.updated, 1, "{mode:?}: o ciclo seguinte pega a versão nova");
        }
    }

    /// No Electron o filtro de extensão valia para pasta também (que não tem
    /// extensão): com extensões configuradas nenhuma subpasta era percorrida.
    #[test]
    fn com_extensoes_ainda_percorre_subpastas() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("sub/fundo")).unwrap();
        std::fs::write(d.path().join("sub/fundo/a.log"), b"x").unwrap();
        std::fs::write(d.path().join("b.bin"), b"x").unwrap();
        let p = Policy { extensions: vec![".log".into()], ..pol(Mode::PerFile) }.normalized();
        assert_eq!(walk(d.path(), &p).into_iter().map(|e| e.rel).collect::<Vec<_>>(), vec!["sub/fundo/a.log"]);
    }

    /// Contra o 7-Zip de verdade quando houver um (`KYRIOS_TEST_7Z` ou no
    /// PATH); sem ele o teste não tem o que medir e passa vazio.
    #[tokio::test]
    async fn ciclo_real_com_7zip() {
        let Some(exe) = std::env::var("KYRIOS_TEST_7Z").ok().map(PathBuf::from).or_else(|| crate::backup::compress::find_7z(None)) else { return };
        let c = Compressor { seven_zip: Some(exe) };
        let d = tempfile::tempdir().unwrap();
        let folder = d.path().join("pasta");
        std::fs::create_dir_all(folder.join("sub")).unwrap();
        std::fs::write(folder.join("sub/um.txt"), "conteúdo um".repeat(100)).unwrap();
        std::fs::write(folder.join("dois.txt"), "dois").unwrap();
        std::fs::write(folder.join("-sdel"), "nome que parece opção").unwrap();

        // Por arquivo: .7z ao lado, original some, e o .7z não é recompactado.
        let pf = d.path().join("pf");
        std::fs::create_dir_all(&pf).unwrap();
        std::fs::write(pf.join("a.txt"), "a".repeat(5000)).unwrap();
        let o = c.compress(&pf, &pol(Mode::PerFile)).await;
        assert!(o.ok && o.added == 1, "{o:?}");
        assert!(pf.join("a.txt.7z").exists() && !pf.join("a.txt").exists());
        assert_eq!(c.compress(&pf, &pol(Mode::PerFile)).await.added, 0);

        // Container: caminho relativo dentro dele, original apagado depois.
        let archive = d.path().join("fora/pasta.7z");
        let policy = Policy { archive_path: archive.display().to_string(), ..pol(Mode::Archive) };
        let o = c.compress(&folder, &policy).await;
        assert!(o.ok && o.added == 3, "{o:?}");
        assert!(!folder.join("dois.txt").exists() && archive.exists());
        assert!(c.contains(&archive, "sub/um.txt").await && c.contains(&archive, "-sdel").await);
        // Segunda passada: o que já foi arquivado (e apagado do disco por nós)
        // continua no container. No Electron, aqui tudo era removido com `d`.
        std::fs::write(folder.join("tres.txt"), "três").unwrap();
        let o = c.compress(&folder, &policy).await;
        assert!(o.ok && o.added == 1 && o.updated == 0, "{o:?}");
        assert!(c.contains(&archive, "sub/um.txt").await && c.contains(&archive, "dois.txt").await);
        // Arquivo que volta à origem com conteúdo novo atualiza a entrada.
        std::fs::write(folder.join("dois.txt"), "dois, versão nova").unwrap();
        let o = c.compress(&folder, &policy).await;
        assert_eq!((o.added, o.updated), (0, 1));
        let back = d.path().join("volta");
        let o = c.restore(&back, &policy).await;
        assert!(o.ok && o.added == 4, "{o:?}");
        assert_eq!(std::fs::read_to_string(back.join("tres.txt")).unwrap(), "três");
        assert_eq!(std::fs::read_to_string(back.join("dois.txt")).unwrap(), "dois, versão nova");
        assert!(back.join("sub/um.txt").exists() && back.join("-sdel").exists());

        // Restaurar por cima não desfaz a versão mais nova que está na pasta,
        // e não deixa resto ao lado do container.
        std::fs::write(back.join("dois.txt"), "editado depois").unwrap();
        std::fs::remove_file(back.join("tres.txt")).unwrap();
        let o = c.restore(&back, &policy).await;
        assert_eq!((o.ok, o.added, o.kept), (true, 1, 3), "{o:?}");
        assert_eq!(std::fs::read_to_string(back.join("dois.txt")).unwrap(), "editado depois");
        assert_eq!(std::fs::read_dir(archive.parent().unwrap()).unwrap().count(), 2, "só o container e o manifest");
        // O que voltou tem a data do manifest: não é arquivado de novo.
        std::fs::remove_file(back.join("dois.txt")).unwrap();
        let o = c.compress(&back, &policy).await;
        assert_eq!((o.ok, o.added, o.updated), (true, 0, 0), "{o:?}");
        assert!(back.join("tres.txt").exists());
    }
}
