//! Frontend web estático (saída do `vite build --mode web`).
//!
//! Só nomes simples dentro da pasta: nada de `..`, `%`, `\`, `:` ou
//! componente começando por ponto — o caminho pedido nunca sai da pasta, nem
//! por codificação nem por separador do Windows. Os cabeçalhos (CSP inclusive)
//! vêm do `guard` do servidor, como no resto.

use std::path::{Path, PathBuf};

use axum::extract::State;
use axum::http::{header, HeaderValue, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};

use crate::error::ApiError;
use crate::server::WebState;

/// Caminho seguro dentro de `root`, ou `None`.
pub fn resolve(root: &Path, uri_path: &str) -> Option<PathBuf> {
    let rel = uri_path.trim_start_matches('/');
    let rel = if rel.is_empty() { "index.html" } else { rel };
    let mut out = root.to_path_buf();
    for part in rel.split('/') {
        let ok = !part.is_empty() && !part.starts_with('.') && part.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
        if !ok {
            return None;
        }
        out.push(part);
    }
    Some(out)
}

fn mime(p: &Path) -> &'static str {
    match p.extension().and_then(|e| e.to_str()).unwrap_or("") {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" | "webmanifest" => "application/json",
        "png" => "image/png",
        "svg" => "image/svg+xml",
        "ico" => "image/x-icon",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        "ttf" => "font/ttf",
        "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

pub async fn serve(State(st): State<WebState>, method: Method, uri: Uri) -> Response {
    let path = uri.path();
    let not_found = || ApiError::web(StatusCode::NOT_FOUND, "notFound").into_response();
    // API inexistente é 404 em JSON, não a página do app.
    if path.starts_with("/api/") || path.starts_with("/auth/") || (method != Method::GET && method != Method::HEAD) {
        return not_found();
    }
    let Some(root) = st.static_dir() else { return not_found() };
    let Some(mut file) = resolve(root, path) else { return not_found() };
    // Rota do app (sem extensão) cai no index.html.
    if !file.is_file() && file.extension().is_none() {
        file = root.join("index.html");
    }
    match tokio::fs::read(&file).await {
        Ok(bytes) => {
            let mut res = bytes.into_response();
            res.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static(mime(&file)));
            res
        }
        Err(_) => not_found(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caminho_nunca_sai_da_pasta() {
        let root = Path::new("/srv/web");
        assert_eq!(resolve(root, "/"), Some(root.join("index.html")));
        assert_eq!(resolve(root, "/assets/app-1.js"), Some(root.join("assets").join("app-1.js")));
        for bad in ["/../x", "/assets/../../etc/passwd", "/%2e%2e/x", "/a\\..\\b", "/C:/Windows", "/.env", "/a//b"] {
            assert_eq!(resolve(root, bad), None, "{bad}");
        }
    }
}
