//! Ações de formulário que usam a senha GUARDADA sem nunca devolvê-la:
//! testar conexão, listar bancos, testar destino. Comum ao app e ao painel web.

use libsql::Connection as Db;
use serde::{Deserialize, Serialize};

use crate::backup::{self, repo::BackupRepo, Engine};
use crate::sync::{dest::Destination, SyncRepo};
use crate::Result;

/// Conexão do formulário. Sem senha digitada, usa a guardada do perfil
/// `profile_id` — a UI nunca recebe a senha para mandá-la de volta.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionInput {
    profile_id: Option<String>,
    engine: Engine,
    host: String,
    port: Option<u16>,
    user: String,
    password: Option<String>,
    #[serde(default = "yes")]
    encrypt: bool,
}
fn yes() -> bool {
    true
}

async fn connection(db: &Db, c: ConnectionInput) -> Result<backup::Connection> {
    let password = match (c.password, c.profile_id) {
        (Some(p), _) => p,
        (None, Some(id)) => crate::secrets::unprotect(&BackupRepo(db).get(&id).await?.password)?,
        (None, None) => String::new(),
    };
    Ok(backup::Connection { engine: c.engine, host: c.host.trim().into(), port: c.port.unwrap_or(c.engine.default_port()), user: c.user.trim().into(), password, encrypt: c.encrypt })
}

/// Ferramenta ausente sai como chave i18n (`tool.*`); recusa do servidor,
/// como a mensagem dele.
fn conn_err(msg: String) -> crate::Error {
    crate::Error::BackupConnection(msg)
}

pub async fn test_backup_connection(db: &Db, conn: ConnectionInput) -> Result<String> {
    let c = connection(db, conn).await?;
    match c.engine {
        Engine::Mysql => {
            let client = backup::mysql::find_mysql_client(None).ok_or_else(|| conn_err("tool.mysqlMissing".into()))?;
            backup::mysql::test_connection(&client, &c).await.map_err(conn_err)
        }
        Engine::Sqlserver => backup::sqlserver::test_connection(&c).await.map_err(conn_err),
    }
}

pub async fn list_backup_databases(db: &Db, conn: ConnectionInput) -> Result<Vec<String>> {
    let c = connection(db, conn).await?;
    match c.engine {
        Engine::Mysql => {
            let client = backup::mysql::find_mysql_client(None).ok_or_else(|| conn_err("tool.mysqlMissing".into()))?;
            backup::mysql::list_databases(&client, &c).await.map_err(conn_err)
        }
        Engine::Sqlserver => backup::sqlserver::list_databases(&c).await.map_err(conn_err),
    }
}

/// Quais ferramentas externas foram encontradas (a tela avisa antes de salvar).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupTools {
    mysqldump: Option<String>,
    sqlpackage: Option<String>,
    seven_zip: Option<String>,
}

pub fn backup_tools() -> BackupTools {
    let s = |p: Option<std::path::PathBuf>| p.map(|p| p.display().to_string());
    BackupTools {
        mysqldump: s(backup::mysql::find_mysqldump(None)),
        sqlpackage: s(backup::sqlserver::find_sqlpackage(None)),
        seven_zip: s(backup::compress::find_7z(None)),
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TargetTest {
    detail: String,
    /// SFTP: chave vista; a UI mostra para o operador conferir e fixar.
    host_key: Option<String>,
}

/// Testa um destino do formulário. Sem senha digitada usa a salva do
/// destino `target.id` do perfil `profile_id`. Conferir a chave SFTP contra
/// a fixada vale aqui também: o teste não ensina chave nova sozinho.
pub async fn test_upload_target(db: &Db, profile_id: Option<String>, target: backup::TargetInput) -> Result<TargetTest> {
    let stored = match profile_id {
        Some(id) => BackupRepo(db).get(&id).await?.targets.into_iter().find(|t| Some(&t.id) == target.id.as_ref()),
        None => None,
    };
    let password = match (&target.password, &stored) {
        (Some(p), _) => p.clone(),
        (None, Some(t)) => crate::secrets::unprotect(&t.password)?,
        (None, None) => String::new(),
    };
    let same = stored.as_ref().is_some_and(|t| t.host == target.host.trim() && t.port == target.port);
    let t = backup::upload::UploadTarget {
        id: target.id.clone().unwrap_or_default(),
        kind: target.kind,
        host: target.host.trim().into(),
        port: target.port,
        user: target.user.trim().into(),
        password: String::new(),
        has_password: false,
        path: target.path.trim().into(),
        tls: target.tls,
        host_key: match target.host_key.as_deref() {
            Some("") => None,
            Some(k) => Some(k.to_string()),
            None if same => stored.and_then(|t| t.host_key),
            None => None,
        },
        enabled: true,
    };
    let (detail, learned) = backup::upload::test(&t, &password).await.map_err(conn_err)?;
    Ok(TargetTest { detail, host_key: learned.host_key.or(t.host_key) })
}

/// Testa o destino do sincronismo. Sem senha digitada usa a do perfil
/// `profile_id` (a UI nunca recebe a senha salva).
pub async fn test_sync_destination(db: &Db, dest: Destination, password: Option<String>, profile_id: Option<String>) -> Result<TargetTest> {
    let pw = match (password, profile_id) {
        (Some(p), _) => p,
        (None, Some(id)) => crate::secrets::unprotect(&SyncRepo(db).get(&id).await?.password)?,
        (None, None) => String::new(),
    };
    let (detail, learned) = crate::sync::dest::test(&dest, &pw).await.map_err(crate::Error::Sync)?;
    Ok(TargetTest { detail, host_key: learned.host_key.or(dest.host_key) })
}
