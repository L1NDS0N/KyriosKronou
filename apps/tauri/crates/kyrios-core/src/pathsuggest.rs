//! Autocompletar e validar caminhos enquanto o usuário digita (porta
//! `pathSuggest.js`).
//!
//! Só LÊ listagens de pasta, nunca segue um caminho que não recebeu, e corta
//! a quantidade: listar `C:\Windows\System32` não pode travar a tela. Quem
//! chama roda isto fora do runtime assíncrono e com tempo limite
//! (`LIST_TIMEOUT_MS`), porque um compartilhamento de rede fora do ar pode
//! segurar o `read_dir` por dezenas de segundos.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const MAX_RESULTS: usize = 40;
/// Entradas examinadas por listagem, casando ou não: uma pasta com 200 mil
/// arquivos não é varrida inteira para achar 40.
pub const MAX_SCANNED: usize = 5000;
pub const LIST_TIMEOUT_MS: u64 = 1500;
const MAX_INPUT: usize = 1024;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PathKind {
    File,
    Directory,
    #[default]
    Any,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PathOptions {
    #[serde(default)]
    pub kind: PathKind,
    /// Só arquivos com estas extensões (`.ps1`); vazio = qualquer.
    #[serde(default)]
    pub extensions: Vec<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Suggestion {
    pub name: String,
    pub full: String,
    pub directory: bool,
    pub hint: Option<String>,
}

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SuggestResult {
    pub base: String,
    pub suggestions: Vec<Suggestion>,
    /// Chave i18n (`path.folderNotFound`, `path.unreadable`).
    pub error: Option<String>,
    /// Havia mais do que o limite: a lista mostra só o começo.
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Validation {
    pub exists: bool,
    pub valid: bool,
    pub directory: bool,
    /// Chave i18n do problema; vazio quando está tudo certo (ou campo vazio).
    pub message_key: String,
    pub resolved: Option<String>,
    pub size: Option<u64>,
}

#[cfg(windows)]
const SEPS: &[char] = &['\\', '/'];
#[cfg(not(windows))]
const SEPS: &[char] = &['/'];

/// Atalhos que vale oferecer com o campo vazio.
fn well_known() -> Vec<(&'static str, String)> {
    let env = |k: &str| std::env::var(k).unwrap_or_default();
    #[cfg(windows)]
    {
        vec![
            ("%ProgramFiles%", env("ProgramFiles")),
            ("%ProgramFiles(x86)%", env("ProgramFiles(x86)")),
            ("%ProgramData%", env("ProgramData")),
            ("%USERPROFILE%", env("USERPROFILE")),
            ("%TEMP%", env("TEMP")),
            ("%windir%", env("windir")),
        ]
    }
    #[cfg(not(windows))]
    {
        vec![("%HOME%", env("HOME")), ("%TMPDIR%", std::env::temp_dir().display().to_string())]
    }
}

/// `%VAR%` → valor; variável inexistente fica como está (o usuário vê o que
/// digitou, não um caminho vazio). No Windows o nome não diferencia caixa.
pub fn expand_env(input: &str) -> String {
    let mut out = String::new();
    let mut rest = input;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        match after.find('%') {
            Some(end) if end > 0 => {
                let name = &after[..end];
                match lookup_env(name) {
                    Some(v) => out.push_str(&v),
                    None => {
                        out.push('%');
                        out.push_str(name);
                        out.push('%');
                    }
                }
                rest = &after[end + 1..];
            }
            _ => {
                out.push('%');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

fn lookup_env(name: &str) -> Option<String> {
    if let Ok(v) = std::env::var(name) {
        return Some(v);
    }
    #[cfg(windows)]
    {
        let lower = name.to_lowercase();
        return std::env::vars().find(|(k, _)| k.to_lowercase() == lower).map(|(_, v)| v);
    }
    #[allow(unreachable_code)]
    None
}

/// Unidades que existem agora (Windows); a raiz no resto.
pub fn roots() -> Vec<String> {
    #[cfg(windows)]
    {
        (b'A'..=b'Z').map(|c| format!("{}:\\", c as char)).filter(|r| Path::new(r).exists()).collect()
    }
    #[cfg(not(windows))]
    {
        vec!["/".into()]
    }
}

fn ext_ok(name: &str, extensions: &[String]) -> bool {
    if extensions.is_empty() {
        return true;
    }
    let lower = name.to_lowercase();
    extensions.iter().any(|e| {
        let e = e.trim().to_lowercase();
        let e = e.trim_start_matches('.');
        !e.is_empty() && lower.ends_with(&format!(".{e}"))
    })
}

fn bad_input(s: &str) -> bool {
    s.len() > MAX_INPUT || s.contains('\0')
}

/// Sugestões para um caminho digitado pela metade.
pub fn suggest(input: &str, opts: &PathOptions) -> SuggestResult {
    if bad_input(input) {
        return SuggestResult::default();
    }
    if input.trim().is_empty() {
        let mut s: Vec<Suggestion> = roots().into_iter().map(|r| Suggestion { name: r.clone(), full: r, directory: true, hint: None }).collect();
        for (alias, target) in well_known() {
            if !target.is_empty() && Path::new(&target).is_dir() {
                let full = with_sep(&target);
                s.push(Suggestion { name: alias.into(), full, directory: true, hint: Some(target) });
            }
        }
        s.truncate(MAX_RESULTS);
        return SuggestResult { suggestions: s, ..Default::default() };
    }
    let expanded = expand_env(input);
    #[cfg(windows)]
    let expanded = expanded.replace('/', "\\");
    let Some(cut) = expanded.rfind(SEPS) else {
        // Palavra solta: casa com as raízes, não com o diretório atual do
        // processo (que não significa nada para o usuário).
        let frag = expanded.to_lowercase();
        let s = roots().into_iter().filter(|r| r.to_lowercase().starts_with(&frag)).map(|r| Suggestion { name: r.clone(), full: r, directory: true, hint: None }).collect();
        return SuggestResult { suggestions: s, ..Default::default() };
    };
    let dir = &expanded[..=cut];
    let frag = expanded[cut + 1..].to_lowercase();
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) => {
            let key = if e.kind() == std::io::ErrorKind::NotFound { "path.folderNotFound" } else { "path.unreadable" };
            return SuggestResult { base: dir.into(), error: Some(key.into()), ..Default::default() };
        }
    };
    let mut matches = vec![];
    let mut truncated = false;
    for (scanned, entry) in entries.enumerate() {
        if scanned >= MAX_SCANNED {
            truncated = true;
            break;
        }
        let Ok(entry) = entry else { continue };
        let name = entry.file_name().to_string_lossy().into_owned();
        if !frag.is_empty() && !name.to_lowercase().starts_with(&frag) {
            continue;
        }
        // file_type não segue link: um link para pasta aparece como arquivo,
        // e escolher um nunca leva a listar o destino dele sem o usuário pedir.
        let directory = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
        if !directory && (opts.kind == PathKind::Directory || !ext_ok(&name, &opts.extensions)) {
            continue;
        }
        if matches.len() >= MAX_RESULTS {
            truncated = true;
            break;
        }
        let full = format!("{dir}{name}");
        matches.push(Suggestion { full: if directory { with_sep(&full) } else { full }, name, directory, hint: None });
    }
    // Pastas primeiro: o usuário em geral ainda está navegando.
    matches.sort_by(|a, b| b.directory.cmp(&a.directory).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    SuggestResult { base: dir.into(), suggestions: matches, error: None, truncated }
}

fn with_sep(p: &str) -> String {
    if p.ends_with(SEPS) {
        p.into()
    } else {
        format!("{p}{}", std::path::MAIN_SEPARATOR)
    }
}

/// O caminho existe e é o que o campo pede?
pub fn validate(input: &str, opts: &PathOptions) -> Validation {
    let full = expand_env(input.trim());
    if full.is_empty() || bad_input(&full) {
        return Validation::default();
    }
    let Ok(meta) = std::fs::metadata(&full) else {
        return Validation { message_key: "path.notFound".into(), ..Default::default() };
    };
    let directory = meta.is_dir();
    let base = Validation { exists: true, directory, ..Default::default() };
    if opts.kind == PathKind::Directory && !directory {
        return Validation { message_key: "path.expectedFolder".into(), ..base };
    }
    if opts.kind == PathKind::File && directory {
        return Validation { message_key: "path.expectedFile".into(), ..base };
    }
    if !directory && !ext_ok(&full, &opts.extensions) {
        return Validation { message_key: "path.badExtension".into(), ..base };
    }
    Validation { valid: true, resolved: Some(PathBuf::from(&full).display().to_string()), size: (!directory).then_some(meta.len()), ..base }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opts(kind: PathKind, ext: &[&str]) -> PathOptions {
        PathOptions { kind, extensions: ext.iter().map(|s| s.to_string()).collect() }
    }

    fn tree() -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir(d.path().join("Scripts")).unwrap();
        std::fs::create_dir(d.path().join("saida")).unwrap();
        std::fs::write(d.path().join("backup.ps1"), "x").unwrap();
        std::fs::write(d.path().join("Backup.txt"), "x").unwrap();
        std::fs::write(d.path().join("sync.bat"), "x").unwrap();
        d
    }

    fn base(d: &tempfile::TempDir) -> String {
        with_sep(&d.path().display().to_string())
    }

    #[test]
    fn lista_pastas_primeiro_e_filtra_por_tipo_e_extensao() {
        let d = tree();
        let r = suggest(&base(&d), &opts(PathKind::File, &[".ps1", "bat"]));
        let names: Vec<_> = r.suggestions.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["saida", "Scripts", "backup.ps1", "sync.bat"]);
        assert!(r.suggestions[0].full.ends_with(std::path::MAIN_SEPARATOR));

        let r = suggest(&format!("{}b", base(&d)), &PathOptions::default());
        let names: Vec<_> = r.suggestions.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["backup.ps1", "Backup.txt"], "prefixo sem diferenciar caixa");

        let r = suggest(&base(&d), &opts(PathKind::Directory, &[]));
        assert!(r.suggestions.iter().all(|s| s.directory));
    }

    #[test]
    fn pasta_inexistente_e_limite_de_resultados() {
        let d = tree();
        let r = suggest(&format!("{}nada{}x", base(&d), std::path::MAIN_SEPARATOR), &PathOptions::default());
        assert_eq!(r.error.as_deref(), Some("path.folderNotFound"));
        let many = tempfile::tempdir().unwrap();
        for i in 0..(MAX_RESULTS + 10) {
            std::fs::write(many.path().join(format!("f{i}.txt")), "").unwrap();
        }
        let r = suggest(&base(&many), &PathOptions::default());
        assert_eq!(r.suggestions.len(), MAX_RESULTS);
        assert!(r.truncated);
    }

    #[test]
    fn campo_vazio_oferece_raizes_e_entrada_absurda_nada() {
        assert!(!suggest("", &PathOptions::default()).suggestions.is_empty());
        assert!(suggest("a\0b", &PathOptions::default()).suggestions.is_empty());
        assert!(suggest(&"x/".repeat(MAX_INPUT), &PathOptions::default()).suggestions.is_empty());
    }

    #[test]
    fn expande_variaveis_e_mantem_as_desconhecidas() {
        std::env::set_var("KYRIOS_TEST_DIR", "/tmp/k");
        assert_eq!(expand_env("%KYRIOS_TEST_DIR%/a"), "/tmp/k/a");
        assert_eq!(expand_env("%NAO_EXISTE_KYRIOS%/a"), "%NAO_EXISTE_KYRIOS%/a");
        assert_eq!(expand_env("100% certo"), "100% certo");
    }

    #[test]
    fn valida_existencia_tipo_e_extensao() {
        let d = tree();
        let p = |n: &str| d.path().join(n).display().to_string();
        assert_eq!(validate("  ", &PathOptions::default()), Validation::default());
        assert_eq!(validate(&p("nada.ps1"), &PathOptions::default()).message_key, "path.notFound");
        assert_eq!(validate(&p("Scripts"), &opts(PathKind::File, &[])).message_key, "path.expectedFile");
        assert_eq!(validate(&p("backup.ps1"), &opts(PathKind::Directory, &[])).message_key, "path.expectedFolder");
        assert_eq!(validate(&p("Backup.txt"), &opts(PathKind::File, &[".ps1"])).message_key, "path.badExtension");
        let ok = validate(&p("backup.ps1"), &opts(PathKind::File, &[".PS1"]));
        assert!(ok.valid && ok.exists && !ok.directory);
        assert_eq!(ok.size, Some(1));
    }
}
