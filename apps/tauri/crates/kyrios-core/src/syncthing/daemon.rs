//! Ciclo de vida do processo Syncthing.
//!
//! - A CLI mudou entre v1 e v2 (`-home=` vs `serve --home`); passar os flags
//!   da versão errada faz o binário abrir um perfil novo em vez do nosso, então
//!   a versão é detectada e os argumentos montados por ela.
//! - O home fica em `%ProgramData%\KyriosChronos\syncthing`: o serviço roda
//!   como LocalSystem e veria outro perfil (outro device ID) no %LOCALAPPDATA%.
//! - Antes de procurar porta livre, pergunta a cada porta se o NOSSO daemon já
//!   responde: procurar a livre primeiro pulava a porta ocupada justamente por
//!   ele e subia um segundo Syncthing no mesmo home.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use reqwest::Method;
use serde::Serialize;
use serde_json::Value;
use tokio::sync::Mutex;

use super::client::Client;
use crate::{Error, Result};

pub const BASE_PORT: u16 = 8384;
pub const PORT_ATTEMPTS: u16 = 12;
const START_TIMEOUT: Duration = Duration::from_secs(30);
const STOP_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Version {
    pub major: u32,
    pub minor: u32,
    pub patch: u32,
    pub text: String,
}

/// "syncthing v1.27.2-ds4 ..." (v1) e "syncthing v2.1.4 ..." (v2).
pub fn parse_version(out: &str) -> Option<Version> {
    let re = regex::Regex::new(r"v?(\d+)\.(\d+)\.(\d+)").ok()?;
    let c = re.captures(out)?;
    let n = |i: usize| c[i].parse::<u32>().ok();
    Some(Version { major: n(1)?, minor: n(2)?, patch: n(3)?, text: format!("{}.{}.{}", &c[1], &c[2], &c[3]) })
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Installed {
    pub path: PathBuf,
    pub version: Version,
}

/// Chocolatey põe o executável real em `lib` e um shim em `bin`; o instalador
/// oficial vai para Program Files ou para o perfil do usuário.
fn candidates() -> Vec<PathBuf> {
    let mut v = Vec::new();
    if cfg!(windows) {
        let pd = std::env::var_os("ProgramData").map(PathBuf::from).unwrap_or_else(|| "C:\\ProgramData".into());
        v.push(pd.join("chocolatey\\bin\\syncthing.exe"));
        v.push(pd.join("chocolatey\\lib\\syncthing\\tools\\syncthing.exe"));
        v.push(pd.join("chocolatey\\lib\\syncthing.portable\\tools\\syncthing.exe"));
        for var in ["ProgramFiles", "ProgramFiles(x86)"] {
            if let Some(b) = std::env::var_os(var) {
                v.push(PathBuf::from(b).join("Syncthing\\syncthing.exe"));
            }
        }
        if let Some(b) = std::env::var_os("LOCALAPPDATA") {
            v.push(PathBuf::from(b).join("Programs\\Syncthing\\syncthing.exe"));
        }
    }
    v
}

pub fn serve_args(major: u32, home: &Path, port: u16) -> Vec<String> {
    let home = home.display().to_string();
    if major >= 2 {
        // Medidos com --help na 2.1.5: --gui-address quer URL completa, e
        // --no-port-probing impede o daemon de fugir da porta escolhida.
        let mut a = vec!["serve".into(), "--home".into(), home, "--gui-address".into(), format!("http://127.0.0.1:{port}")];
        a.extend(["--no-browser", "--no-restart", "--no-upgrade", "--no-port-probing"].map(String::from));
        no_console(&mut a, "--no-console");
        a
    } else {
        let mut a = vec![format!("-home={home}"), format!("-gui-address=127.0.0.1:{port}")];
        a.extend(["-no-browser", "-no-restart", "-no-upgrade"].map(String::from));
        no_console(&mut a, "-no-console");
        a
    }
}

/// A flag de console só existe no build Windows: no Linux o 1.27 recusa com
/// "unknown flag" e o daemon nem sobe (medido).
fn no_console(a: &mut Vec<String>, flag: &str) {
    if cfg!(windows) {
        a.push(flag.into());
    }
}

pub fn generate_args(major: u32, home: &Path) -> Vec<String> {
    let home = home.display().to_string();
    if major >= 2 {
        vec!["generate".into(), "--home".into(), home, "--no-port-probing".into()]
    } else {
        vec!["generate".into(), format!("--home={home}"), "--no-default-folder".into()]
    }
}

pub fn read_api_key(home: &Path) -> Option<String> {
    let xml = std::fs::read_to_string(home.join("config.xml")).ok()?;
    let start = xml.find("<apikey>")? + "<apikey>".len();
    let end = xml[start..].find("</apikey>")? + start;
    Some(xml[start..end].trim().to_string()).filter(|k| !k.is_empty())
}

pub fn is_generated(home: &Path) -> bool {
    home.join("config.xml").is_file() && home.join("cert.pem").is_file()
}

async fn port_free(port: u16) -> bool {
    tokio::net::TcpListener::bind(("127.0.0.1", port)).await.is_ok()
}

pub fn kill_pid(pid: u32) {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Threading::{OpenProcess, TerminateProcess, PROCESS_TERMINATE};
        let h = OpenProcess(PROCESS_TERMINATE, 0, pid);
        if !h.is_null() {
            TerminateProcess(h, 1);
            CloseHandle(h);
        }
    }
    #[cfg(unix)]
    unsafe {
        libc::kill(pid as libc::pid_t, libc::SIGTERM);
    }
}

/// Situação do daemon: instalado, perfil gerado e de pé são estados
/// diferentes, e a tela oferece uma ação para cada um.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DaemonStatus {
    pub installed: bool,
    pub running: bool,
    pub generated: bool,
    pub path: Option<PathBuf>,
    pub version: Option<Version>,
    pub home: PathBuf,
    pub port: Option<u16>,
    pub device_id: String,
    /// Código de i18n do que falta (`network.notInstalled`...).
    pub reason: Option<String>,
}

pub struct Daemon {
    pub home: PathBuf,
    /// Binário fixo (testes / configuração); `None` = procurar.
    pub binary: Option<PathBuf>,
    pub base_port: u16,
    /// Serializa start/stop: GUI e serviço chamando juntos passavam os dois
    /// pela checagem de porta livre e subiam dois daemons no mesmo home.
    lock: Mutex<()>,
    detected: Mutex<Option<(Instant, Option<Installed>)>>,
}

impl Daemon {
    pub fn new(home: PathBuf) -> Self {
        Self { home, binary: None, base_port: BASE_PORT, lock: Mutex::new(()), detected: Mutex::new(None) }
    }

    pub fn with_binary(mut self, bin: PathBuf, base_port: u16) -> Self {
        self.binary = Some(bin);
        self.base_port = base_port;
        self
    }

    async fn probe(path: &Path) -> Option<Installed> {
        for arg in ["--version", "version"] {
            if let Ok(out) = crate::process::run(path, &[arg.to_string()], Duration::from_secs(8)).await {
                if let Some(version) = parse_version(&format!("{} {}", out.stdout, out.stderr)) {
                    return Some(Installed { path: path.to_path_buf(), version });
                }
            }
        }
        None
    }

    /// Detecção cacheada por um minuto: a tela consulta o status a cada poucos
    /// segundos e rodar o binário toda vez custaria um processo por consulta.
    pub async fn installed(&self) -> Option<Installed> {
        let mut cache = self.detected.lock().await;
        if let Some((at, v)) = cache.as_ref() {
            if at.elapsed() < Duration::from_secs(60) {
                return v.clone();
            }
        }
        let found = match &self.binary {
            Some(b) => Self::probe(b).await,
            None => {
                let mut found = None;
                for c in candidates().into_iter().filter(|c| c.is_file()) {
                    if let Some(i) = Self::probe(&c).await {
                        found = Some(i);
                        break;
                    }
                }
                if found.is_none() {
                    if let Some(p) = crate::process::find_tool(None, &[], &["syncthing"]) {
                        found = Self::probe(&p).await;
                    }
                }
                found
            }
        };
        *cache = Some((Instant::now(), found.clone()));
        found
    }

    fn ports(&self) -> impl Iterator<Item = u16> {
        let b = self.base_port;
        (0..PORT_ATTEMPTS).map(move |i| b + i)
    }

    /// O daemon deste home, se algum responder com a nossa key.
    pub async fn find_running(&self) -> Option<(Client, Value)> {
        let key = read_api_key(&self.home)?;
        for port in self.ports() {
            let Ok(c) = Client::new("127.0.0.1", port, &key) else { continue };
            if let Ok(st) = c.system_status().await {
                return Some((c, st));
            }
        }
        None
    }

    pub async fn status(&self) -> DaemonStatus {
        let inst = self.installed().await;
        let generated = is_generated(&self.home);
        let mut s = DaemonStatus {
            installed: inst.is_some(),
            running: false,
            generated,
            path: inst.as_ref().map(|i| i.path.clone()),
            version: inst.as_ref().map(|i| i.version.clone()),
            home: self.home.clone(),
            port: None,
            device_id: String::new(),
            reason: None,
        };
        if let Some((c, st)) = self.find_running().await {
            s.running = true;
            s.port = Some(c.port);
            s.device_id = st.get("myID").and_then(Value::as_str).unwrap_or_default().to_string();
        } else if inst.is_none() {
            s.reason = Some("network.notInstalled".into());
        } else if !generated {
            s.reason = Some("network.notGenerated".into());
        }
        s
    }

    /// Esquece a detecção cacheada (depois de instalar pelo Chocolatey).
    pub async fn forget_detection(&self) {
        *self.detected.lock().await = None;
    }

    /// Gera o perfil se ainda não existir (instância nova precisa do device
    /// ID antes de subir, para parear).
    pub async fn ensure_generated(&self) -> Result<()> {
        if is_generated(&self.home) {
            return Ok(());
        }
        let inst = self.installed().await.ok_or_else(|| Error::Network("network.notInstalled".into()))?;
        self.generate(&inst).await
    }

    /// Cria config.xml/cert.pem no NOSSO home. Sem isso o Syncthing geraria
    /// um perfil no %LOCALAPPDATA% de quem chamou.
    async fn generate(&self, inst: &Installed) -> Result<()> {
        std::fs::create_dir_all(&self.home)?;
        let out = crate::process::run(&inst.path, &generate_args(inst.version.major, &self.home), Duration::from_secs(60)).await?;
        if !is_generated(&self.home) {
            return Err(Error::Network(format!("network.generateFailed|{}", out.message())));
        }
        Ok(())
    }

    pub async fn start(&self) -> Result<(Client, bool)> {
        let _g = self.lock.lock().await;
        let inst = self.installed().await.ok_or_else(|| Error::Network("network.notInstalled".into()))?;
        if !is_generated(&self.home) {
            self.generate(&inst).await?;
        }
        if let Some((c, _)) = self.find_running().await {
            return Ok((c, true));
        }
        let key = read_api_key(&self.home).ok_or_else(|| Error::Network("network.notGenerated".into()))?;
        let mut port = None;
        for p in self.ports() {
            if port_free(p).await {
                port = Some(p);
                break;
            }
        }
        let port = port.ok_or_else(|| Error::Network("network.noPort".into()))?;
        let client = Client::new("127.0.0.1", port, &key)?;

        let mut cmd = tokio::process::Command::new(&inst.path);
        cmd.args(serve_args(inst.version.major, &self.home, port)).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        // O daemon sobrevive ao app: o serviço e a próxima abertura da GUI
        // o reencontram pela porta. Por isso sem kill_on_drop.
        #[cfg(windows)]
        {
            const DETACHED_PROCESS: u32 = 0x0000_0008;
            const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW);
        }
        let mut child = cmd.spawn()?;
        let pid = child.id().unwrap_or(0);
        tokio::spawn(async move {
            let _ = child.wait().await; // colhe o processo (sem zumbi no Unix)
        });
        tracing::info!(target: "audit", path = %inst.path.display(), version = %inst.version.text, port, pid, "Syncthing iniciado");

        let deadline = Instant::now() + START_TIMEOUT;
        while Instant::now() < deadline {
            if client.system_status().await.is_ok() {
                let _ = std::fs::write(self.home.join("daemon.pid"), pid.to_string());
                drop_default_folder(&client).await;
                return Ok((client, false));
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        // De pé mas mudo, com o config.xml trancado: pior que não ter daemon.
        tracing::warn!(pid, "Syncthing subiu mas a API não respondeu; encerrando");
        kill_pid(pid);
        Err(Error::Network("network.startTimeout".into()))
    }

    pub async fn stop(&self) -> Result<bool> {
        let _g = self.lock.lock().await;
        let Some((client, _)) = self.find_running().await else {
            return Ok(false);
        };
        let _ = client.call(Method::POST, "/rest/system/shutdown", None).await;
        let deadline = Instant::now() + STOP_TIMEOUT;
        while Instant::now() < deadline {
            if client.system_status().await.is_err() {
                let _ = std::fs::remove_file(self.home.join("daemon.pid"));
                return Ok(true);
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        let pid = std::fs::read_to_string(self.home.join("daemon.pid")).ok().and_then(|s| s.trim().parse::<u32>().ok());
        if let Some(pid) = pid.filter(|p| *p > 0) {
            tracing::warn!(pid, "Syncthing não confirmou o shutdown; encerrando o processo");
            kill_pid(pid);
        }
        let _ = std::fs::remove_file(self.home.join("daemon.pid"));
        Ok(true)
    }
}

/// A v2 não tem mais --no-default-folder; apagar pela API funciona em toda versão.
async fn drop_default_folder(c: &Client) {
    if c.call(Method::GET, "/rest/config/folders/default", None).await.is_ok() {
        let _ = c.call(Method::DELETE, "/rest/config/folders/default", None).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versoes_v1_e_v2() {
        assert_eq!(parse_version("syncthing v1.27.2-ds4 \"Gold\" (go1.22)").unwrap().major, 1);
        let v = parse_version("syncthing v2.1.4 \"Hafnium\"").unwrap();
        assert_eq!((v.major, v.minor, v.patch, v.text.as_str()), (2, 1, 4, "2.1.4"));
        assert!(parse_version("nada").is_none());
    }

    #[test]
    fn argumentos_por_versao() {
        let h = Path::new("/d/st");
        let v2 = serve_args(2, h, 8390);
        assert_eq!(&v2[..5], &["serve", "--home", "/d/st", "--gui-address", "http://127.0.0.1:8390"]);
        assert!(v2.contains(&"--no-port-probing".to_string()));
        let v1 = serve_args(1, h, 8390);
        assert_eq!(&v1[..2], &["-home=/d/st", "-gui-address=127.0.0.1:8390"]);
        assert!(!generate_args(2, h).contains(&"--no-default-folder".to_string()));
    }

    #[test]
    fn le_api_key() {
        let d = tempfile::tempdir().unwrap();
        assert!(read_api_key(d.path()).is_none());
        std::fs::write(d.path().join("config.xml"), "<gui><apikey> abc123 </apikey></gui>").unwrap();
        assert_eq!(read_api_key(d.path()).as_deref(), Some("abc123"));
    }
}
