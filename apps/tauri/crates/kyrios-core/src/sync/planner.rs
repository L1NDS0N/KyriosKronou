//! O que copiar, e por quê. Porta `sync/filePlanner.js`.
//!
//! O plano é calculado antes, sobre as duas listagens, e o destino só executa
//! (copia/apaga) sem decidir nada sozinho.
//!
//! Diferença deliberada: no Electron o planejador lia o destino pelo sistema
//! de arquivos local, então para FTP/SFTP o modo incremental copiava TUDO a
//! cada execução e o espelho nunca apagava. Aqui a listagem do destino vem do
//! próprio destino (`dest::Session::list`), seja qual for o tipo.

use std::collections::{HashMap, HashSet};

use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::retention::fs::Scan;
use crate::retention::plan::FileEntry;

/// Rede e FAT perdem fração de segundo; tamanho igual e diferença menor que
/// isto contam como "inalterado".
pub const MTIME_TOLERANCE_MS: i64 = 1000;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    #[default]
    Incremental,
    Full,
}

/// Padrão de exclusão escrito pela pessoa, sobre caminhos relativos com `/`:
///
/// - `*.log` — qualquer .log, em qualquer nível;
/// - `node_modules` — arquivo OU pasta com esse nome, em qualquer nível;
/// - `build/*.tmp` — com barra: ancorado na raiz da origem.
pub fn compile_exclude(pattern: &str) -> Option<Regex> {
    let p = pattern.trim().trim_matches('/');
    if p.is_empty() {
        return None;
    }
    let escaped = regex::escape(p).replace(r"\*", "[^/]*");
    let re = if p.contains('/') {
        format!("^{escaped}$")
    } else if !p.contains('*') {
        format!("(?:^|/){escaped}(?:/|$)")
    } else {
        format!("(?:^|/){escaped}$")
    };
    // Windows não diferencia maiúsculas em nome de arquivo.
    Regex::new(&format!("(?i){re}")).ok()
}

pub fn compile_excludes(list: &[String]) -> Vec<Regex> {
    list.iter().filter_map(|p| compile_exclude(p)).collect()
}

pub fn is_excluded(rel: &str, res: &[Regex]) -> bool {
    res.iter().any(|r| r.is_match(rel))
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CopyItem {
    pub rel: String,
    /// new, changed, full
    pub reason: &'static str,
    pub size: u64,
    pub mtime_ms: i64,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncPlan {
    pub copy: Vec<CopyItem>,
    /// Arquivos do destino que sumiram da origem (só com espelho).
    pub delete: Vec<FileEntry>,
    pub skipped: usize,
    pub total_source: usize,
    pub total_bytes: u64,
    pub copy_bytes: u64,
    /// Existem na origem, mas não puderam ser lidos: nem copiados, nem
    /// espelhados como se tivessem sumido.
    pub unreadable: Vec<String>,
}

/// `source` e `dest` já listados. Excluídos são invisíveis dos dois lados:
/// um arquivo ignorado na origem não pode ser punido com exclusão no destino.
pub fn plan(source: impl Into<Scan>, dest: Vec<FileEntry>, mode: Mode, mirror: bool, excludes: &[Regex]) -> SyncPlan {
    let Scan { files, unreadable } = source.into();
    let unreadable: Vec<String> = unreadable.into_iter().filter(|u| !is_excluded(u, excludes)).collect();
    let source: Vec<FileEntry> = files.into_iter().filter(|f| !is_excluded(&f.rel, excludes)).collect();
    // No Windows `A.zip` e `a.zip` são o mesmo arquivo no destino.
    let key = |r: &str| if cfg!(windows) { r.to_lowercase() } else { r.to_string() };
    let dest_map: HashMap<String, &FileEntry> = dest.iter().map(|f| (key(&f.rel), f)).collect();
    let mut out = SyncPlan { total_source: source.len(), ..Default::default() };
    for f in &source {
        out.total_bytes += f.size;
        let reason = match (mode, dest_map.get(&key(&f.rel))) {
            (Mode::Full, _) => Some("full"),
            (_, None) => Some("new"),
            (_, Some(d)) if d.size != f.size || f.mtime_ms - d.mtime_ms > MTIME_TOLERANCE_MS => Some("changed"),
            _ => None,
        };
        match reason {
            Some(reason) => {
                out.copy_bytes += f.size;
                out.copy.push(CopyItem { rel: f.rel.clone(), reason, size: f.size, mtime_ms: f.mtime_ms });
            }
            None => out.skipped += 1,
        }
    }
    if mirror {
        let src: HashSet<String> = source.iter().map(|f| key(&f.rel)).collect();
        // Sem permissão numa subpasta não quer dizer que ela foi apagada: o
        // espelho destruiria no destino a única outra cópia.
        let unknown: Vec<String> = unreadable.iter().map(|u| key(u)).collect();
        let is_unknown = |k: &str| unknown.iter().any(|u| k == u || k.strip_prefix(u.as_str()).is_some_and(|r| r.starts_with('/')));
        out.delete = dest
            .into_iter()
            .filter(|d| {
                let k = key(&d.rel);
                !src.contains(&k) && !is_unknown(&k) && !is_excluded(&d.rel, excludes)
            })
            .collect();
    }
    out.unreadable = unreadable;
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(rel: &str, size: u64, mtime_ms: i64) -> FileEntry {
        FileEntry { rel: rel.into(), size, mtime_ms }
    }
    fn rels(p: &SyncPlan) -> Vec<&str> {
        p.copy.iter().map(|c| c.rel.as_str()).collect()
    }

    #[test]
    fn excluir_segue_as_tres_formas() {
        let r = compile_excludes(&["*.log".into(), "node_modules".into(), "build/*.tmp".into(), "  ".into()]);
        assert_eq!(r.len(), 3);
        for yes in ["a.log", "x/y/a.LOG", "node_modules/a/b.js", "p/node_modules", "build/x.tmp"] {
            assert!(is_excluded(yes, &r), "{yes}");
        }
        for no in ["a.log.zip", "deep/build/x.tmp", "node_modules2/a", "build/sub/x.tmp"] {
            assert!(!is_excluded(no, &r), "{no}");
        }
        // Caracteres de regex no padrão são literais.
        assert!(is_excluded("a+b(1).txt", &compile_excludes(&["a+b(1).txt".into()])));
    }

    #[test]
    fn incremental_copia_novo_e_alterado_e_tolera_um_segundo() {
        let src = vec![f("novo.txt", 1, 10_000), f("igual.txt", 5, 10_000), f("arred.txt", 5, 10_900), f("maior.txt", 9, 10_000), f("recente.txt", 5, 20_000)];
        let dst = vec![f("igual.txt", 5, 10_000), f("arred.txt", 5, 10_000), f("maior.txt", 5, 10_000), f("recente.txt", 5, 10_000), f("sobra.txt", 1, 0)];
        let p = plan(src, dst, Mode::Incremental, false, &[]);
        assert_eq!(rels(&p), vec!["novo.txt", "maior.txt", "recente.txt"]);
        assert_eq!((p.skipped, p.total_source, p.delete.len()), (2, 5, 0));
        assert_eq!(p.copy[0].reason, "new");
        assert_eq!(p.copy[1].reason, "changed");
    }

    #[test]
    fn espelho_nao_apaga_o_que_a_origem_nao_deixou_ler() {
        let src = Scan { files: vec![f("a.txt", 1, 0)], unreadable: vec!["fechada".into(), "preso.db".into(), "node_modules/x".into()] };
        let dst = vec![f("a.txt", 1, 0), f("fechada/1.txt", 1, 0), f("fechada2/2.txt", 1, 0), f("preso.db", 1, 0), f("velho.txt", 1, 0)];
        let p = plan(src, dst, Mode::Incremental, true, &compile_excludes(&["node_modules".into()]));
        assert_eq!(p.delete.iter().map(|d| d.rel.as_str()).collect::<Vec<_>>(), vec!["fechada2/2.txt", "velho.txt"]);
        assert_eq!(p.unreadable, vec!["fechada", "preso.db"], "o excluído não vira aviso");
    }

    #[test]
    fn completo_copia_tudo_e_espelho_respeita_exclusoes() {
        let src = vec![f("a.txt", 1, 0), f("x.log", 1, 0)];
        let dst = vec![f("a.txt", 1, 0), f("velho.txt", 3, 0), f("y.log", 1, 0)];
        let p = plan(src, dst, Mode::Full, true, &compile_excludes(&["*.log".into()]));
        assert_eq!(rels(&p), vec!["a.txt"]);
        assert_eq!(p.delete.iter().map(|d| d.rel.as_str()).collect::<Vec<_>>(), vec!["velho.txt"], "y.log está excluído: não é apagado");
    }
}
