//! Senha guardada não muda de destino pela web.
//!
//! Na janela, "senha vazia = manter a atual" é conforto. Pela rede vira
//! exfiltração: quem tem só `backups:write` trocaria o servidor do perfil pelo
//! dele, deixaria a senha "mantida" e o próximo backup (ou o "testar conexão")
//! entregaria a senha guardada a ele. Então, pela web, mudar servidor, porta,
//! usuário, motor ou caminho de rede de algo que tem senha guardada exige
//! digitar a senha de novo — quem a sabe não está roubando nada.

use kyrios_core::backup::{BackupProfile, BackupProfileInput, Engine, TargetInput};
use kyrios_core::backup::upload::UploadTarget;
use kyrios_core::sync::dest::{Destination, EngineKind};

use crate::error::ApiError;
use axum::http::StatusCode;

pub fn password_required() -> ApiError {
    ApiError::web(StatusCode::BAD_REQUEST, "passwordRequired")
}

fn same_text(a: &str, b: &str) -> bool {
    a.trim().eq_ignore_ascii_case(b.trim())
}

/// O servidor do banco é o mesmo do perfil salvo?
pub fn same_db_server(stored: &BackupProfile, engine: Engine, host: &str, port: Option<u16>, user: &str) -> bool {
    stored.engine == engine && same_text(&stored.host, host) && stored.port == port.unwrap_or(engine.default_port()) && stored.user.trim() == user.trim()
}

/// O destino de upload é o mesmo que o salvo com este id?
pub fn same_target(stored: &UploadTarget, t: &TargetInput) -> bool {
    stored.kind == t.kind && same_text(&stored.host, &t.host) && stored.port == t.port && stored.user.trim() == t.user.trim() && (t.kind != kyrios_core::backup::upload::TargetKind::Smb || same_text(&stored.path, &t.path))
}

/// Pasta de rede tem o servidor no caminho; FTP/SFTP, no host.
pub fn same_dest(a: &Destination, b: &Destination) -> bool {
    a.engine == b.engine
        && same_text(&a.host, &b.host)
        && a.port == b.port
        && a.user.trim() == b.user.trim()
        && (!matches!(a.engine, EngineKind::Smb | EngineKind::Local) || same_text(&a.path, &b.path))
}

/// Edição de perfil de backup pela web.
pub fn check_backup_update(stored: &BackupProfile, input: &BackupProfileInput) -> Result<(), ApiError> {
    if input.password.is_none() && !stored.password.is_empty() && !same_db_server(stored, input.engine, &input.host, input.port, &input.user) {
        return Err(password_required());
    }
    for t in &input.targets {
        let Some(id) = t.id.as_deref() else { continue };
        let Some(old) = stored.targets.iter().find(|o| o.id == id) else { continue };
        if t.password.is_none() && !old.password.is_empty() && !same_target(old, t) {
            return Err(password_required());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dest(engine: EngineKind, host: &str, path: &str) -> Destination {
        Destination { engine, host: host.into(), path: path.into(), ..Default::default() }
    }

    #[test]
    fn destino_de_rede_compara_o_caminho() {
        assert!(same_dest(&dest(EngineKind::Sftp, "a.lan", "/x"), &dest(EngineKind::Sftp, "A.LAN ", "/y")));
        assert!(!same_dest(&dest(EngineKind::Sftp, "a.lan", "/x"), &dest(EngineKind::Sftp, "evil", "/x")));
        assert!(!same_dest(&dest(EngineKind::Smb, "", r"\\srv\a"), &dest(EngineKind::Smb, "", r"\\evil\a")));
        assert!(!same_dest(&dest(EngineKind::Ftp, "a", ""), &dest(EngineKind::Sftp, "a", "")));
    }
}
