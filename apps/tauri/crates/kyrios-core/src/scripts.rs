//! Editor de script: ler e salvar o arquivo de script de uma tarefa.
//!
//! O Electron lia e gravava QUALQUER caminho que a janela mandasse, de
//! qualquer tamanho. Aqui:
//! - ler: só `.ps1`/`.bat`/`.cmd`, arquivo comum (não link), até
//!   `MAX_SCRIPT_BYTES`, UTF-8;
//! - gravar: só dentro da pasta de scripts (`%ProgramData%\KyriosChronos\scripts`),
//!   com o nome montado aqui a partir de letras/dígitos. Editar um script que
//!   mora em outro lugar grava uma cópia na pasta de scripts e a tarefa passa
//!   a apontar para ela: a janela nunca escreve fora dessa pasta.
//!
//! Codificação, medida nos interpretadores do Windows:
//! - `.ps1` vai com BOM UTF-8: o Windows PowerShell 5.1 lê arquivo sem BOM
//!   como ANSI e corrompe acentos (o Electron gravava sem BOM);
//! - `.bat`/`.cmd` vão SEM BOM (o `cmd` trataria o BOM como parte do primeiro
//!   comando) e com CRLF: com LF puro o `cmd` erra `goto`/`call :rótulo`.

use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{Error, Result};

pub const MAX_SCRIPT_BYTES: u64 = 1024 * 1024;
pub const EXTENSIONS: &[&str] = &["ps1", "bat", "cmd"];
const MAX_NAME: usize = 60;
const BOM: &str = "\u{feff}";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ScriptType {
    Ps1,
    Bat,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScriptFile {
    pub path: String,
    pub content: String,
    pub script_type: ScriptType,
}

fn err(code: &str) -> Error {
    Error::Files(code.into())
}

pub fn scripts_dir() -> PathBuf {
    crate::paths::data_dir().join("scripts")
}

/// O arquivo está na pasta de scripts? Pelo caminho resolvido: `..` e link
/// não contam como dentro.
pub fn in_scripts_dir(path: &str) -> bool {
    match (Path::new(path.trim()).canonicalize(), scripts_dir().canonicalize()) {
        (Ok(p), Ok(d)) => p.starts_with(d),
        _ => false,
    }
}

fn extension(path: &Path) -> Option<String> {
    path.extension().map(|e| e.to_string_lossy().to_lowercase()).filter(|e| EXTENSIONS.contains(&e.as_str()))
}

pub fn read(path: &str) -> Result<ScriptFile> {
    let p = Path::new(path.trim());
    if path.contains('\0') || !p.is_absolute() {
        return Err(err("script.badPath"));
    }
    let ext = extension(p).ok_or_else(|| err("script.badExtension"))?;
    let meta = std::fs::symlink_metadata(p).map_err(|_| err("script.notFound"))?;
    if !meta.file_type().is_file() {
        return Err(err("script.notAFile"));
    }
    if meta.len() > MAX_SCRIPT_BYTES {
        return Err(err("script.tooLarge"));
    }
    let bytes = std::fs::read(p)?;
    // Recusar em vez de ler com perdas: salvar depois gravaria os `?` no
    // lugar dos acentos de um .bat em ANSI.
    let text = String::from_utf8(bytes).map_err(|_| err("script.notUtf8"))?;
    let content = text.strip_prefix(BOM).unwrap_or(&text).replace("\r\n", "\n");
    let script_type = if ext == "ps1" { ScriptType::Ps1 } else { ScriptType::Bat };
    Ok(ScriptFile { path: p.display().to_string(), content, script_type })
}

/// Nome de arquivo seguro: o que não for letra, dígito, `-` ou `_` vira `_`.
pub fn safe_name(raw: &str) -> String {
    let s: String = raw.trim().chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).take(MAX_NAME).collect();
    if s.trim_matches('_').is_empty() { "script".into() } else { s }
}

/// Grava `content` em `<dir>/<nome>.<ext>` e devolve o caminho.
pub fn save(dir: &Path, name: &str, script_type: ScriptType, content: &str) -> Result<String> {
    if content.contains('\0') {
        return Err(err("script.badContent"));
    }
    let body = match script_type {
        ScriptType::Ps1 => format!("{BOM}{}", content.replace("\r\n", "\n")),
        ScriptType::Bat => content.replace("\r\n", "\n").replace('\n', "\r\n"),
    };
    if body.len() as u64 > MAX_SCRIPT_BYTES {
        return Err(err("script.tooLarge"));
    }
    std::fs::create_dir_all(dir)?;
    let ext = if script_type == ScriptType::Ps1 { "ps1" } else { "bat" };
    let path = dir.join(format!("{}.{ext}", safe_name(name)));
    // Temporário + renomear: queda no meio não deixa um script pela metade
    // para o agendador rodar.
    let tmp = dir.join(format!(".{}.{}.tmp", safe_name(name), uuid::Uuid::new_v4()));
    let write = || -> std::io::Result<()> {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(body.as_bytes())?;
        f.sync_all()
    };
    if let Err(e) = write().and_then(|_| std::fs::rename(&tmp, &path)) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.into());
    }
    Ok(path.display().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ps1_com_bom_e_bat_com_crlf_sem_bom() {
        let d = tempfile::tempdir().unwrap();
        let p = save(d.path(), "Backup ERP/../x", ScriptType::Ps1, "Write-Host 'olá'\n").unwrap();
        assert_eq!(Path::new(&p), d.path().join("Backup_ERP____x.ps1"), "nome não escapa da pasta");
        let bytes = std::fs::read(&p).unwrap();
        assert!(bytes.starts_with(&[0xEF, 0xBB, 0xBF]));
        let back = read(&p).unwrap();
        assert_eq!((back.content.as_str(), back.script_type), ("Write-Host 'olá'\n", ScriptType::Ps1));

        let b = save(d.path(), "lim", ScriptType::Bat, "@echo off\ngoto fim\n:fim\r\n").unwrap();
        assert_eq!(std::fs::read(&b).unwrap(), b"@echo off\r\ngoto fim\r\n:fim\r\n");
        assert_eq!(read(&b).unwrap().content, "@echo off\ngoto fim\n:fim\n");
    }

    #[test]
    fn leitura_recusa_o_que_nao_e_script() {
        let d = tempfile::tempdir().unwrap();
        let w = |n: &str, b: &[u8]| {
            std::fs::write(d.path().join(n), b).unwrap();
            d.path().join(n).display().to_string()
        };
        let code = |r: Result<ScriptFile>| match r {
            Err(Error::Files(c)) => c,
            other => panic!("{other:?}"),
        };
        assert_eq!(code(read(&w("a.exe", b"MZ"))), "script.badExtension");
        assert_eq!(code(read(&w("ansi.bat", &[b'a', 0xE9]))), "script.notUtf8");
        assert_eq!(code(read(&d.path().join("x.ps1").display().to_string())), "script.notFound");
        assert_eq!(code(read("rel.ps1")), "script.badPath");
        let big = vec![b'a'; MAX_SCRIPT_BYTES as usize + 1];
        assert_eq!(code(read(&w("big.ps1", &big))), "script.tooLarge");
        std::fs::create_dir(d.path().join("pasta.ps1")).unwrap();
        assert_eq!(code(read(&d.path().join("pasta.ps1").display().to_string())), "script.notAFile");
    }

    #[test]
    fn gravacao_recusa_conteudo_grande_ou_binario() {
        let d = tempfile::tempdir().unwrap();
        assert!(save(d.path(), "x", ScriptType::Ps1, &"a".repeat(MAX_SCRIPT_BYTES as usize)).is_err());
        assert!(save(d.path(), "x", ScriptType::Bat, "a\0b").is_err());
        assert_eq!(safe_name("  "), "script");
        assert_eq!(safe_name("..."), "script");
        assert_eq!(std::fs::read_dir(d.path()).unwrap().count(), 0, "nada pela metade");
    }
}
