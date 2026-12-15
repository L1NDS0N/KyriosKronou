//! Abrir o arquivo que o histórico diz que existe (porta `backupArtifacts.js`).
//!
//! A tela nunca decide ONDE abrir: o que chega da janela é entrada não
//! confiável, e o histórico é um banco que qualquer um com escrita em
//! `%ProgramData%` pode editar. A tela manda o id do perfil e o NOME do
//! arquivo; o caminho é refeito aqui a partir da pasta do próprio perfil e só
//! então vai para o Explorer.
//!
//! Recusas saem como chave i18n (`artifact.*`): o núcleo não sabe o idioma.

use std::path::{Component, Path, PathBuf};

use super::BackupProfile;

#[derive(Debug, Clone, serde::Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Artifact {
    pub file_path: PathBuf,
    pub file_name: String,
    pub folder: PathBuf,
    pub size: u64,
}

/// Um nome é UM segmento, nunca caminho. Recusar separadores aqui faz da
/// conferência de contenção abaixo a segunda linha de defesa, não a única.
pub fn validate_name(raw: &str) -> Result<String, &'static str> {
    let name = raw.trim();
    if name.is_empty() {
        return Err("artifact.nameMissing");
    }
    // NUL trunca o nome dentro da API Win32: "app.sql\0.dll".
    if name.contains('\0') || name == "." || name == ".." || name.contains(['\\', '/']) {
        return Err("artifact.invalidName");
    }
    // "C:app.sql" (relativo à unidade) e fluxos alternativos "app.sql:x" do NTFS.
    if name.contains(':') {
        return Err("artifact.invalidName");
    }
    let mut comps = Path::new(name).components();
    if !matches!((comps.next(), comps.next()), (Some(Component::Normal(_)), None)) {
        return Err("artifact.invalidName");
    }
    // O Windows ignora ponto e espaço no fim: "app.sql " abriria "app.sql".
    if name.ends_with(['.', ' ']) {
        return Err("artifact.invalidName");
    }
    Ok(name.to_string())
}

/// `candidate` está estritamente dentro de `root`? Por componentes, não por
/// prefixo de texto (`C:\backups-old` não é filho de `C:\backups`), e sem
/// diferenciar caixa no Windows: GUI e serviço gravam o histórico e o Windows
/// não liga para a caixa do nome da pasta.
pub fn is_inside(root: &Path, candidate: &Path) -> bool {
    let norm = |p: &Path| -> Vec<String> {
        p.components()
            .filter(|c| !matches!(c, Component::CurDir))
            .map(|c| {
                let s = c.as_os_str().to_string_lossy().into_owned();
                if cfg!(windows) { s.to_lowercase() } else { s }
            })
            .collect()
    };
    if root.components().any(|c| c == Component::ParentDir) || candidate.components().any(|c| c == Component::ParentDir) {
        return false;
    }
    let (r, c) = (norm(root), norm(candidate));
    c.len() > r.len() && c[..r.len()] == r[..]
}

/// Pasta do perfil: absoluta e existente.
pub fn resolve_folder(profile: &BackupProfile) -> Result<PathBuf, &'static str> {
    let raw = profile.backup_path.trim();
    // Relativa resolveria contra o diretório atual do processo — o do
    // serviço inclusive.
    if raw.is_empty() || raw.contains('\0') || !Path::new(raw).is_absolute() {
        return Err("artifact.folderMissing");
    }
    let folder = PathBuf::from(raw);
    match std::fs::metadata(&folder) {
        Ok(m) if m.is_dir() => Ok(folder),
        Ok(_) => Err("artifact.notAFolder"),
        Err(_) => Err("artifact.folderNotFound"),
    }
}

/// O arquivo de um resultado do histórico.
pub fn find_artifact(profile: &BackupProfile, name: &str) -> Result<Artifact, &'static str> {
    let folder = resolve_folder(profile)?;
    let file_name = validate_name(name)?;
    let file_path = folder.join(&file_name);
    if !is_inside(&folder, &file_path) {
        return Err("artifact.outsideFolder");
    }
    // symlink_metadata: um link (ou junção) com nome de backup não leva o
    // Explorer a outro lugar.
    let meta = std::fs::symlink_metadata(&file_path).map_err(|_| "artifact.notFound")?;
    if !meta.file_type().is_file() {
        return Err("artifact.notAFile");
    }
    Ok(Artifact { file_path, file_name, folder, size: meta.len() })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Perfil válido pelo repositório, com a pasta trocada depois (o
    /// repositório recusaria as pastas ruins que o teste quer provar).
    fn profile(path: &str) -> BackupProfile {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let db = crate::db::Db::open(&crate::db::DbConfig::Memory).await.unwrap();
            let input: super::super::BackupProfileInput = serde_json::from_value(serde_json::json!({
                "name": "ERP", "engine": "mysql", "host": "h", "user": "u", "databases": ["erp"],
                "backupPath": std::env::temp_dir().display().to_string(), "cronExpression": "0 3 * * *"
            }))
            .unwrap();
            let mut p = super::super::repo::BackupRepo(db.conn()).create(input).await.unwrap();
            p.backup_path = path.into();
            p
        })
    }

    #[test]
    fn nome_e_um_segmento_so() {
        assert_eq!(validate_name(" erp.sql "), Ok("erp.sql".into()));
        for bad in ["", "..", ".", "../x.sql", "a/b.sql", r"a\b.sql", "C:x.sql", "x.sql:fluxo", "x.sql\0.dll", "x.sql.", "x.sql .", " . "] {
            assert!(validate_name(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn contencao_por_componente() {
        let root = Path::new("/bk");
        assert!(is_inside(root, Path::new("/bk/a.sql")));
        assert!(!is_inside(root, Path::new("/bk")));
        assert!(!is_inside(root, Path::new("/bk-old/a.sql")));
        assert!(!is_inside(root, Path::new("/bk/../etc/passwd")));
    }

    #[test]
    fn caminho_refeito_da_pasta_do_perfil() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("erp.sql"), b"dump").unwrap();
        std::fs::create_dir(d.path().join("sub")).unwrap();
        let p = profile(&d.path().display().to_string());
        let a = find_artifact(&p, "erp.sql").unwrap();
        assert_eq!(a.file_path, d.path().join("erp.sql"));
        assert_eq!(a.size, 4);
        assert_eq!(find_artifact(&p, "sub"), Err("artifact.notAFile"));
        assert_eq!(find_artifact(&p, "nada.sql"), Err("artifact.notFound"));
        assert_eq!(find_artifact(&p, "../erp.sql"), Err("artifact.invalidName"));
        assert_eq!(find_artifact(&profile("relativa"), "erp.sql"), Err("artifact.folderMissing"));
        assert_eq!(find_artifact(&profile(&d.path().join("x").display().to_string()), "erp.sql"), Err("artifact.folderNotFound"));
    }

    #[cfg(unix)]
    #[test]
    fn link_com_nome_de_backup_e_recusado() {
        let d = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink("/etc/hostname", d.path().join("erp.sql")).unwrap();
        assert_eq!(find_artifact(&profile(&d.path().display().to_string()), "erp.sql"), Err("artifact.notAFile"));
    }
}
