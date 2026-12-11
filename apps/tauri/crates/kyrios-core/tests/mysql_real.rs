//! Contra um MySQL/MariaDB de verdade. Roda só com KYRIOS_TEST_MYSQL=1
//! (usuário `kyrios`, senha não-ASCII — o bug do `1045` era exatamente esse).

use kyrios_core::backup::*;

const PASSWORD: &str = "Sénh@\"ç#;1";

pub fn profile(dir: &std::path::Path, compression: Compression) -> BackupProfile {
    let now = chrono::Utc::now();
    BackupProfile {
        id: "p1".into(), name: "erp".into(), description: String::new(), engine: Engine::Mysql,
        host: "localhost".into(), port: 3306, user: "kyrios".into(), password: String::new(),
        databases: vec!["erp".into()], backup_path: dir.display().to_string(),
        naming_pattern: DEFAULT_NAMING.into(), compression, compression_level: 6, extra_args: vec![],
        sqlserver_format: SqlServerFormat::Bak, encrypt: false, cron_expression: "0 2 * * *".into(),
        enabled: true, timeout_secs: 600, targets: vec![], keep_local: true,
        created_at: now, updated_at: now, last_run: None, last_status: None,
    }
}

#[tokio::test]
async fn dump_real_com_senha_nao_ascii() {
    if std::env::var("KYRIOS_TEST_MYSQL").is_err() { return; }
    let d = tempfile::tempdir().unwrap();
    let p = profile(d.path(), Compression::Zip);
    let conn = Connection { engine: Engine::Mysql, host: p.host.clone(), port: 3306, user: p.user.clone(), password: PASSWORD.into(), encrypt: false };
    let tool = mysql::find_mysql_client(None).expect("cliente mysql");
    mysql::test_connection(&tool, &conn).await.expect("conexão");
    assert!(mysql::list_databases(&tool, &conn).await.unwrap().contains(&"erp".to_string()));

    let run = run_profile(&p, &Secrets { database: PASSWORD.into(), ..Default::default() }, &ToolPaths::default(), &NoopBackupObserver).await;
    assert_eq!(run.status, BackupStatus::Success, "{:?}", run.results);
    let f = run.results[0].file_path.clone().unwrap();
    assert!(f.ends_with(".sql.zip"));
    let names: Vec<_> = std::fs::read_dir(d.path()).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert_eq!(names.len(), 1, "sem .part nem .sql sobrando: {names:?}");
    let mut z = zip::ZipArchive::new(std::fs::File::open(&f).unwrap()).unwrap();
    let mut s = String::new();
    std::io::Read::read_to_string(&mut z.by_index(0).unwrap(), &mut s).unwrap();
    assert!(s.contains("olá"));

    let bad = run_profile(&p, &Secrets { database: "errada".into(), ..Default::default() }, &ToolPaths::default(), &NoopBackupObserver).await;
    assert_eq!(bad.status, BackupStatus::Error);
    assert!(bad.results[0].message.contains("1045"), "{}", bad.results[0].message);
    assert_eq!(std::fs::read_dir(d.path()).unwrap().count(), 1, "falha não deixa .part");
}
