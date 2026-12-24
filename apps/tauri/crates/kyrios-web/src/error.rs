//! Erros que saem pela rede. Mesmo formato da janela (`{ code, message }`),
//! para o React traduzir pelo `code`; `error` fica por compatibilidade.

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::json;

pub struct ApiError {
    pub status: StatusCode,
    pub code: String,
    pub message: String,
}

impl ApiError {
    /// Recusa do próprio painel (`web.*`): sessão, escopo, CSRF...
    pub fn web(status: StatusCode, what: &str) -> Self {
        Self { status, code: format!("web.{what}"), message: String::new() }
    }
    /// Recusa do canal local (`service.*`): a janela traduz.
    pub fn local(status: StatusCode, what: &str) -> Self {
        Self { status, code: format!("service.{what}"), message: String::new() }
    }
    pub fn unauthorized() -> Self {
        Self::web(StatusCode::UNAUTHORIZED, "unauthorized")
    }
    pub fn forbidden() -> Self {
        Self::web(StatusCode::FORBIDDEN, "forbidden")
    }
    /// Ver `kyrios_core::retarget`.
    pub fn password_required() -> Self {
        Self::web(StatusCode::BAD_REQUEST, "passwordRequired")
    }
    /// O que só faz sentido na janela (UAC, arquivo salvo no disco do servidor...).
    pub fn desktop_only() -> Self {
        Self::web(StatusCode::NOT_IMPLEMENTED, "desktopOnly")
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let short = self.code.strip_prefix("web.").unwrap_or(&self.code).to_string();
        (self.status, Json(json!({ "error": short, "code": self.code, "message": self.message }))).into_response()
    }
}

pub fn internal(e: impl std::fmt::Display) -> ApiError {
    // O detalhe vai para o log, não para quem está do outro lado da rede.
    tracing::error!(target: "kyrios_web", "erro interno: {e}");
    ApiError { status: StatusCode::INTERNAL_SERVER_ERROR, code: "web.internal".into(), message: String::new() }
}

impl From<kyrios_core::Error> for ApiError {
    fn from(e: kyrios_core::Error) -> Self {
        use kyrios_core::Error as E;
        let status = match &e {
            E::TaskNotFound(_) | E::BackupProfileNotFound(_) | E::RetentionProfileNotFound(_) | E::SyncProfileNotFound(_) => StatusCode::NOT_FOUND,
            // Banco, disco e JSON interno: a mensagem pode ter caminho e SQL.
            E::Db(_) | E::Io(_) | E::Json(_) | E::Secret(_) => return internal(e),
            _ => StatusCode::BAD_REQUEST,
        };
        Self { status, code: e.code().to_string(), message: e.to_string() }
    }
}

pub type ApiResult<T> = Result<T, ApiError>;
