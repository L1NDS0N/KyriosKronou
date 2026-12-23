//! Varredura e exclusão em disco.

use std::path::{Component, Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};

use super::plan::{FileEntry, Plan};

/// Resultado da varredura. `unreadable` são os caminhos relativos (pasta ou
/// arquivo) que existem mas não puderam ser lidos: quem decide exclusão a
/// partir de uma AUSÊNCIA (espelho) precisa saber que ali não se sabe.
#[derive(Debug, Default)]
pub struct Scan {
    pub files: Vec<FileEntry>,
    pub unreadable: Vec<String>,
}

impl From<Vec<FileEntry>> for Scan {
    fn from(files: Vec<FileEntry>) -> Self {
        Scan { files, unreadable: vec![] }
    }
}

/// Só os arquivos. Serve à retenção, que apaga apenas o que enxerga.
pub fn scan(root: &Path) -> std::io::Result<Vec<FileEntry>> {
    scan_all(root).map(|s| s.files)
}

/// Lista os arquivos da pasta, recursivo. Link simbólico e junction são
/// pulados: no Windows o `symlink_metadata` da std trata junction como link
/// (reparse point "name surrogate"), e seguir um apontando para fora levaria
/// a retenção a apagar o que não é dela.
pub fn scan_all(root: &Path) -> std::io::Result<Scan> {
    let rel_of = |p: &Path| p.strip_prefix(root).map(|r| r.to_string_lossy().replace('\\', "/")).unwrap_or_default();
    // Sumiu entre listar e ler: não existe mais, e isso é resposta certa.
    let gone = |e: &std::io::Error| e.kind() == std::io::ErrorKind::NotFound;
    let mut out = Scan::default();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let entries = match std::fs::read_dir(&dir) {
            Ok(e) => e,
            Err(_) if dir == root => return Err(std::io::Error::other(format!("{}: unreadable", root.display()))),
            // Subpasta sem permissão: segue com o resto, como o Electron.
            Err(e) => {
                if !gone(&e) {
                    out.unreadable.push(rel_of(&dir));
                }
                continue;
            }
        };
        for e in entries {
            let Ok(e) = e else {
                // A listagem parou no meio (rede, disco): na raiz não sobra
                // nada confiável; numa subpasta, ela inteira é desconhecida.
                if dir == root {
                    return Err(std::io::Error::other(format!("{}: unreadable", root.display())));
                }
                out.unreadable.push(rel_of(&dir));
                break;
            };
            let md = match std::fs::symlink_metadata(e.path()) {
                Ok(m) => m,
                Err(err) => {
                    if !gone(&err) {
                        out.unreadable.push(rel_of(&e.path()));
                    }
                    continue;
                }
            };
            let ft = md.file_type();
            if ft.is_symlink() {
                continue;
            }
            if ft.is_dir() {
                stack.push(e.path());
            } else if ft.is_file() {
                let mtime_ms = md.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis() as i64);
                out.files.push(FileEntry { rel: rel_of(&e.path()), size: md.len(), mtime_ms });
            }
        }
    }
    out.files.sort_by(|a, b| a.rel.cmp(&b.rel));
    out.unreadable.sort();
    Ok(out)
}

/// Pasta aceitável para uma política: absoluta, existente, diretório e
/// **não** a raiz de um disco. Uma política em `C:\` com o filtro de formatos
/// esvaziado é um desastre a um clique; nenhum caso real precisa disso.
pub fn validate_folder(raw: &str) -> Result<PathBuf, &'static str> {
    let p = PathBuf::from(raw.trim());
    if raw.trim().is_empty() || !p.is_absolute() {
        return Err("retention.folderNotAbsolute");
    }
    // Léxico: `C:\dados\..` também é a raiz.
    let l = crate::syncthing::model::lexical(&p);
    if l.parent().is_none() || l.components().filter(|c| matches!(c, Component::Normal(_))).count() == 0 {
        return Err("retention.folderIsRoot");
    }
    match std::fs::metadata(&p) {
        Ok(m) if m.is_dir() => Ok(p),
        Ok(_) => Err("retention.folderNotDir"),
        Err(_) => Err("retention.folderMissing"),
    }
}

/// Caminho relativo do plano → absoluto, só se ficar DENTRO da pasta.
fn inside(root: &Path, rel: &str) -> Option<PathBuf> {
    let r = Path::new(rel);
    if rel.is_empty() || !r.components().all(|c| matches!(c, Component::Normal(_))) {
        return None;
    }
    Some(root.join(r))
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Failure {
    pub rel: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Removed {
    pub rel: String,
    pub size: u64,
    pub reason: String,
    pub detail: String,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Applied {
    pub deleted: usize,
    pub freed: u64,
    pub planned: usize,
    pub failed: Vec<Failure>,
    /// Trilha do que foi apagado (o Electron auditava arquivo a arquivo).
    /// Limitada para uma pasta enorme não inchar o histórico.
    pub removed: Vec<Removed>,
    pub removed_truncated: bool,
}

pub const REMOVED_KEEP: usize = 2000;

/// Apaga o que o plano condenou. Antes de cada exclusão confere de novo que
/// o caminho é um arquivo comum (não link) dentro da pasta: entre a prévia
/// e a execução alguém pode ter trocado o arquivo por um link.
pub fn apply(root: &Path, plan: &Plan) -> Applied {
    let mut a = Applied { planned: plan.delete.len(), ..Default::default() };
    for v in &plan.delete {
        let Some(full) = inside(root, &v.rel) else {
            a.failed.push(Failure { rel: v.rel.clone(), message: "retention.pathOutside".into() });
            continue;
        };
        match std::fs::symlink_metadata(&full) {
            Ok(m) if m.file_type().is_file() => {}
            Ok(_) => {
                a.failed.push(Failure { rel: v.rel.clone(), message: "retention.notAFile".into() });
                continue;
            }
            // Já não existe: o objetivo foi atingido.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => {
                a.failed.push(Failure { rel: v.rel.clone(), message: e.to_string() });
                continue;
            }
        }
        if let Err(e) = std::fs::remove_file(&full) {
            a.failed.push(Failure { rel: v.rel.clone(), message: e.to_string() });
            continue;
        }
        a.deleted += 1;
        a.freed += v.size;
        tracing::info!(target: "audit", folder = %root.display(), rel = %v.rel, size = v.size, reason = %v.reason, "retenção apagou");
        if a.removed.len() < REMOVED_KEEP {
            a.removed.push(Removed { rel: v.rel.clone(), size: v.size, reason: v.reason.clone(), detail: v.detail.clone() });
        } else {
            a.removed_truncated = true;
        }
        // Snapshot em pasta datada não deixa esqueleto: sobe removendo
        // pastas vazias até a raiz (exclusive). `remove_dir` falha se houver
        // algo dentro, que é o caso normal.
        let mut dir = full.parent().map(Path::to_path_buf);
        while let Some(d) = dir {
            if d == root || !d.starts_with(root) || std::fs::remove_dir(&d).is_err() {
                break;
            }
            dir = d.parent().map(Path::to_path_buf);
        }
    }
    a
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::retention::plan::plan_deletion;
    use crate::retention::policy::{compile, DateSource, Policy};

    fn touch(p: &Path) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, b"x").unwrap();
    }

    #[test]
    fn previa_igual_a_execucao_e_poda_pastas_vazias() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        for day in ["2026-01-01", "2026-01-02", "2026-09-10"] {
            touch(&root.join(day).join("db.zip"));
        }
        touch(&root.join("backup-20250101.zip"));
        touch(&root.join("leia-me.txt"));
        let c = compile(&Policy { enabled: true, date_source: DateSource::Names, by_age: true, keep_days: 30, min_keep: 0, ..Default::default() }).unwrap();
        let now = 1_789_473_600_000;
        let plan = plan_deletion(scan(root).unwrap(), &c, now);
        assert_eq!(plan.delete.len(), 3);
        let a = apply(root, &plan);
        assert_eq!((a.deleted, a.failed.len()), (3, 0));
        let mut left: Vec<_> = std::fs::read_dir(root).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        left.sort();
        assert_eq!(left, vec!["2026-09-10", "leia-me.txt"], "pastas datadas vazias somem; .txt fora do filtro fica");
    }

    #[test]
    fn nunca_apaga_fora_da_pasta() {
        let d = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        touch(&outside.path().join("alvo.zip"));
        let plan = Plan {
            delete: ["../x/alvo.zip", "/etc/passwd", ""].iter().map(|r| crate::retention::plan::Verdict { rel: r.to_string(), folder: String::new(), reason: "age".into(), detail: String::new(), date: None, size: 1 }).collect(),
            kept: vec![], folders: vec![], rules: vec![], min_keep: 0, date_source: DateSource::Names, extensions: vec![], total_files: 0, total_snapshots: 0, delete_bytes: 0,
        };
        let a = apply(d.path(), &plan);
        assert_eq!(a.deleted, 0);
        assert!(a.failed.iter().all(|f| f.message == "retention.pathOutside"));
        assert!(outside.path().join("alvo.zip").exists());
    }

    #[cfg(unix)]
    #[test]
    fn nao_segue_link_simbolico() {
        let d = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        touch(&outside.path().join("backup-20200101.zip"));
        std::os::unix::fs::symlink(outside.path(), d.path().join("fora")).unwrap();
        std::os::unix::fs::symlink(outside.path().join("backup-20200101.zip"), d.path().join("backup-20200102.zip")).unwrap();
        assert!(scan(d.path()).unwrap().is_empty(), "nem a pasta-link nem o arquivo-link entram");
    }

    #[test]
    fn pasta_da_politica() {
        assert_eq!(validate_folder("relativa/x").unwrap_err(), "retention.folderNotAbsolute");
        let abs = crate::testutil::abs;
        assert_eq!(validate_folder(&abs("/")).unwrap_err(), "retention.folderIsRoot");
        assert_eq!(validate_folder(&abs("/tmp/..")).unwrap_err(), "retention.folderIsRoot", "`..` que volta à raiz");
        #[cfg(windows)]
        {
            assert_eq!(validate_folder(r"C:").unwrap_err(), "retention.folderNotAbsolute", "relativo à pasta atual da unidade");
            assert_eq!(validate_folder(r"\dados").unwrap_err(), "retention.folderNotAbsolute", "sem unidade");
            assert_eq!(validate_folder(r"\\srv\share\").unwrap_err(), "retention.folderIsRoot");
            assert_eq!(validate_folder(r"\\srv\share\x\..").unwrap_err(), "retention.folderIsRoot");
        }
        assert_eq!(validate_folder(&abs("/nao/existe/kyrios")).unwrap_err(), "retention.folderMissing");
        let d = tempfile::tempdir().unwrap();
        assert!(validate_folder(&d.path().display().to_string()).is_ok());
    }
}
