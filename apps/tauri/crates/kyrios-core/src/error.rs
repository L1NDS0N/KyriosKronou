use serde::Serialize;

/// Erro único do núcleo. Serializa como `{ code, message }` para que a UI
/// traduza pelo `code` (i18n) em vez de mostrar texto cru do Rust.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("expressão cron inválida: {0}")]
    InvalidCron(String),
    #[error("tarefa não encontrada: {0}")]
    TaskNotFound(String),
    #[error("perfil de backup não encontrado: {0}")]
    BackupProfileNotFound(String),
    #[error("senha armazenada ilegível: {0}")]
    Secret(String),
    /// Recusa do servidor de banco ou ferramenta ausente. A mensagem é do
    /// servidor (`1045 Access denied`...) e a UI a mostra crua.
    #[error("{0}")]
    BackupConnection(String),
    #[error("perfil de retenção não encontrado: {0}")]
    RetentionProfileNotFound(String),
    /// Código de i18n da retenção (`retention.*`), às vezes com `|parâmetros`.
    #[error("{0}")]
    Retention(String),
    #[error("perfil de sincronismo não encontrado: {0}")]
    SyncProfileNotFound(String),
    /// Código de i18n do sincronismo (`sync.*`, `retention.*`, `upload.*`).
    #[error("{0}")]
    Sync(String),
    /// Código de i18n da rede Syncthing (`network.*`), às vezes com `|detalhe`.
    #[error("{0}")]
    Network(String),
    /// Código de i18n dos serviços NSSM (`services.*`), às vezes com `|detalhe`.
    #[error("{0}")]
    Services(String),
    /// Código de i18n de arquivos e caminhos (`artifact.*`, `script.*`, `path.*`, `link.*`).
    #[error("{0}")]
    Files(String),
    /// Código de i18n do acesso web (`web.*`): login, escopo, porta.
    #[error("{0}")]
    Web(String),
    /// Código de i18n da limpeza de RAM (`memory.*`).
    #[error("{0}")]
    Memory(String),
    #[error("dados inválidos: {0}")]
    Validation(String),
    #[error("banco de dados: {0}")]
    Db(#[from] libsql::Error),
    /// A conta não pode gravar no banco (ver `access`).
    #[error("sem permissão para usar os dados em {0}. Um administrador libera com: kyrios-chronos-service grant-access")]
    DataAccess(String),
    #[error("E/S: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON: {0}")]
    Json(#[from] serde_json::Error),
}

impl Error {
    pub fn code(&self) -> &'static str {
        match self {
            Error::InvalidCron(_) => "error.invalidCron",
            Error::TaskNotFound(_) => "error.taskNotFound",
            Error::BackupProfileNotFound(_) => "error.backupProfileNotFound",
            Error::Secret(_) => "error.secret",
            Error::BackupConnection(_) => "error.backupConnection",
            Error::RetentionProfileNotFound(_) => "error.retentionProfileNotFound",
            Error::Retention(_) => "error.retention",
            Error::SyncProfileNotFound(_) => "error.syncProfileNotFound",
            Error::Sync(_) => "error.sync",
            Error::Network(_) => "error.network",
            Error::Services(_) => "error.services",
            Error::Files(_) => "error.files",
            Error::Web(_) => "error.web",
            Error::Memory(_) => "error.memory",
            Error::Validation(_) => "error.validation",
            Error::Db(_) => "error.database",
            Error::DataAccess(_) => "error.dataAccess",
            Error::Io(_) => "error.io",
            Error::Json(_) => "error.json",
        }
    }
}

impl Serialize for Error {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let mut st = s.serialize_struct("Error", 2)?;
        st.serialize_field("code", self.code())?;
        st.serialize_field("message", &self.to_string())?;
        st.end()
    }
}

pub type Result<T> = std::result::Result<T, Error>;
