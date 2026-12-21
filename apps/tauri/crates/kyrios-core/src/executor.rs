//! Execução de tarefas.
//!
//! Regras herdadas de bugs reais do Electron:
//! - processo em fluxo (`spawn`), não `execFile`: o log ao vivo depende disso;
//! - argumentos sempre como lista, nunca com aspas manuais — `.bat`/`.cmd`
//!   recebiam `\"C:\path\"` escapado e não rodavam.

use std::process::Stdio;
use std::time::{Duration, Instant};

use chrono::Utc;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;

use crate::model::{HistoryEntry, RunStatus, ScriptKind, Task};

/// Até quanto da saída vai para o histórico (o log ao vivo recebe tudo).
const HISTORY_OUTPUT_LIMIT: usize = 4000;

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
/// testável sem criar processo.
pub fn command_for(task: &Task) -> (String, Vec<String>) {
    let mut args = Vec::new();
    let program = match task.script_kind {
        ScriptKind::Ps1 => {
            args.extend(["-ExecutionPolicy", "Bypass", "-NoProfile", "-NonInteractive", "-File"].map(String::from));
            args.push(task.script_path.clone());
            "powershell.exe".to_string()
        }
        ScriptKind::Bat => {
            args.push("/c".into());
            args.push(task.script_path.clone());
            "cmd.exe".to_string()
        }
        ScriptKind::Exe => task.script_path.clone(),
    };
    args.extend(task.arguments.iter().cloned());
    (program, args)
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
    let mut cmd = Command::new(&program);
    cmd.args(&args).stdout(Stdio::piped()).stderr(Stdio::piped()).stdin(Stdio::null()).kill_on_drop(true);
    if let Some(dir) = task.working_directory.as_deref().filter(|d| std::path::Path::new(d).is_dir()) {
        cmd.current_dir(dir);
    }
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return finish(RunStatus::Error, None, e.to_string(), String::new(), String::new()),
    };

    let out = child.stdout.take().map(BufReader::new);
    let err = child.stderr.take().map(BufReader::new);
    let pump = async {
        let (mut so, mut se) = (String::new(), String::new());
        let mut out_lines = out.map(|r| r.lines());
        let mut err_lines = err.map(|r| r.lines());
        loop {
            tokio::select! {
                line = async { match out_lines.as_mut() { Some(l) => l.next_line().await, None => std::future::pending().await } } => match line {
                    Ok(Some(l)) => { observer.output(task, Stream::Stdout, &l); so.push_str(&l); so.push('\n'); }
                    _ => out_lines = None,
                },
                line = async { match err_lines.as_mut() { Some(l) => l.next_line().await, None => std::future::pending().await } } => match line {
                    Ok(Some(l)) => { observer.output(task, Stream::Stderr, &l); se.push_str(&l); se.push('\n'); }
                    _ => err_lines = None,
                },
            }
            if out_lines.is_none() && err_lines.is_none() {
                break;
            }
        }
        (so, se)
    };

    let timeout = Duration::from_secs(task.timeout_secs.max(1) as u64);
    match tokio::time::timeout(timeout, async {
        let (so, se) = pump.await;
        (child.wait().await, so, se)
    })
    .await
    {
        Ok((Ok(status), so, se)) => {
            let code = status.code();
            if status.success() {
                let msg = so.trim().lines().last().unwrap_or("completed").to_string();
                finish(RunStatus::Success, code, msg, so, se)
            } else {
                let msg = se.trim().lines().last().map(String::from).unwrap_or_else(|| format!("exit code {}", code.unwrap_or(-1)));
                finish(RunStatus::Error, code, msg, so, se)
            }
        }
        Ok((Err(e), so, se)) => finish(RunStatus::Error, None, e.to_string(), so, se),
        // `kill_on_drop` derruba o processo quando o futuro é descartado.
        Err(_) => finish(RunStatus::Timeout, None, format!("timeout after {}s", timeout.as_secs()), String::new(), String::new()),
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
    fn bat_recebe_argumentos_crus_em_lista() {
        let (p, a) = command_for(&task(r"C:\My Scripts\x.bat", &["a b", "c"]));
        assert_eq!(p, "cmd.exe");
        assert_eq!(a, vec!["/c", r"C:\My Scripts\x.bat", "a b", "c"]);
        assert!(a.iter().all(|s| !s.contains('"')));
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
}
