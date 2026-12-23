//! A CLI dos dois lados do canal local.
//!
//! [`run`] é o processo de quem digitou: lê e grava os arquivos DELE e manda
//! os argumentos. [`Caller`] é o serviço, que roda o mesmo [`crate::run`] com
//! a conta que o Windows informou e devolve a saída em quadros, um JSON por
//! linha: `{"out"}`, `{"err"}`, `{"file"}` (conteúdo do `--output`) e, no fim,
//! `{"exit"}`. Sem o último, a conversa caiu no meio.

use std::io::Write;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};

use crate::i18n::t;
use crate::{exit, parse, read_file, report, CliError, CliResult, Ctx, Lang, Out};

pub const PATH: &str = "/local/cli";
/// Saída parada na fila porque o cliente não lê. Passou disto, o comando para:
/// a memória é do serviço.
const MAX_QUEUED: usize = 64 * 1024 * 1024;

#[derive(Debug, Serialize, Deserialize)]
pub struct Request {
    pub args: Vec<String>,
    pub lang: Lang,
    /// Conteúdo de `--from-file`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Frame {
    Out(String),
    Err(String),
    File(String),
    Exit(i32),
}

// ---- Serviço ----

#[derive(Clone)]
struct Frames {
    tx: UnboundedSender<Vec<u8>>,
    queued: Arc<AtomicUsize>,
}

impl Frames {
    fn send(&self, f: &Frame) -> std::io::Result<()> {
        let mut line = serde_json::to_vec(f)?;
        line.push(b'\n');
        // O que já estava na fila é que conta: um quadro grande sozinho passa.
        if self.queued.fetch_add(line.len(), Ordering::Relaxed) > MAX_QUEUED {
            return Err(std::io::ErrorKind::BrokenPipe.into());
        }
        self.tx.send(line).map_err(|_| std::io::ErrorKind::BrokenPipe.into())
    }
}

/// Quem pediu, visto de dentro do serviço.
pub struct Caller {
    frames: Frames,
    input: Option<String>,
}

impl Caller {
    pub(crate) async fn gone(&self) {
        self.frames.tx.closed().await
    }
    pub(crate) fn input(&self, lang: Lang) -> CliResult<String> {
        self.input.clone().ok_or_else(|| CliError::new(exit::USAGE, "cli.readFile", t(lang, "err.readFile", &["--from-file", "?"])))
    }
    pub(crate) fn save(&self, body: String) -> std::io::Result<()> {
        self.frames.send(&Frame::File(body))
    }
}

/// Junta até o `flush`: um quadro por linha escrita, não por pedaço do `write!`.
struct Writer {
    frames: Frames,
    err: bool,
    buf: Vec<u8>,
}

impl Write for Writer {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.buf.extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        if self.buf.is_empty() {
            return Ok(());
        }
        let text = String::from_utf8_lossy(&std::mem::take(&mut self.buf)).into_owned();
        self.frames.send(&if self.err { Frame::Err(text) } else { Frame::Out(text) })
    }
}

/// Os quadros, na ordem. Cada linha retirada libera espaço na fila.
pub struct Output {
    rx: UnboundedReceiver<Vec<u8>>,
    queued: Arc<AtomicUsize>,
}

impl Output {
    pub async fn next(&mut self) -> Option<Vec<u8>> {
        let line = self.rx.recv().await?;
        self.queued.fetch_sub(line.len(), Ordering::Relaxed);
        Some(line)
    }
}

/// Roda o comando em segundo plano. Quem larga o [`Output`] encerra os que
/// ficam acompanhando; o que já está gravando termina.
pub fn serve(req: Request, mut ctx: Ctx) -> Output {
    let (tx, rx) = unbounded_channel();
    let queued = Arc::new(AtomicUsize::new(0));
    let frames = Frames { tx, queued: queued.clone() };
    ctx.lang = req.lang;
    ctx.remote = Some(Caller { frames: frames.clone(), input: req.input });
    tokio::spawn(async move {
        let writer = |err| Writer { frames: frames.clone(), err, buf: vec![] };
        let (mut out, mut err) = (writer(false), writer(true));
        let code = crate::run(req.args, &ctx, &mut out, &mut err).await;
        let _ = out.flush().and_then(|_| err.flush()).and_then(|_| frames.send(&Frame::Exit(code)));
    });
    Output { rx, queued }
}

// ---- Quem digitou ----

pub async fn run(client: &kyrios_local::Client, args: Vec<String>, lang: Lang, out: &mut (dyn Write + Send), err: &mut (dyn Write + Send)) -> i32 {
    // Os argumentos são conferidos aqui para saber quais arquivos são dele; o
    // serviço confere de novo.
    let cli = match parse(&args, out, err) {
        Ok(c) => c,
        Err(code) => return code,
    };
    let shown = cli.lang.unwrap_or(lang);
    let mut o = Out { w: out, json: cli.json, lang: shown };
    let (from, to) = cli.cmd.files();
    let input = match from.map(|p| read_file(shown, p)).transpose() {
        Ok(i) => i,
        Err(e) => return report(&mut o, err, e),
    };
    match exchange(client, &Request { args, lang, input }, to, &mut o, err).await {
        Ok(code) => code,
        Err(e) => report(&mut o, err, e),
    }
}

fn channel(o: &Out<'_>, e: kyrios_local::Error) -> CliError {
    match e {
        kyrios_local::Error::Offline(_) => CliError::new(exit::ERROR, e.code(), e.to_string()),
        kyrios_local::Error::Broken(_) => lost(o),
    }
}

fn lost(o: &Out<'_>) -> CliError {
    CliError::new(exit::ERROR, "service.connectionLost", o.t("err.connectionLost", &[]))
}

async fn exchange(client: &kyrios_local::Client, req: &Request, to: Option<&std::path::Path>, o: &mut Out<'_>, err: &mut (dyn Write + Send)) -> CliResult<i32> {
    let (status, mut body) = client.open("POST", PATH, Some(&json!(req))).await.map_err(|e| channel(o, e))?;
    let mut buf: Vec<u8> = vec![];
    while let Some(chunk) = body.next().await.map_err(|e| channel(o, e))? {
        buf.extend_from_slice(&chunk);
        if status != 200 {
            continue;
        }
        while let Some(end) = buf.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = buf.drain(..=end).collect();
            match serde_json::from_slice(&line).map_err(|_| lost(o))? {
                Frame::Out(s) => {
                    write!(o.w, "{s}")?;
                    o.w.flush()?;
                }
                Frame::Err(s) => write!(err, "{s}")?,
                // Só com `--output` nestes argumentos, e só para esse caminho.
                Frame::File(s) => std::fs::write(to.ok_or_else(|| lost(o))?, s)?,
                Frame::Exit(code) => return Ok(code),
            }
        }
    }
    if status == 200 {
        return Err(lost(o));
    }
    let v: serde_json::Value = serde_json::from_slice(&buf).unwrap_or_default();
    let s = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or_default().to_string();
    let code = Some(s("code")).filter(|c| !c.is_empty()).unwrap_or_else(|| format!("service.http{status}"));
    Err(CliError::new(exit::ERROR, &code, s("message")))
}
