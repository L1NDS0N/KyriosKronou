//! Destinos remotos do sincronismo contra servidores de verdade. Mesmas
//! condições de `uploads_real.rs` (KYRIOS_TEST_UPLOADS=1, FTP :2121, FTPS
//! :2990, SFTP :2222, usuário `kyup`).

use kyrios_core::retention::plan::FileEntry;
use kyrios_core::sync::dest::Session;
use kyrios_core::sync::planner::{plan, Mode};
use kyrios_core::sync::{Destination, EngineKind};

const PASSWORD: &str = "Sénh@\"ç#;1";

fn on() -> bool {
    std::env::var("KYRIOS_TEST_UPLOADS").is_ok()
}

fn source() -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(d.path().join("sub/deep")).unwrap();
    std::fs::write(d.path().join("a.bin"), (0..50_000u32).map(|i| (i * 7) as u8).chain(*b"\n\r\0").collect::<Vec<_>>()).unwrap();
    std::fs::write(d.path().join("sub/deep/ção.txt"), "olá").unwrap();
    d
}

fn scan(d: &std::path::Path) -> Vec<FileEntry> {
    kyrios_core::retention::fs::scan(d).unwrap()
}

/// Ciclo completo: 1ª passada copia tudo, 2ª não copia nada (o incremental
/// enxerga o destino remoto de verdade), espelho apaga e poda a pasta.
async fn cycle(dest: Destination) {
    let src = source();
    let (mut s, _) = Session::open(&dest, PASSWORD).await.unwrap();
    for f in s.list().await.unwrap() {
        s.delete(&f.rel).await.unwrap();
    }
    let p = plan(scan(src.path()), s.list().await.unwrap(), Mode::Incremental, true, &[]);
    assert_eq!(p.copy.len(), 2);
    for c in &p.copy {
        s.put(&src.path().join(&c.rel), &c.rel, c.mtime_ms).await.unwrap();
    }
    let listed = s.list().await.unwrap();
    assert_eq!(listed.iter().map(|f| (f.rel.as_str(), f.size)).collect::<Vec<_>>(), vec![("a.bin", 50_003), ("sub/deep/ção.txt", 4)]);

    let again = plan(scan(src.path()), listed, Mode::Incremental, true, &[]);
    assert_eq!((again.copy.len(), again.skipped), (0, 2), "{:?}", again.copy);

    std::fs::remove_file(src.path().join("sub/deep/ção.txt")).unwrap();
    let mirror = plan(scan(src.path()), s.list().await.unwrap(), Mode::Incremental, true, &[]);
    assert_eq!(mirror.delete.iter().map(|d| d.rel.as_str()).collect::<Vec<_>>(), vec!["sub/deep/ção.txt"]);
    s.delete("sub/deep/ção.txt").await.unwrap();
    s.delete("sub/deep/ção.txt").await.unwrap(); // já apagado: ok
    assert_eq!(s.list().await.unwrap().len(), 1);
    s.close().await;
}

#[tokio::test]
async fn ftp() {
    if !on() { return; }
    cycle(Destination { engine: EngineKind::Ftp, host: "127.0.0.1".into(), port: Some(2121), user: "kyup".into(), path: "/sync".into(), ..Default::default() }).await;
}

#[tokio::test]
async fn ftps() {
    if !on() { return; }
    cycle(Destination { engine: EngineKind::Ftp, host: "localhost".into(), port: Some(2990), user: "kyup".into(), path: "sync".into(), tls: true, ..Default::default() }).await;
}

#[tokio::test]
async fn sftp() {
    if !on() { return; }
    let fp = std::env::var("KYRIOS_TEST_SSH_FP").ok();
    cycle(Destination { engine: EngineKind::Sftp, host: "127.0.0.1".into(), port: Some(2222), user: "kyup".into(), path: "/home/kyup/sync".into(), host_key: fp, ..Default::default() }).await;
}
