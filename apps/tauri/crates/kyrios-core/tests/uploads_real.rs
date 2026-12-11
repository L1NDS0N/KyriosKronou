//! Contra servidores de verdade. Roda só com KYRIOS_TEST_UPLOADS=1 e:
//! - FTP em 127.0.0.1:2121 (raiz em KYRIOS_TEST_FTP_ROOT) e FTPS explícito em
//!   :2990 (raiz em KYRIOS_TEST_FTPS_ROOT, certificado em SSL_CERT_FILE);
//! - SFTP em 127.0.0.1:2222, usuário `kyup` (home /home/kyup), chave do host
//!   em KYRIOS_TEST_SSH_FP;
//! - todos com a senha não-ASCII abaixo.

use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

use kyrios_core::backup::upload::{self, TargetKind, UploadTarget};
use kyrios_core::backup::*;

const PASSWORD: &str = "Sénh@\"ç#;1";

fn on() -> bool {
    std::env::var("KYRIOS_TEST_UPLOADS").is_ok()
}

fn target(kind: TargetKind, port: u16, path: &str) -> UploadTarget {
    UploadTarget {
        id: format!("{kind:?}-{port}"), kind, host: "127.0.0.1".into(), port: Some(port), user: "kyup".into(),
        password: String::new(), has_password: true, path: path.into(), tls: false, host_key: None, enabled: true,
    }
}

/// Bytes que o modo ASCII do FTP estragaria (LF sozinho, CR, NUL).
fn binary_file(dir: &Path) -> std::path::PathBuf {
    let f = dir.join("erp_1.sql.zip");
    let data: Vec<u8> = (0..200_000u32).map(|i| (i.wrapping_mul(2654435761) >> 13) as u8).chain(*b"\n\r\n\0\n").collect();
    std::fs::write(&f, data).unwrap();
    f
}

const T: Duration = Duration::from_secs(60);

#[tokio::test]
async fn ftp_binario_identico_e_sem_part() {
    if !on() { return; }
    let d = tempfile::tempdir().unwrap();
    let f = binary_file(d.path());
    let (o, _) = upload::upload(&target(TargetKind::Ftp, 2121, "/kyrios/erp"), PASSWORD, &f, T).await;
    assert!(o.success, "{}", o.message);
    let root = std::env::var("KYRIOS_TEST_FTP_ROOT").unwrap();
    let got = std::fs::read(Path::new(&root).join("kyrios/erp/erp_1.sql.zip")).unwrap();
    assert_eq!(got, std::fs::read(&f).unwrap(), "modo binário: bytes idênticos");
    assert!(!Path::new(&root).join("kyrios/erp/erp_1.sql.zip.part").exists());

    // Reenviar sobrescreve (RNTO em cima de arquivo existente).
    let (o, _) = upload::upload(&target(TargetKind::Ftp, 2121, "/kyrios/erp"), PASSWORD, &f, T).await;
    assert!(o.success, "{}", o.message);

    let (bad, _) = upload::upload(&target(TargetKind::Ftp, 2121, "/x"), "errada", &f, T).await;
    assert!(!bad.success && bad.message.contains("530"), "{}", bad.message);
}

#[tokio::test]
async fn ftps_explicito() {
    if !on() { return; }
    let d = tempfile::tempdir().unwrap();
    let f = binary_file(d.path());
    let mut t = target(TargetKind::Ftp, 2990, "bk");
    t.tls = true;
    t.host = "localhost".into(); // nome do certificado
    let (o, _) = upload::upload(&t, PASSWORD, &f, T).await;
    assert!(o.success, "{}", o.message);
    let root = std::env::var("KYRIOS_TEST_FTPS_ROOT").unwrap();
    assert_eq!(std::fs::read(Path::new(&root).join("bk/erp_1.sql.zip")).unwrap(), std::fs::read(&f).unwrap());

    // Certificado que não confere com o nome: recusa, não "ignora".
    t.host = "127.0.0.1".into();
    let (o, _) = upload::upload(&t, PASSWORD, &f, T).await;
    assert!(!o.success);
}

#[tokio::test]
async fn sftp_fixa_a_chave_e_recusa_troca() {
    if !on() { return; }
    let d = tempfile::tempdir().unwrap();
    let f = binary_file(d.path());
    let dir = format!("/home/kyup/bk-{}", uuid::Uuid::new_v4());
    let mut t = target(TargetKind::Sftp, 2222, &dir);

    let (o, learned) = upload::upload(&t, PASSWORD, &f, T).await;
    assert!(o.success, "{}", o.message);
    let fp = learned.host_key.expect("primeira conexão anota a chave");
    if let Ok(expected) = std::env::var("KYRIOS_TEST_SSH_FP") {
        assert!(expected.split(',').any(|e| e == fp), "{fp} não é do servidor");
    }
    assert_eq!(std::fs::read(format!("{dir}/erp_1.sql.zip")).unwrap(), std::fs::read(&f).unwrap());

    t.host_key = Some(fp.clone());
    let (o, learned) = upload::upload(&t, PASSWORD, &f, T).await;
    assert!(o.success, "{}", o.message);
    assert!(learned.host_key.is_none(), "chave já fixada não é reaprendida");

    t.host_key = Some("SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".into());
    let (o, _) = upload::upload(&t, PASSWORD, &f, T).await;
    assert!(!o.success);
    assert!(o.message.starts_with("upload.hostKeyChanged|"), "{}", o.message);
    assert!(o.message.ends_with(&fp));

    t.host_key = Some(fp);
    let (o, _) = upload::upload(&t, "errada", &f, T).await;
    assert_eq!(o.message, "upload.authFailed");
}

/// Ponta a ponta: dump real do MariaDB → três destinos → apaga o local só
/// quando todos deram certo.
#[tokio::test]
async fn perfil_completo_com_uploads() {
    if !on() || std::env::var("KYRIOS_TEST_MYSQL").is_err() { return; }
    let d = tempfile::tempdir().unwrap();
    let share = tempfile::tempdir().unwrap();
    let now = chrono::Utc::now();
    let mut p = BackupProfile {
        id: "p".into(), name: "erp".into(), description: String::new(), engine: Engine::Mysql,
        host: "localhost".into(), port: 3306, user: "kyrios".into(), password: String::new(),
        databases: vec!["erp".into()], backup_path: d.path().display().to_string(),
        naming_pattern: DEFAULT_NAMING.into(), compression: Compression::Zip, compression_level: 6, extra_args: vec![],
        sqlserver_format: SqlServerFormat::Bak, encrypt: false, cron_expression: "0 2 * * *".into(),
        enabled: true, timeout_secs: 600, keep_local: false,
        targets: vec![
            target(TargetKind::Ftp, 2121, "/e2e"),
            target(TargetKind::Sftp, 2222, &format!("/home/kyup/e2e-{}", uuid::Uuid::new_v4())),
            UploadTarget { kind: TargetKind::Smb, path: share.path().display().to_string(), ..target(TargetKind::Smb, 0, "") },
        ],
        created_at: now, updated_at: now, last_run: None, last_status: None,
    };
    let ids: Vec<_> = p.targets.iter().map(|t| (t.id.clone(), t.kind)).collect();
    let secrets = |bad: bool| Secrets {
        database: PASSWORD.into(),
        targets: ids.iter().map(|(id, kind)| (id.clone(), if bad && *kind == TargetKind::Ftp { "errada".into() } else { PASSWORD.into() })).collect::<HashMap<_, _>>(),
    };

    let run = run_profile(&p, &secrets(false), &ToolPaths::default(), &NoopBackupObserver).await;
    assert_eq!(run.status, BackupStatus::Success, "{:#?}", run.results);
    assert_eq!(run.results[0].uploads.len(), 3);
    assert!(run.results[0].file_path.is_none(), "keepLocal=false e tudo enviado: local apagado");
    assert_eq!(std::fs::read_dir(d.path()).unwrap().count(), 0);
    assert_eq!(std::fs::read_dir(share.path()).unwrap().count(), 1);
    assert_eq!(run.learned_host_keys.len(), 1);

    p.targets[1].host_key = Some(run.learned_host_keys[0].1.clone());
    let run = run_profile(&p, &secrets(true), &ToolPaths::default(), &NoopBackupObserver).await;
    assert_eq!(run.status, BackupStatus::Partial, "upload falho com dump bom é parcial");
    assert!(run.results[0].file_path.is_some(), "upload falhou: o local fica");
    assert_eq!(std::fs::read_dir(d.path()).unwrap().count(), 1);
}
