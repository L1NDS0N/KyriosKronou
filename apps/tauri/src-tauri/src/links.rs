//! Política de links (porta `linkPolicy.js`).
//!
//! A janela tem acesso aos comandos do app. Uma página de fora carregada
//! DENTRO dela — um link na descrição de uma tarefa, um redirecionamento —
//! seria uma página de terceiros com a mesma janela que muda configuração e
//! roda tarefas (o Tauri só entrega IPC à origem do app, mas a página ainda
//! se passaria pelo app). Então:
//!
//! - navegação da janela só para a própria origem do app (`on_navigation`);
//! - todo o resto vai para o navegador do sistema, e só se o esquema for
//!   `http`/`https` com host ou `mailto`. `file:`, caminho de executável
//!   ("C:\Windows\System32\calc.exe") e afins nunca chegam ao `ShellExecute`;
//! - janela nova (`target="_blank"`, `window.open`) o WebView2/WebKit do
//!   Tauri já recusa sem handler (medido no wry 0.58: `SetHandled(true)`);
//!   a interface intercepta o clique e chama `open_external`.
//!
//! O plugin `opener` é usado só pelas funções Rust; nenhuma permissão dele
//! (nem de `dialog`, `shell` ou `fs`) é dada à janela em `capabilities/`.

use tauri::plugin::{Builder, TauriPlugin};
use tauri::{Runtime, Url};

/// Por que um link foi recusado; a UI traduz (`link.*`).
pub fn classify(raw: &str) -> Result<Url, &'static str> {
    let s = raw.trim();
    if s.is_empty() {
        return Err("link.empty");
    }
    // "C:\x.exe" tem um "esquema" de uma letra para o parser de URL.
    let b = s.as_bytes();
    if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b.len() == 2 || matches!(b[2], b'\\' | b'/')) {
        return Err("link.localPath");
    }
    // "//evil.com" é relativo para o parser e absoluto para o navegador.
    let scheme_end = s.find(':').ok_or("link.noScheme")?;
    if scheme_end == 0 || !s[..scheme_end].chars().all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c)) {
        return Err("link.noScheme");
    }
    let url = Url::parse(s).map_err(|_| "link.unparseable")?;
    match url.scheme() {
        "http" | "https" if url.host_str().is_some_and(|h| !h.is_empty()) => Ok(url),
        "http" | "https" => Err("link.noHost"),
        "mailto" => Ok(url),
        _ => Err("link.schemeNotAllowed"),
    }
}

/// A própria origem do app: `tauri://localhost` (Linux/macOS),
/// `http(s)://tauri.localhost` (Windows) e, só em desenvolvimento, o Vite.
pub fn is_internal(url: &Url) -> bool {
    match (url.scheme(), url.host_str()) {
        ("tauri", Some("localhost")) => true,
        ("http" | "https", Some("tauri.localhost")) => url.port().is_none(),
        // Página vazia não tem conteúdo nem origem de terceiros; recusar
        // poderia travar a criação do WebView em alguma plataforma.
        ("about", _) => url.as_str() == "about:blank",
        ("http", Some("localhost")) if cfg!(debug_assertions) => url.port() == Some(1420),
        _ => false,
    }
}

/// Abre no sistema o que passar na política.
pub fn open_external(raw: &str) -> Result<(), &'static str> {
    let url = classify(raw)?;
    tauri_plugin_opener::open_url(url.as_str(), None::<&str>).map_err(|e| {
        tracing::warn!("não abriu {url}: {e}");
        "link.openFailed"
    })
}

/// Plugin só com o gancho de navegação: vale para toda janela do app.
pub fn plugin<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("link-policy")
        .on_navigation(|_webview, url| {
            if is_internal(url) {
                return true;
            }
            if let Err(reason) = open_external(url.as_str()) {
                tracing::warn!(url = %url, reason, "navegação recusada");
            }
            false
        })
        .build()
}

#[tauri::command]
pub fn open_external_link(url: String) -> kyrios_core::Result<()> {
    open_external(&url).map_err(|c| kyrios_core::Error::Files(c.into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn so_web_com_host_e_mailto_saem_para_o_sistema() {
        assert!(classify("https://github.com/L1NDS0N/KyriosKronou").is_ok());
        assert!(classify(" http://example.com/x?y=1 ").is_ok());
        assert!(classify("mailto:a@b.c").is_ok());
        for (bad, why) in [
            ("", "link.empty"),
            (r"C:\Windows\System32\calc.exe", "link.localPath"),
            ("c:/x.exe", "link.localPath"),
            ("//evil.com", "link.noScheme"),
            ("evil.com", "link.noScheme"),
            ("file:///C:/Windows/System32/calc.exe", "link.schemeNotAllowed"),
            ("javascript:alert(1)", "link.schemeNotAllowed"),
            ("data:text/html,<b>x</b>", "link.schemeNotAllowed"),
            ("ms-settings:", "link.schemeNotAllowed"),
            ("tel:123", "link.schemeNotAllowed"),
            ("http://", "link.unparseable"),
        ] {
            assert_eq!(classify(bad).err(), Some(why), "{bad}");
        }
    }

    #[test]
    fn navegacao_interna_so_na_origem_do_app() {
        let u = |s: &str| Url::parse(s).unwrap();
        assert!(is_internal(&u("tauri://localhost/index.html")));
        assert!(is_internal(&u("http://tauri.localhost/")));
        assert!(is_internal(&u("https://tauri.localhost/#/tasks")));
        assert!(!is_internal(&u("https://tauri.localhost.evil.com/")));
        assert!(!is_internal(&u("http://tauri.localhost:8080/")));
        assert!(!is_internal(&u("https://github.com/")));
        assert!(!is_internal(&u("file:///C:/app/index.html")));
        assert!(!is_internal(&u("http://localhost:7600/")), "o painel web é outra origem");
        assert_eq!(is_internal(&u("http://localhost:1420/")), cfg!(debug_assertions));
    }

    /// A janela não recebe permissão de abrir, ler arquivo ou rodar programa
    /// por conta própria: tudo passa pelos comandos que validam.
    #[test]
    fn capabilities_nao_dao_poderes_de_plugin_a_janela() {
        let caps: serde_json::Value = serde_json::from_str(include_str!("../capabilities/default.json")).unwrap();
        for p in caps["permissions"].as_array().unwrap() {
            let id = p.as_str().or_else(|| p["identifier"].as_str()).unwrap();
            for prefix in ["opener:", "dialog:", "shell:", "fs:", "http:"] {
                assert!(!id.starts_with(prefix), "{id}");
            }
        }
    }

    #[test]
    fn csp_fecha_objetos_molduras_e_base() {
        let conf: serde_json::Value = serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        let csp = conf["app"]["security"]["csp"].as_str().unwrap();
        for d in ["default-src 'self'", "object-src 'none'", "frame-src 'none'", "base-uri 'self'", "form-action 'none'"] {
            assert!(csp.contains(d), "{d}");
        }
        assert!(!csp.contains("unsafe-eval"));
        assert!(!csp.contains("script-src *"));
    }
}
