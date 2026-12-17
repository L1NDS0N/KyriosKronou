//! Escopos "tela:ação" — mesmo catálogo fechado do Electron (webPermissions.js).
//!
//! O que não está no catálogo é ignorado na leitura: um item digitado errado
//! não abre nada e não derruba o resto da lista.

use std::collections::BTreeSet;

pub const SCREENS: &[&str] = &["monitor", "tasks", "backups", "sync", "retention", "network", "services", "scripts", "history", "logs", "calendar", "runs", "memory"];
pub const ACTIONS: &[&str] = &["view", "write", "run", "delete"];

/// Expande a lista gravada em escopos concretos.
/// `*` → tudo; `tasks` → as quatro ações; `*:view` → leitura em todas as telas.
pub fn expand<S: AsRef<str>>(list: &[S]) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for raw in list {
        let item = raw.as_ref().trim().to_lowercase();
        let (screen, action) = match item.split_once(':') {
            Some((s, a)) => (s.to_string(), Some(a.to_string())),
            None => (item.clone(), None),
        };
        let screens: Vec<&str> = if screen == "*" { SCREENS.to_vec() } else { SCREENS.iter().copied().filter(|s| *s == screen).collect() };
        let actions: Vec<&str> = match action.as_deref() {
            None | Some("*") => ACTIONS.to_vec(),
            Some(a) => ACTIONS.iter().copied().filter(|x| *x == a).collect(),
        };
        for s in &screens {
            for a in &actions {
                out.insert(format!("{s}:{a}"));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expande_curingas_e_ignora_lixo() {
        assert_eq!(expand(&["*"]).len(), SCREENS.len() * ACTIONS.len());
        let t = expand(&["Tasks"]);
        assert_eq!(t.len(), 4);
        assert!(t.contains("tasks:delete"));
        let v = expand(&["*:view"]);
        assert!(v.contains("logs:view") && !v.contains("logs:write"));
        assert!(expand(&["taks:view", "tasks:explode", ""]).is_empty());
        assert_eq!(expand(&["*:*"]).len(), SCREENS.len() * ACTIONS.len());
    }
}
