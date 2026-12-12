//! Contra um Syncthing de verdade. Roda quando `KYRIOS_TEST_SYNCTHING` aponta
//! para o binário (ex.: /usr/bin/syncthing); sem ele o teste só avisa.

use kyrios_core::db::{Db, DbConfig};
use kyrios_core::syncthing::auth::Actor;
use kyrios_core::syncthing::daemon::Daemon;
use kyrios_core::syncthing::Network;
use serde_json::json;

const PEER: &str = "MFZWI3D-BONSGYC-YLTMRWG-C43ENR5-QXGZDMM-FZWI3DP-BONSGYY-LTMRWAD";

#[tokio::test]
async fn ciclo_completo_contra_daemon_real() {
    let Ok(bin) = std::env::var("KYRIOS_TEST_SYNCTHING") else {
        eprintln!("KYRIOS_TEST_SYNCTHING ausente: teste pulado");
        return;
    };
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("st-home");
    let db = Db::open(&DbConfig::Memory).await.unwrap();
    let net = Network::new(db.conn().clone(), Daemon::new(home.clone()).with_binary(bin.into(), 28384));

    let st = net.status().await;
    assert!(st.installed && !st.generated && !st.running);
    assert_eq!(st.reason.as_deref(), Some("network.notGenerated"));
    assert!(net.folders().await.is_err(), "sem daemon não há pastas");

    assert!(!net.start().await.unwrap(), "primeiro start sobe o daemon");
    assert!(net.start().await.unwrap(), "segundo start reencontra o mesmo daemon");
    let st = net.status().await;
    assert!(st.running && st.generated && st.port.is_some());
    assert_eq!(st.device_id.len(), 63);
    assert!(net.folders().await.unwrap().is_empty(), "a pasta default é removida");

    let ov = net.overview().await.unwrap();
    assert_eq!(ov.device_id, st.device_id);
    assert!(!ov.version.is_empty());

    let data = tmp.path().join("dados");
    std::fs::create_dir_all(&data).unwrap();
    let folder = json!({"id": "docs", "label": "Docs", "path": data.display().to_string(), "type": "receiveonly", "syncOwnership": true,
                        "devices": [{"deviceID": st.device_id}]});
    let saved = net.save_folder(&folder).await.unwrap();
    assert_eq!(saved["sendOwnership"], json!(false));
    let list = net.folders().await.unwrap();
    assert_eq!(list.len(), 1);
    assert!(list[0].authorized);
    assert_eq!(list[0].folder["type"], json!("receiveonly"));

    // Falha fechada: dispositivo não autorizado não recebe a pasta.
    let mut shared = folder.clone();
    shared["devices"] = json!([{"deviceID": st.device_id}, {"deviceID": PEER}]);
    let err = net.save_folder(&shared).await.unwrap_err().to_string();
    assert!(err.starts_with("network.deviceNotAuthorized"), "{err}");

    // O home do Syncthing tem a API key: nunca pode virar pasta compartilhada.
    let mut bad = folder.clone();
    bad["path"] = json!(home.display().to_string());
    assert_eq!(net.save_folder(&bad).await.unwrap_err().to_string(), "network.folderPathReserved");

    let actor = Actor { github_id: 7, github_login: "ana".into(), github_name: String::new(), github_avatar: String::new() };
    net.authorize(PEER, "Notebook", &actor).await.unwrap();
    let devs = net.devices().await.unwrap();
    assert!(devs.iter().any(|d| d.device["deviceID"] == json!(PEER) && d.authorized), "autorizar inclui no Syncthing");
    assert!(devs.iter().any(|d| d.is_self));
    net.save_folder(&shared).await.unwrap();

    net.save_ignores("docs", &["*.tmp".into(), "// comentário".into()]).await.unwrap();
    assert_eq!(net.ignores("docs").await.unwrap(), vec!["*.tmp", "// comentário"]);
    net.rescan("docs").await.unwrap();

    net.revoke(PEER, Some(&actor)).await.unwrap();
    let devs = net.devices().await.unwrap();
    assert!(!devs.iter().any(|d| d.device["deviceID"] == json!(PEER)), "revogar tira do Syncthing");

    net.delete_folder("docs").await.unwrap();
    assert!(net.folders().await.unwrap().is_empty());

    assert!(net.stop().await.unwrap());
    assert!(!net.status().await.running);
}
