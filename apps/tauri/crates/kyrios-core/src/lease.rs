//! Lease do agendador: só um processo executa tarefas por vez.
//!
//! GUI e serviço podem estar de pé juntos (janela aberta enquanto o serviço roda
//! na sessão 0). Se os dois executassem, toda tarefa dispararia duas vezes.
//! Regras herdadas do `schedulerCore.js`, que vieram de bugs reais:
//!
//! - o dono renova o heartbeat a cada tique; três tiques sem renovar = morto;
//! - o **serviço toma da GUI** assim que a vê; a GUI **nunca toma de volta**
//!   enquanto o serviço estiver vivo — é o que deixa a GUI passiva quando o
//!   serviço é instalado;
//! - PID que não podemos abrir por falta de permissão **conta como vivo**: é o
//!   serviço (LocalSystem) visto pela GUI do usuário, não um processo morto.
//!
//! Diferença em relação ao Electron: o registro vivia num JSON lido e regravado
//! sem trava, e GUI e serviço podiam ler juntos e se acharem ambos donos. Aqui
//! ele é uma linha do banco e a decisão roda numa transação `IMMEDIATE`, que o
//! SQLite serializa entre processos.

use chrono::Utc;
use libsql::{params, Connection, TransactionBehavior};
use serde::{Deserialize, Serialize};

use crate::Result;

pub const TICK_SECS: u64 = 15;
/// Três heartbeats perdidos antes de assumir que o dono morreu.
pub const STALE_MS: i64 = (TICK_SECS as i64) * 1000 * 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Service,
    Gui,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Role::Service => "service",
            Role::Gui => "gui",
        }
    }
    fn parse(s: &str) -> Self {
        if s == "service" { Role::Service } else { Role::Gui }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Owner {
    pub pid: u32,
    pub role: Role,
    pub host: String,
    /// Último heartbeat, em ms desde a época.
    pub ts: i64,
}

/// `role` rodando como `pid` pode executar agora? Função pura para teste.
pub fn can_claim(owner: Option<&Owner>, role: Role, pid: u32, now_ms: i64, pid_alive: impl Fn(u32) -> bool) -> bool {
    let Some(owner) = owner else { return true };
    if owner.pid == pid {
        return true;
    }
    if now_ms - owner.ts > STALE_MS {
        return true;
    }
    if !pid_alive(owner.pid) {
        return true;
    }
    // Dono vivo: só o serviço preempta, e só uma GUI.
    role == Role::Service && owner.role == Role::Gui
}

/// O processo existe? Sem permissão para abri-lo = existe (é de outro usuário).
pub fn is_pid_alive(pid: u32) -> bool {
    if pid == std::process::id() {
        return true;
    }
    #[cfg(unix)]
    {
        // Sinal 0: só testa a existência.
        let r = unsafe { libc::kill(pid as libc::pid_t, 0) };
        r == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ACCESS_DENIED, STILL_ACTIVE};
        use windows_sys::Win32::System::Threading::{GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
        unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if h.is_null() {
                return GetLastError() == ERROR_ACCESS_DENIED;
            }
            let mut code = 0u32;
            let ok = GetExitCodeProcess(h, &mut code) != 0;
            CloseHandle(h);
            // Handle aberto de processo que já saiu (alguém ainda segura o handle).
            !ok || code == STILL_ACTIVE as u32
        }
    }
}

fn hostname() -> String {
    std::env::var("COMPUTERNAME").or_else(|_| std::env::var("HOSTNAME")).unwrap_or_default()
}

pub struct Lease<'a> {
    conn: &'a Connection,
    pub role: Role,
    pub pid: u32,
}

impl<'a> Lease<'a> {
    pub fn new(conn: &'a Connection, role: Role) -> Self {
        Self { conn, role, pid: std::process::id() }
    }

    /// Para testes: simula outro processo no mesmo banco.
    pub fn with_pid(conn: &'a Connection, role: Role, pid: u32) -> Self {
        Self { conn, role, pid }
    }

    pub async fn owner(&self) -> Result<Option<Owner>> {
        read_owner(self.conn).await
    }

    /// Renova ou adquire o lease. `true` = este processo pode executar.
    pub async fn refresh(&self) -> Result<bool> {
        self.refresh_with(is_pid_alive).await
    }

    pub async fn refresh_with(&self, pid_alive: impl Fn(u32) -> bool) -> Result<bool> {
        let tx = self.conn.transaction_with_behavior(TransactionBehavior::Immediate).await?;
        let owner = read_owner(&tx).await?;
        let now = Utc::now().timestamp_millis();
        let allowed = can_claim(owner.as_ref(), self.role, self.pid, now, pid_alive);
        if allowed {
            tx.execute(
                "INSERT INTO scheduler_lease (id, pid, role, host, ts) VALUES (1, ?1, ?2, ?3, ?4) \
                 ON CONFLICT(id) DO UPDATE SET pid=excluded.pid, role=excluded.role, host=excluded.host, ts=excluded.ts",
                params![self.pid as i64, self.role.as_str(), hostname(), now],
            )
            .await?;
        }
        tx.commit().await?;
        Ok(allowed)
    }

    /// Solta o lease se ainda for nosso (saída limpa: o outro assume na hora,
    /// sem esperar o STALE_MS).
    pub async fn release(&self) -> Result<()> {
        self.conn.execute("DELETE FROM scheduler_lease WHERE id=1 AND pid=?1", params![self.pid as i64]).await?;
        Ok(())
    }
}

async fn read_owner(conn: &Connection) -> Result<Option<Owner>> {
    let mut rows = conn.query("SELECT pid, role, host, ts FROM scheduler_lease WHERE id=1", ()).await?;
    Ok(match rows.next().await? {
        Some(r) => Some(Owner {
            pid: r.get::<i64>(0)? as u32,
            role: Role::parse(&r.get::<String>(1)?),
            host: r.get(2)?,
            ts: r.get(3)?,
        }),
        None => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{Db, DbConfig};

    const NOW: i64 = 1_000_000;
    fn owner(pid: u32, role: Role, age_ms: i64) -> Owner {
        Owner { pid, role, host: "h".into(), ts: NOW - age_ms }
    }
    fn alive(_: u32) -> bool { true }
    fn dead(_: u32) -> bool { false }

    #[test]
    fn regras_de_tomada() {
        assert!(can_claim(None, Role::Gui, 1, NOW, alive));
        assert!(can_claim(Some(&owner(1, Role::Gui, 0)), Role::Gui, 1, NOW, alive), "já é nosso");
        assert!(can_claim(Some(&owner(2, Role::Service, STALE_MS + 1)), Role::Gui, 1, NOW, alive), "parou de bater");
        assert!(can_claim(Some(&owner(2, Role::Service, 0)), Role::Gui, 1, NOW, dead), "processo morreu");
        assert!(can_claim(Some(&owner(2, Role::Gui, 0)), Role::Service, 1, NOW, alive), "serviço toma da GUI");
        assert!(!can_claim(Some(&owner(2, Role::Service, 0)), Role::Gui, 1, NOW, alive), "GUI nunca toma do serviço vivo");
        assert!(!can_claim(Some(&owner(2, Role::Gui, 0)), Role::Gui, 1, NOW, alive), "segunda GUI fica passiva");
        assert!(!can_claim(Some(&owner(2, Role::Service, 0)), Role::Service, 1, NOW, alive), "segundo serviço fica passivo");
    }

    #[test]
    fn pid_proprio_e_vivo_e_inexistente_nao() {
        assert!(is_pid_alive(std::process::id()));
        assert!(!is_pid_alive(u32::MAX - 7));
    }

    #[cfg(unix)]
    #[test]
    fn eperm_conta_como_vivo() {
        // PID 1 existe e, rodando sem ser root, dá EPERM. Como root dá 0. Vivo nos dois casos.
        assert!(is_pid_alive(1));
    }

    #[tokio::test]
    async fn dois_processos_no_mesmo_banco() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = DbConfig::Local { path: dir.path().join("k.db") };
        let (a, b) = (Db::open(&cfg).await.unwrap(), Db::open(&cfg).await.unwrap());
        let gui = Lease::with_pid(a.conn(), Role::Gui, 100);
        let svc = Lease::with_pid(b.conn(), Role::Service, 200);

        assert!(gui.refresh_with(alive).await.unwrap());
        assert!(svc.refresh_with(alive).await.unwrap(), "serviço preempta");
        assert!(!gui.refresh_with(alive).await.unwrap(), "GUI fica passiva");
        assert_eq!(gui.owner().await.unwrap().unwrap().role, Role::Service);

        svc.release().await.unwrap();
        assert!(gui.refresh_with(alive).await.unwrap(), "saída limpa libera na hora");
    }
}
