//! Serviços Windows instalados pelo NSSM (aplicativos quaisquer rodando como
//! serviço — nginx, php-cgi, scripts do cliente).
//!
//! Leitura (lista, status, parâmetros) roda sem privilégio. Alteração exige
//! administrador: a janela relança o binário do serviço elevado com a
//! operação em JSON/base64 (só `[A-Za-z0-9+/=]` atravessa o PowerShell do UAC;
//! texto do usuário nunca é interpolado em script), e ele chama o `nssm` com
//! argumentos em lista, sem shell.

use std::path::{Path, PathBuf};
use std::time::Duration;

use base64::Engine;
use serde::{Deserialize, Serialize};

use crate::{Error, Result};

/// Serviços que esta tela não toca: o do próprio Kyrios tem controle próprio
/// (Configurações) e removê-lo por aqui derrubaria o agendador.
pub const PROTECTED: &[&str] = &["KyriosChronos"];
const TIMEOUT: Duration = Duration::from_secs(30);

/// Saída do nssm: em pipe ele escreve UTF-16LE (o console é que mostra ANSI).
/// Ler como UTF-8 deixava um NUL entre cada letra e `SERVICE_RUNNING` nunca
/// casava. Detecta pelo padrão de zeros e decodifica do jeito certo.
pub fn decode(bytes: &[u8]) -> String {
    let bytes = bytes.strip_prefix(&[0xFF, 0xFE]).unwrap_or(bytes);
    let odd_zeros = bytes.iter().skip(1).step_by(2).filter(|b| **b == 0).count();
    let s = if bytes.len() >= 2 && odd_zeros * 2 >= bytes.len() / 2 {
        let u: Vec<u16> = bytes.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        String::from_utf16_lossy(&u)
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    };
    s.replace('\0', "").trim().to_string()
}

/// Nome de serviço: latino e sem caracteres que o SCM ou o registro tratam
/// como separador.
pub fn validate_name(name: &str) -> Result<()> {
    let ok = !name.is_empty() && name.len() <= 200 && name.chars().all(|c| c.is_ascii_alphanumeric() || " _.-".contains(c)) && !name.starts_with(' ') && !name.ends_with(' ');
    if !ok {
        return Err(Error::Services("services.invalidName".into()));
    }
    if PROTECTED.iter().any(|p| p.eq_ignore_ascii_case(name)) {
        return Err(Error::Services("services.protected".into()));
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Startup {
    Automatic,
    Delayed,
    Manual,
    Disabled,
}

impl Startup {
    fn nssm(self) -> &'static str {
        match self {
            Startup::Automatic => "SERVICE_AUTO_START",
            Startup::Delayed => "SERVICE_DELAYED_AUTO_START",
            Startup::Manual => "SERVICE_DEMAND_START",
            Startup::Disabled => "SERVICE_DISABLED",
        }
    }
    fn parse(s: &str) -> Self {
        if s.contains("DELAYED") {
            Startup::Delayed
        } else if s.contains("DEMAND") {
            Startup::Manual
        } else if s.contains("DISABLED") {
            Startup::Disabled
        } else {
            Startup::Automatic
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum State {
    Running,
    Stopped,
    Paused,
    Starting,
    Stopping,
    Unknown,
}

impl State {
    pub fn parse(s: &str) -> Self {
        match () {
            _ if s.contains("SERVICE_RUNNING") => State::Running,
            _ if s.contains("SERVICE_STOPPED") => State::Stopped,
            _ if s.contains("SERVICE_PAUSED") => State::Paused,
            _ if s.contains("START_PENDING") => State::Starting,
            _ if s.contains("STOP_PENDING") => State::Stopping,
            _ => State::Unknown,
        }
    }
}

/// O que a tela edita. `parameters` é a linha de argumentos como o NSSM a
/// guarda (AppParameters): vai inteira, como UM argumento do nssm.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ServiceParams {
    pub application: String,
    #[serde(default)]
    pub parameters: String,
    #[serde(default)]
    pub directory: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub stdout: String,
    #[serde(default)]
    pub stderr: String,
    pub startup: Option<Startup>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServiceInfo {
    pub name: String,
    pub state: State,
    pub params: ServiceParams,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "op", rename_all = "camelCase")]
pub enum Op {
    Install { name: String, params: ServiceParams },
    Update { name: String, params: ServiceParams },
    Start { name: String },
    Stop { name: String },
    Restart { name: String },
    Remove { name: String },
}

impl Op {
    pub fn name(&self) -> &str {
        match self {
            Op::Install { name, .. } | Op::Update { name, .. } | Op::Start { name } | Op::Stop { name } | Op::Restart { name } | Op::Remove { name } => name,
        }
    }

    pub fn encode(&self) -> String {
        base64::engine::general_purpose::STANDARD.encode(serde_json::to_vec(self).unwrap_or_default())
    }

    pub fn decode(s: &str) -> Result<Self> {
        let raw = base64::engine::general_purpose::STANDARD.decode(s.trim()).map_err(|e| Error::Validation(e.to_string()))?;
        Ok(serde_json::from_slice(&raw)?)
    }

    pub fn validate(&self) -> Result<()> {
        validate_name(self.name())?;
        if let Op::Install { params, .. } | Op::Update { params, .. } = self {
            let app = Path::new(params.application.trim());
            if params.application.trim().is_empty() || !app.is_absolute() {
                return Err(Error::Services("services.applicationNotAbsolute".into()));
            }
            let dir = params.directory.trim();
            if !dir.is_empty() && !Path::new(dir).is_absolute() {
                return Err(Error::Services("services.directoryNotAbsolute".into()));
            }
        }
        Ok(())
    }

    /// Linhas de comando do nssm, cada uma em lista. Campo vazio é `reset`
    /// (volta ao padrão) em vez de `set` com texto vazio.
    pub fn commands(&self) -> Vec<Vec<String>> {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let n = self.name();
        match self {
            Op::Start { .. } => vec![s(&["start", n])],
            Op::Stop { .. } => vec![s(&["stop", n])],
            Op::Restart { .. } => vec![s(&["restart", n])],
            Op::Remove { .. } => vec![s(&["stop", n]), s(&["remove", n, "confirm"])],
            Op::Install { params, .. } | Op::Update { params, .. } => {
                let mut out = Vec::new();
                if matches!(self, Op::Install { .. }) {
                    out.push(s(&["install", n, params.application.trim()]));
                } else {
                    out.push(s(&["set", n, "Application", params.application.trim()]));
                }
                for (field, value) in [
                    ("AppParameters", params.parameters.as_str()),
                    ("AppDirectory", params.directory.trim()),
                    ("DisplayName", params.display_name.trim()),
                    ("Description", params.description.trim()),
                    ("AppStdout", params.stdout.trim()),
                    ("AppStderr", params.stderr.trim()),
                ] {
                    if value.is_empty() {
                        if matches!(self, Op::Update { .. }) {
                            out.push(s(&["reset", n, field]));
                        }
                    } else {
                        out.push(s(&["set", n, field, value]));
                    }
                }
                if let Some(st) = params.startup {
                    out.push(s(&["set", n, "Start", st.nssm()]));
                }
                out
            }
        }
    }
}

pub fn candidates() -> Vec<PathBuf> {
    let mut v = Vec::new();
    if cfg!(windows) {
        let pd = std::env::var_os("ProgramData").map(PathBuf::from).unwrap_or_else(|| "C:\\ProgramData".into());
        v.push(pd.join("chocolatey\\bin\\nssm.exe"));
        v.push("C:\\nssm\\win64\\nssm.exe".into());
        for var in ["ProgramFiles", "ProgramFiles(x86)"] {
            if let Some(b) = std::env::var_os(var) {
                v.push(PathBuf::from(b).join("nssm\\nssm.exe"));
            }
        }
    }
    v
}

/// Para a janela (roda como o próprio usuário): aceita `KYRIOS_NSSM` e `PATH`.
pub fn find() -> Option<PathBuf> {
    std::env::var("KYRIOS_NSSM").ok().map(PathBuf::from).filter(|p| p.is_file()).or_else(|| crate::process::find_tool(None, &candidates(), &["nssm"]))
}

/// Para quem roda com mais privilégio que o usuário (o processo do UAC, o
/// serviço como LocalSystem servindo o painel): sem `KYRIOS_NSSM` e sem
/// `PATH` (ambos do usuário comum), só caminhos fixos e só o que passa em
/// `trusted::check_exe` — `C:\nssm` é criável por qualquer um e herda
/// Modificar para Usuários Autenticados.
pub fn find_trusted() -> crate::Result<PathBuf> {
    let mut refused = None;
    for p in trusted_candidates().into_iter().filter(|p| p.is_file()) {
        match crate::trusted::check_exe(&p) {
            Ok(()) => return Ok(p),
            Err(why) => {
                tracing::warn!(target: "audit", path = %p.display(), %why, "nssm.exe recusado: gravável por outra conta");
                refused.get_or_insert(why);
            }
        }
    }
    Err(crate::Error::Services(match refused {
        Some(why) => format!("services.nssmUntrusted|{why}"),
        None => "services.nssmMissing".into(),
    }))
}

fn trusted_candidates() -> Vec<PathBuf> {
    let mut v = Vec::new();
    if cfg!(windows) {
        v.push(crate::trusted::program_data().join("chocolatey\\bin\\nssm.exe"));
        v.push("C:\\nssm\\win64\\nssm.exe".into());
        for var in ["ProgramFiles", "ProgramFiles(x86)"] {
            if let Some(b) = std::env::var_os(var) {
                v.push(PathBuf::from(b).join("nssm\\nssm.exe"));
            }
        }
    }
    v
}

pub struct Nssm {
    pub path: PathBuf,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NssmStatus {
    pub installed: bool,
    pub path: Option<PathBuf>,
    pub version: String,
}

impl Nssm {
    async fn run(&self, args: &[String]) -> Result<(bool, String)> {
        let mut cmd = tokio::process::Command::new(&self.path);
        cmd.args(args).stdin(std::process::Stdio::null()).kill_on_drop(true);
        #[cfg(windows)]
        cmd.creation_flags(0x0800_0000);
        let out = tokio::time::timeout(TIMEOUT, cmd.output()).await.map_err(|_| Error::Services("services.timeout".into()))??;
        let text = format!("{}\n{}", decode(&out.stdout), decode(&out.stderr));
        Ok((out.status.success(), text.trim().to_string()))
    }

    pub async fn version(&self) -> String {
        let (_, out) = self.run(&["version".into()]).await.unwrap_or_default();
        regex::Regex::new(r"NSSM\s+([\d.]+(?:-\d+)?)").ok().and_then(|r| r.captures(&out).map(|c| c[1].to_string())).unwrap_or_default()
    }

    async fn get(&self, name: &str, field: &str) -> String {
        self.run(&["get".into(), name.into(), field.into()]).await.map(|(ok, o)| if ok { o } else { String::new() }).unwrap_or_default()
    }

    pub async fn info(&self, name: &str) -> Option<ServiceInfo> {
        let (ok, st) = self.run(&["status".into(), name.into()]).await.ok()?;
        if !ok && !st.contains("SERVICE_") {
            return None;
        }
        let start = self.get(name, "Start").await;
        Some(ServiceInfo {
            name: name.to_string(),
            state: State::parse(&st),
            params: ServiceParams {
                application: self.get(name, "Application").await,
                parameters: self.get(name, "AppParameters").await,
                directory: self.get(name, "AppDirectory").await,
                display_name: self.get(name, "DisplayName").await,
                description: self.get(name, "Description").await,
                stdout: self.get(name, "AppStdout").await,
                stderr: self.get(name, "AppStderr").await,
                startup: Some(Startup::parse(&start)),
            },
        })
    }

    /// `nssm list` (2.24-101+) lista só os serviços dele.
    pub async fn list(&self) -> Result<Vec<ServiceInfo>> {
        let (ok, out) = self.run(&["list".into()]).await?;
        if !ok {
            return Err(Error::Services(format!("services.listFailed|{out}")));
        }
        let mut v = Vec::new();
        for name in out.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with("HKLM")) {
            if let Some(i) = self.info(name).await {
                v.push(i);
            }
        }
        v.sort_by_key(|s| s.name.to_lowercase());
        Ok(v)
    }

    /// Executa a operação (no processo elevado). Para no primeiro erro.
    pub async fn apply(&self, op: &Op) -> Result<()> {
        op.validate()?;
        let remove = matches!(op, Op::Remove { .. });
        for (i, args) in op.commands().iter().enumerate() {
            let (ok, out) = self.run(args).await?;
            // stop antes de remove falha se já estava parado: não é erro.
            if !ok && !(remove && i == 0) {
                return Err(Error::Services(format!("services.nssmFailed|{} {}: {out}", args[0], args.get(2).map(String::as_str).unwrap_or(""))));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodifica_utf16_do_pipe() {
        let utf16: Vec<u8> = "SERVICE_RUNNING\r\n".encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert_eq!(decode(&utf16), "SERVICE_RUNNING");
        let mut bom = vec![0xFF, 0xFE];
        bom.extend("nginx\r\nphp".encode_utf16().flat_map(u16::to_le_bytes));
        assert_eq!(decode(&bom), "nginx\r\nphp");
        assert_eq!(decode("NSSM 2.24 açúcar".as_bytes()), "NSSM 2.24 açúcar");
        assert_eq!(State::parse(&decode(&utf16)), State::Running);
    }

    #[test]
    fn nome_valido_e_servico_proprio_protegido() {
        assert!(validate_name("nginx-01.web").is_ok());
        for bad in ["", "a/b", "x\"y", " x", "Κύριος", "a&b"] {
            assert!(validate_name(bad).is_err(), "{bad}");
        }
        assert_eq!(validate_name("kyrioschronos").unwrap_err().to_string(), "services.protected");
    }

    #[test]
    fn instala_com_argumentos_em_lista_e_reset_ao_editar() {
        let p = ServiceParams { application: "C:\\nginx\\nginx.exe".into(), parameters: "-p \"C:\\nginx\" & calc".into(), startup: Some(Startup::Delayed), ..Default::default() };
        let c = Op::Install { name: "nginx".into(), params: p.clone() }.commands();
        assert_eq!(c[0], vec!["install", "nginx", "C:\\nginx\\nginx.exe"]);
        assert!(c.contains(&vec!["set".into(), "nginx".into(), "AppParameters".into(), "-p \"C:\\nginx\" & calc".into()]), "a linha vai inteira como UM argumento");
        assert_eq!(c.last().unwrap(), &vec!["set", "nginx", "Start", "SERVICE_DELAYED_AUTO_START"]);
        assert!(!c.iter().any(|a| a[0] == "reset"));
        let u = Op::Update { name: "nginx".into(), params: p }.commands();
        assert_eq!(u[0][0], "set");
        assert!(u.contains(&vec!["reset".into(), "nginx".into(), "AppDirectory".into()]));
    }

    #[test]
    fn operacao_atravessa_em_base64_e_valida_caminho() {
        let op = Op::Remove { name: "nginx".into() };
        let enc = op.encode();
        assert!(enc.chars().all(|c| c.is_ascii_alphanumeric() || "+/=".contains(c)));
        assert_eq!(Op::decode(&enc).unwrap(), op);
        let rel = Op::Install { name: "x".into(), params: ServiceParams { application: "nginx.exe".into(), ..Default::default() } };
        assert!(rel.validate().is_err());
        assert!(Op::Stop { name: "KyriosChronos".into() }.validate().is_err());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn lista_e_aplica_contra_nssm_falso() {
        // Script que imita o nssm respondendo em UTF-16, como no Windows.
        let d = tempfile::tempdir().unwrap();
        let log = d.path().join("calls");
        let exe = d.path().join("nssm");
        std::fs::write(&exe, format!(r#"#!/bin/sh
echo "$@" >> {log}
out() {{ printf '%s' "$1" | iconv -f utf-8 -t utf-16le; }}
case "$1" in
  list) out "nginx
php" ;;
  status) [ "$2" = php ] && {{ out "Can't open service!"; exit 1; }}; out SERVICE_RUNNING ;;
  get) [ "$3" = Start ] && out SERVICE_DEMAND_START || out "C:\\x\\$3" ;;
  start) [ "$2" = bad ] && {{ out "falhou"; exit 1; }} ;;
esac
exit 0
"#, log = log.display())).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        let n = Nssm { path: exe };
        let l = n.list().await.unwrap();
        assert_eq!(l.len(), 1, "serviço que não responde ao status é ignorado");
        assert_eq!((l[0].state, l[0].params.startup, l[0].params.application.as_str()), (State::Running, Some(Startup::Manual), "C:\\x\\Application"));
        n.apply(&Op::Remove { name: "nginx".into() }).await.unwrap();
        assert!(n.apply(&Op::Start { name: "bad".into() }).await.unwrap_err().to_string().contains("services.nssmFailed"));
        let calls = std::fs::read_to_string(&log).unwrap();
        assert!(calls.contains("remove nginx confirm"));
    }
}
