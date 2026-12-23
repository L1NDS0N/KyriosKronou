//! Canal entre o serviço e quem está na mesma máquina (janela, CLI).
//!
//! Com o serviço instalado, só ele abre o banco: a pasta de dados fica para
//! Administradores e SYSTEM, e a conta comum conversa com ele por um named
//! pipe. Por dentro é HTTP/1.1 — as rotas do painel web —, mas sem porta de
//! rede e sem login: quem está do outro lado é a conta do Windows, dita pelo
//! próprio Windows (nunca pelo cliente).
//!
//! Os dois lados desconfiam:
//! - o servidor lê a identidade do token do cliente ([`Peer`]);
//! - o cliente só fala se o dono do canal for SYSTEM/Administradores (ou ele
//!   mesmo, em desenvolvimento): com o serviço parado, qualquer conta poderia
//!   criar um pipe com o mesmo nome e recolher as senhas digitadas na janela.
//!
//! Fora do Windows é um socket Unix, para desenvolver e testar a cadeia toda.

mod client;
#[cfg_attr(windows, path = "windows.rs")]
#[cfg_attr(not(windows), path = "unix.rs")]
mod transport;

pub use client::{Body, Client, Error, Reply};
pub use transport::{lookup, Listener, Stream};

/// A conta do outro lado do canal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Peer {
    /// SID no Windows; `uid:N` no Unix.
    pub sid: String,
    /// `DOMÍNIO\usuário`, para a auditoria.
    pub name: String,
    /// Administrador com o privilégio ATIVO (processo elevado) ou SYSTEM.
    pub admin: bool,
}

/// Endereço padrão do canal do serviço.
pub fn endpoint() -> String {
    #[cfg(windows)]
    {
        // Nome latino, como o serviço. Com outra pasta de dados (desenvolvimento),
        // outro canal: senão o `console` disputaria o nome com o serviço instalado.
        match std::env::var("KYRIOS_DATA_DIR") {
            Ok(d) => format!(r"\\.\pipe\KyriosChronos-{}", d.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).take(200).collect::<String>()),
            Err(_) => r"\\.\pipe\KyriosChronos".into(),
        }
    }
    #[cfg(not(windows))]
    {
        kyrios_core::paths::data_dir().join("kyrios.sock").display().to_string()
    }
}

/// Primeiros bytes de toda conexão. O Windows só deixa ler a identidade do
/// cliente depois de receber algo dele; e outra versão do protocolo é
/// recusada antes de virar pedido.
pub(crate) const HELLO: &[u8; 8] = b"KYRIOS1\n";
/// Quem conecta e não fala não segura uma instância do canal.
pub(crate) const HELLO_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);
/// Conexões já identificadas esperando o servidor HTTP.
pub(crate) const BACKLOG: usize = 32;

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// No sistema de verdade: a conta que o servidor vê é a deste processo, e
    /// vários clientes ao mesmo tempo passam.
    #[tokio::test]
    async fn conta_do_cliente_vem_do_sistema() {
        let dir = tempfile::tempdir().unwrap();
        #[cfg(windows)]
        let endpoint = format!(r"\\.\pipe\kyrios-test-{}", std::process::id());
        #[cfg(not(windows))]
        let endpoint = dir.path().join("k.sock").display().to_string();
        let _ = &dir;
        let mut server = Listener::bind(&endpoint).unwrap();
        // O Wine ignora FILE_FLAG_FIRST_PIPE_INSTANCE; o Windows, não.
        if std::env::var_os("WINEPREFIX").is_none() {
            assert!(Listener::bind(&endpoint).is_err(), "o nome é de um só");
        }
        let clients: Vec<_> = (0..8u8)
            .map(|i| {
                let e = endpoint.clone();
                tokio::spawn(async move {
                    let mut c = transport::connect(&e).await.unwrap();
                    c.write_all(&[i]).await.unwrap();
                    c.read_u8().await.unwrap()
                })
            })
            .collect();
        for _ in 0..clients.len() {
            let (mut s, peer) = server.accept().await.unwrap();
            #[cfg(windows)]
            assert_eq!(Some(peer.sid), kyrios_core::access::current_user());
            #[cfg(not(windows))]
            assert!(peer.sid.starts_with("uid:") && peer.admin);
            let b = s.read_u8().await.unwrap();
            s.write_u8(b + 100).await.unwrap();
            // Largar o lado do servidor antes de o cliente ler descartaria o
            // que ainda está no pipe.
            tokio::spawn(async move { s.read_u8().await });
        }
        for (i, c) in clients.into_iter().enumerate() {
            assert_eq!(c.await.unwrap() as usize, i + 100);
        }
        drop(server);
        assert!(transport::connect(&endpoint).await.is_err());
    }

    #[test]
    fn conta_desconhecida_nao_e_aceita() {
        assert_eq!(lookup("conta-que-nao-existe-xyz"), None);
        #[cfg(windows)]
        for group in ["S-1-5-32-545", "S-1-1-0", "Administrators"] {
            assert_eq!(lookup(group), None, "{group}");
        }
    }
}
