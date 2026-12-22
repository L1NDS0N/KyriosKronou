//! Execução de tarefas.
//!
//! Regras herdadas de bugs reais do Electron:
//! - processo em fluxo (`spawn`), não `execFile`: o log ao vivo depende disso;
//! - argumentos sempre como lista, nunca com aspas manuais — `.bat`/`.cmd`
//!   recebiam `\"C:\path\"` escapado e não rodavam. A exceção é a linha do
//!   `cmd.exe` (ver [`bat_line`]), que vai crua, sem ninguém reescapar.

use std::process::Stdio;
use std::time::{Duration, Instant};

use chrono::Utc;
use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};
use tokio::process::Command;

use crate::model::{HistoryEntry, RunStatus, ScriptKind, Task};
use crate::proctree::{decode, Tree};

/// Até quanto da saída vai para o histórico (o log ao vivo recebe tudo).
const HISTORY_OUTPUT_LIMIT: usize = 4000;

/// Depois que o script termina, quanto esperar pela saída que falta. Um
/// programa deixado aberto (`start servidor.exe`) herda o pipe e o segura:
/// esperar o fim dele dava "tempo esgotado" numa tarefa que terminou bem.
const DRAIN: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Stream {
    Stdout,
    Stderr,
}

/// Quem quer acompanhar a execução (janela, painel web, log em arquivo).
pub trait RunObserver: Send + Sync {
    fn output(&self, _task: &Task, _stream: Stream, _line: &str) {}
}

pub struct NoopObserver;
impl RunObserver for NoopObserver {}

/// Programa e argumentos para o tipo de script. Separado de `run` para ser
/// testável sem criar processo. O `.bat` tem a própria linha ([`bat_line`]).
pub fn command_for(task: &Task) -> (String, Vec<String>) {
    let mut args = Vec::new();
    let program = match task.script_kind {
        ScriptKind::Ps1 => {
            args.extend(["-ExecutionPolicy", "Bypass", "-NoProfile", "-NonInteractive", "-File"].map(String::from));
            args.push(task.script_path.clone());
            "powershell.exe".to_string()
        }
        ScriptKind::Bat | ScriptKind::Exe => task.script_path.clone(),
    };
    args.extend(task.arguments.iter().cloned());
    (program, args)
}

/// O que vai depois de `cmd.exe`, para passar cru (`raw_arg`).
///
/// Como lista, o `/c "C:\Arquivos (x86)\x.bat" "a b"` chega ao cmd com mais de
/// duas aspas (ou com `(`), e aí a regra dele (`cmd /?`) é tirar a primeira e a
/// última: sobrava `C:\Arquivos (x86)\x.bat" "a b` e o script nunca rodava.
/// Com `/s` e um par de aspas por fora, são exatamente essas que ele tira.
///
/// Argumento só ganha aspas se tiver espaço ou caractere que o cmd
/// interpretaria (`a&b` executava `b`); se já traz aspas, vai como a pessoa
/// escreveu. `%VAR%` continua sendo expandido, como sempre foi.
pub fn bat_line(task: &Task) -> String {
    let mut line = format!("/s /c \"\"{}\"", task.script_path.replace('"', ""));
    for a in &task.arguments {
        let quote = !a.contains('"') && (a.is_empty() || a.contains(|c: char| c.is_whitespace() || "&|<>^".contains(c)));
        line.push(' ');
        line.push_str(&if quote { format!("\"{a}\"") } else { a.clone() });
    }
    line.push('"');
    line
}

/// Saída de um fluxo: começo para o histórico e a última linha para a
/// mensagem. O resto só passa pelo log ao vivo, sem ocupar memória.
#[derive(Default)]
struct Capture {
    head: String,
    last: String,
}

impl Capture {
    fn push(&mut self, line: &str) {
        if self.head.len() <= HISTORY_OUTPUT_LIMIT {
            self.head.push_str(line);
            self.head.push('\n');
        }
        if !line.trim().is_empty() {
            self.last = line.trim().to_string();
        }
    }
}

/// Próxima linha em bytes. `buf` fica fora do futuro: se outro ramo do
/// `select!` vencer, o que já foi lido continua nele.
async fn next_line<R: AsyncRead + Unpin>(r: &mut Option<BufReader<R>>, buf: &mut Vec<u8>) -> Option<String> {
    let Some(reader) = r.as_mut() else { return std::future::pending().await };
    match reader.read_until(b'\n', buf).await {
        Ok(n) if n > 0 || !buf.is_empty() => {
            while matches!(buf.last(), Some(b'\n' | b'\r')) {
                buf.pop();
            }
            // Byte fora de UTF-8 não encerra a leitura: o `lines()` parava no
            // primeiro acento em página de código 850 e fechava o pipe na cara
            // do script, que perdia a saída e podia falhar por isso.
            let line = decode(buf);
            buf.clear();
            Some(line)
        }
        _ => {
            *r = None;
            None
        }
    }
}

pub async fn run(task: &Task, observer: &dyn RunObserver) -> HistoryEntry {
    let started_at = Utc::now();
    let clock = Instant::now();
    let finish = |status, exit_code, message: String, stdout: String, stderr: String| HistoryEntry {
        id: uuid::Uuid::new_v4().to_string(),
        task_id: task.id.clone(),
        task_name: task.name.clone(),
        started_at,
        duration_ms: clock.elapsed().as_millis() as u64,
        status,
        exit_code,
        message,
        stdout: truncate(stdout),
        stderr: truncate(stderr),
    };

    if task.script_kind != ScriptKind::Exe && !std::path::Path::new(&task.script_path).exists() {
        return finish(RunStatus::Error, None, format!("script not found: {}", task.script_path), String::new(), String::new());
    }

    let (program, args) = command_for(task);
    #[cfg(windows)]
    let mut cmd = if task.script_kind == ScriptKind::Bat {
        let mut c = Command::new("cmd.exe");
        c.raw_arg(bat_line(task));
        c
    } else {
        let mut c = Command::new(&program);
        c.args(&args);
        c
    };
    #[cfg(not(windows))]
    let mut cmd = {
        let mut c = Command::new(&program);
        c.args(&args);
        c
    };
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped()).stdin(Stdio::null()).kill_on_drop(true);
    if let Some(dir) = task.working_directory.as_deref().filter(|d| std::path::Path::new(d).is_dir()) {
        cmd.current_dir(dir);
    }
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    Tree::prepare(&mut cmd);

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return finish(RunStatus::Error, None, e.to_string(), String::new(), String::new()),
    };
    // Descartado sem `release` (tempo limite, serviço parando) encerra o
    // script e tudo o que ele abriu.
    let tree = Tree::attach(&child);

    let mut out = child.stdout.take().map(BufReader::new);
    let mut err = child.stderr.take().map(BufReader::new);
    let (mut so, mut se) = (Capture::default(), Capture::default());
    let (mut out_buf, mut err_buf) = (Vec::new(), Vec::new());
    let mut exit: Option<std::io::Result<std::process::ExitStatus>> = None;
    let timeout = Duration::from_secs(task.timeout_secs.max(1) as u64);
    let deadline = tokio::time::Instant::now() + timeout;
    let mut limit = deadline;
    while exit.is_none() || out.is_some() || err.is_some() {
        tokio::select! {
            line = next_line(&mut out, &mut out_buf) => if let Some(l) = line {
                observer.output(task, Stream::Stdout, &l);
                so.push(&l);
            },
            line = next_line(&mut err, &mut err_buf) => if let Some(l) = line {
                observer.output(task, Stream::Stderr, &l);
                se.push(&l);
            },
            status = child.wait(), if exit.is_none() => {
                exit = Some(status);
                limit = tokio::time::Instant::now() + DRAIN;
            }
            _ = tokio::time::sleep_until(limit) => break,
        }
    }

    match exit {
        Some(Ok(status)) => {
            tree.release();
            let code = status.code();
            if status.success() {
                let msg = if so.last.is_empty() { "completed".to_string() } else { so.last };
                finish(RunStatus::Success, code, msg, so.head, se.head)
            } else {
                let msg = if se.last.is_empty() { format!("exit code {}", code.unwrap_or(-1)) } else { se.last };
                finish(RunStatus::Error, code, msg, so.head, se.head)
            }
        }
        Some(Err(e)) => finish(RunStatus::Error, None, e.to_string(), so.head, se.head),
        // A saída até aqui vai junto: é ela que diz onde o script travou.
        None => finish(RunStatus::Timeout, None, format!("timeout after {}s", timeout.as_secs()), so.head, se.head),
    }
}

fn truncate(mut s: String) -> String {
    if s.len() > HISTORY_OUTPUT_LIMIT {
        let mut cut = HISTORY_OUTPUT_LIMIT;
        while !s.is_char_boundary(cut) {
            cut -= 1;
        }
        s.truncate(cut);
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task(path: &str, args: &[&str]) -> Task {
        Task {
            id: "t".into(),
            name: "t".into(),
            cron_expression: "* * * * *".into(),
            script_path: path.into(),
            script_kind: ScriptKind::from_path(path),
            arguments: args.iter().map(|s| s.to_string()).collect(),
            working_directory: None,
            description: String::new(),
            enabled: true,
            timeout_secs: 5,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        }
    }

    #[test]
    fn linha_do_cmd_sobrevive_a_regra_das_aspas() {
        assert_eq!(bat_line(&task(r"C:\My Scripts\x.bat", &["a b", "c"])), r#"/s /c ""C:\My Scripts\x.bat" "a b" c""#);
        assert_eq!(bat_line(&task(r"C:\Arquivos (x86)\x.bat", &[])), r#"/s /c ""C:\Arquivos (x86)\x.bat"""#);
        assert_eq!(bat_line(&task(r"C:\x.bat", &["a&b", "%OS%", r#"--n="já tem""#])), r#"/s /c ""C:\x.bat" "a&b" %OS% --n="já tem""#.to_string() + "\"");
    }

    #[test]
    fn ps1_usa_file_e_bypass() {
        let (p, a) = command_for(&task(r"C:\s.ps1", &[]));
        assert_eq!(p, "powershell.exe");
        assert_eq!(a.last().unwrap(), r"C:\s.ps1");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn captura_saida_status_e_timeout() {
        struct Collect(std::sync::Mutex<Vec<String>>);
        impl RunObserver for Collect {
            fn output(&self, _: &Task, _: Stream, line: &str) {
                self.0.lock().unwrap().push(line.into());
            }
        }
        let obs = Collect(Default::default());
        let ok = run(&task("/bin/echo", &["olá"]), &obs).await;
        assert_eq!(ok.status, RunStatus::Success);
        assert_eq!(obs.0.lock().unwrap().as_slice(), ["olá"]);

        let fail = run(&task("/bin/false", &[]), &NoopObserver).await;
        assert_eq!(fail.status, RunStatus::Error);

        let mut slow = task("/bin/sleep", &["5"]);
        slow.timeout_secs = 1;
        assert_eq!(run(&slow, &NoopObserver).await.status, RunStatus::Timeout);
    }

    #[derive(Default)]
    struct Lines(std::sync::Mutex<Vec<String>>);
    impl RunObserver for Lines {
        fn output(&self, _: &Task, _: Stream, line: &str) {
            self.0.lock().unwrap().push(line.into());
        }
    }

    #[cfg(unix)]
    fn script(dir: &std::path::Path, body: &str) -> String {
        use std::os::unix::fs::PermissionsExt;
        let p = dir.join("s.sh");
        std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p.display().to_string()
    }

    /// Antes: a leitura parava em "Informa" e o que vinha depois se perdia.
    #[cfg(unix)]
    #[tokio::test]
    async fn saida_fora_de_utf8_nao_encerra_a_leitura() {
        let d = tempfile::tempdir().unwrap();
        // "Informação" em CP850.
        let p = script(d.path(), r"printf 'Informa\207\306o\nfim\n'");
        let obs = Lines::default();
        let r = run(&task(&p, &[]), &obs).await;
        assert_eq!((r.status, r.message.as_str()), (RunStatus::Success, "fim"));
        assert_eq!(obs.0.lock().unwrap().len(), 2);
    }

    /// Antes: o neto continuava vivo depois do tempo limite.
    #[cfg(unix)]
    #[tokio::test]
    async fn tempo_limite_encerra_o_que_o_script_abriu() {
        let d = tempfile::tempdir().unwrap();
        let mark = d.path().join("vivo");
        let p = script(d.path(), &format!("echo antes\n(sleep 2; touch {}) &\nwait", mark.display()));
        let mut t = task(&p, &[]);
        t.timeout_secs = 1;
        let r = run(&t, &NoopObserver).await;
        assert_eq!((r.status, r.stdout.as_str()), (RunStatus::Timeout, "antes\n"), "a saída até o limite fica no histórico");
        tokio::time::sleep(Duration::from_millis(1800)).await;
        assert!(!mark.exists());
    }

    /// Antes: `start servidor` segurava o pipe e a tarefa virava "tempo esgotado".
    #[cfg(unix)]
    #[tokio::test]
    async fn programa_deixado_aberto_nao_prende_a_tarefa_nem_e_morto() {
        let d = tempfile::tempdir().unwrap();
        let mark = d.path().join("vivo");
        let p = script(d.path(), &format!("(sleep 3; touch {}) &\necho pronto", mark.display()));
        let r = run(&task(&p, &[]), &NoopObserver).await;
        assert_eq!((r.status, r.message.as_str()), (RunStatus::Success, "pronto"));
        tokio::time::sleep(Duration::from_millis(1700)).await;
        assert!(mark.exists());
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn bat_em_pasta_com_espaco_e_parenteses_recebe_os_argumentos() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path().join("Meus Scripts (x86)");
        std::fs::create_dir(&dir).unwrap();
        let bat = dir.join("t.bat");
        std::fs::write(&bat, "@echo off\r\necho 1=%1\r\necho 2=%2\r\necho 3=%3\r\n").unwrap();
        let obs = Lines::default();
        let r = run(&task(&bat.display().to_string(), &["a b", "c&d", "e"]), &obs).await;
        assert_eq!(r.status, RunStatus::Success, "{r:?}");
        assert_eq!(obs.0.lock().unwrap().as_slice(), ["1=\"a b\"", "2=\"c&d\"", "3=e"]);
        let r = run(&task(&bat.display().to_string(), &[]), &NoopObserver).await;
        assert_eq!(r.status, RunStatus::Success, "só o caminho, com parênteses: {r:?}");
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn tempo_limite_encerra_o_que_o_bat_abriu() {
        let d = tempfile::tempdir().unwrap();
        let mark = d.path().join("vivo.txt");
        let inner = d.path().join("dentro.bat");
        std::fs::write(&inner, format!("@echo off\r\nping -n 4 127.0.0.1 >nul\r\necho x> \"{}\"\r\n", mark.display())).unwrap();
        let bat = d.path().join("fora.bat");
        std::fs::write(&bat, format!("@echo off\r\ncmd /c \"{}\"\r\n", inner.display())).unwrap();
        let mut t = task(&bat.display().to_string(), &[]);
        t.timeout_secs = 1;
        assert_eq!(run(&t, &NoopObserver).await.status, RunStatus::Timeout);
        tokio::time::sleep(Duration::from_secs(5)).await;
        assert!(!mark.exists());
    }

    #[cfg(windows)]
    #[test]
    fn texto_oem_vira_unicode() {
        // Bytes baixos são iguais em toda página OEM; o alto só não pode sumir.
        let s = decode(b"Informa\x87\xc6o");
        assert!(s.starts_with("Informa") && s.ends_with('o') && s.chars().count() == 10, "{s}");
    }
}
