//! CLI do Kyrios Chronos (`kyrios-chronos-service cli ...`).
//!
//! Lógica toda aqui, sem Tauri e sem processo próprio: o binário do serviço
//! só decide onde rodar. Com o serviço de pé, o comando roda DENTRO dele, pelo
//! canal local ([`remote`]): quem usa a CLI não precisa de acesso ao banco, e a
//! auditoria leva a conta que o Windows informa. Sem serviço, abre o banco aqui.
//! Os testes chamam [`run`] com um banco temporário e leem a saída.
//!
//! Regras que valem para todo comando:
//! - a CLI **nunca executa** tarefa, backup, sincronismo ou retenção nem toma o
//!   lease: "executar" grava um pedido (`kyrios_core::requests`) que o dono do
//!   lease consome;
//! - toda mutação vai para a auditoria com `via=cli` e o usuário do sistema;
//! - senha nunca aparece, nem em `--json` (os tipos do núcleo já não a
//!   serializam e [`scrub`] remove qualquer campo `password` que sobrar);
//! - códigos de saída estáveis ([`exit`]).

use std::io::Write;
use std::path::PathBuf;
use std::time::Duration;

use clap::{Args, Parser, Subcommand, ValueEnum};
use kyrios_core::local_access::Rights;
use libsql::Connection;
use serde_json::{json, Value};

pub mod i18n;
mod access;
mod live;
pub mod remote;
mod reports;
mod resources;

pub use i18n::Lang;
use i18n::t;
use resources::Kind;

/// Códigos de saída. Estáveis: scripts dependem deles.
pub mod exit {
    pub const OK: i32 = 0;
    /// Erro inesperado (banco, disco...).
    pub const ERROR: i32 = 1;
    /// Uso inválido: argumento, JSON de entrada ou dados recusados pela validação.
    pub const USAGE: i32 = 2;
    /// Tarefa/perfil/execução inexistente.
    pub const NOT_FOUND: i32 = 3;
    /// Recusado: sem permissão, sem agendador vivo, alvo já rodando,
    /// remoção sem `--yes`, regra do núcleo (destino dentro da origem...).
    pub const REFUSED: i32 = 4;
    /// `run --wait`: a execução terminou, mas sem sucesso (erro, parcial, timeout).
    pub const RUN_FAILED: i32 = 5;
    /// `run --wait`: o tempo de espera acabou antes do fim.
    pub const TIMEOUT: i32 = 6;
}

/// Erro da CLI: código de saída, código estável (`--json`) e texto.
#[derive(Debug)]
pub struct CliError {
    pub exit: i32,
    pub code: String,
    pub message: String,
    /// Contexto para `--json` (ex.: o pedido de `run --wait` que falhou).
    pub data: Option<Value>,
}

impl CliError {
    pub fn new(exit: i32, code: &str, message: String) -> Self {
        Self { exit, code: code.into(), message, data: None }
    }
    pub fn with_data<T: serde::Serialize>(mut self, v: &T) -> Self {
        self.data = serde_json::to_value(v).ok().map(scrub);
        self
    }
    pub fn core(e: kyrios_core::Error) -> Self {
        use kyrios_core::Error as E;
        let exit = match &e {
            E::TaskNotFound(_) | E::BackupProfileNotFound(_) | E::SyncProfileNotFound(_) | E::RetentionProfileNotFound(_) => exit::NOT_FOUND,
            E::Validation(_) | E::InvalidCron(_) | E::Json(_) => exit::USAGE,
            E::Sync(_) | E::Retention(_) | E::Files(_) | E::Services(_) | E::Network(_) => exit::REFUSED,
            _ => exit::ERROR,
        };
        Self::new(exit, e.code(), e.to_string())
    }
}

impl From<kyrios_core::Error> for CliError {
    fn from(e: kyrios_core::Error) -> Self {
        Self::core(e)
    }
}

impl From<std::io::Error> for CliError {
    fn from(e: std::io::Error) -> Self {
        Self::new(exit::ERROR, "error.io", e.to_string())
    }
}

pub type CliResult<T = ()> = Result<T, CliError>;

/// O que o comando precisa do mundo. O binário monta com o banco e a pasta
/// de logs reais; os testes, com temporários.
pub struct Ctx {
    pub conn: Connection,
    pub log_dir: PathBuf,
    /// Usuário do sistema, para a auditoria (`DOMÍNIO\usuário` no Windows).
    pub user: String,
    pub lang: Lang,
    pub nssm: Option<PathBuf>,
    /// Intervalo de consulta de `watch`, `logs --follow` e `run --wait`.
    pub poll: Duration,
    /// O que esta conta pode. Quem abriu o banco direto pode tudo.
    pub rights: Rights,
    /// Rodando dentro do serviço para outro processo.
    pub remote: Option<remote::Caller>,
}

impl Ctx {
    /// Usuário do processo pelas variáveis do sistema. Só com o banco aberto
    /// direto, e só como rótulo da auditoria: quem chegou aqui já tem o
    /// arquivo. Pelo serviço, a conta vem do Windows.
    pub fn system_user(get: impl Fn(&str) -> Option<String>) -> String {
        let user = get("USERNAME").or_else(|| get("USER")).unwrap_or_else(|| "?".into());
        match get("USERDOMAIN").filter(|d| !d.is_empty()) {
            Some(d) if cfg!(windows) => format!("{d}\\{user}"),
            _ => user,
        }
    }

    pub(crate) fn can(&self, screen: &str, action: &str) -> bool {
        self.rights.can(&format!("{screen}:{action}"))
    }

    /// Recusa por escopo também é rastro: alguém tentando o que não pode.
    pub(crate) fn need(&self, o: &Out<'_>, screen: &str, action: &str) -> CliResult {
        if self.can(screen, action) {
            return Ok(());
        }
        let scope = format!("{screen}:{action}");
        audit(self, "cli.forbidden", json!({ "scope": scope }), "denied");
        Err(CliError::new(exit::REFUSED, "cli.forbidden", o.t("err.forbidden", &[&self.user, &scope])))
    }

    /// Espera entre consultas. Quem pediu foi embora? Para aqui: um `watch`
    /// ou `logs --follow` sem ninguém lendo ficaria rodando no serviço.
    pub(crate) async fn pause(&self) -> CliResult {
        match &self.remote {
            None => tokio::time::sleep(self.poll).await,
            Some(c) => tokio::select! {
                _ = tokio::time::sleep(self.poll) => {}
                _ = c.gone() => return Err(CliError::new(exit::ERROR, "cli.disconnected", String::new())),
            },
        }
        Ok(())
    }
}

#[derive(Parser, Debug)]
#[command(name = "kyrios-chronos-service cli", about = "Linha de comando do Kyrios Chronos (relatórios, acompanhamento e automação).", disable_version_flag = true)]
struct Cli {
    /// Saída em JSON (máquina). Erros também saem em JSON, na saída padrão.
    #[arg(long, global = true)]
    json: bool,
    /// Idioma da saída humana (padrão: KYRIOS_LANG/LANG, senão pt-BR).
    #[arg(long, global = true, value_enum)]
    lang: Option<Lang>,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand, Debug)]
enum Cmd {
    /// Resumo do painel: tarefas, execuções de hoje, perfis, agendador.
    Summary,
    /// Tarefas agendadas.
    Tasks(Resource),
    /// Perfis de backup.
    Backups(Resource),
    /// Perfis de sincronismo.
    Syncs(Resource),
    /// Perfis de retenção.
    Retention(Resource),
    /// Serviços NSSM (somente leitura: alterar exige elevação; use a janela).
    Services {
        #[command(subcommand)]
        action: ServiceAction,
    },
    /// Histórico de execuções com filtros; exporta em CSV ou JSON.
    History(HistoryArgs),
    /// Logs em JSON-lines da pasta de dados (aplicativo, erros, auditoria).
    Logs(LogsArgs),
    /// Execuções ao vivo (em andamento e terminadas há pouco).
    Runs,
    /// Acompanha as execuções em andamento, ou a saída de uma execução.
    Watch(WatchArgs),
    /// Quem detém o lease do agendador e os pedidos pendentes.
    Scheduler,
    /// Pedidos de "executar agora" feitos pela CLI.
    Requests {
        #[arg(long, default_value_t = 20)]
        limit: u32,
    },
    /// Contas do Windows que usam o serviço sem acesso à pasta de dados (administrador).
    Access {
        #[command(subcommand)]
        action: access::Action,
    },
}

impl Cmd {
    /// Arquivos do comando, que são de quem o digitou: (entrada, saída).
    fn files(&self) -> (Option<&std::path::Path>, Option<&std::path::Path>) {
        match self {
            Cmd::Tasks(r) | Cmd::Backups(r) | Cmd::Syncs(r) | Cmd::Retention(r) => match &r.action {
                Action::Create { from_file } | Action::Update { from_file, .. } => (Some(from_file), None),
                Action::List { export } => (None, export.output.as_deref()),
                _ => (None, None),
            },
            Cmd::History(a) => (None, a.export.output.as_deref()),
            Cmd::Logs(a) if !a.follow => (None, a.export.output.as_deref()),
            _ => (None, None),
        }
    }
}

#[derive(Args, Debug)]
struct Resource {
    #[command(subcommand)]
    action: Action,
}

#[derive(Args, Debug, Default)]
struct Export {
    /// CSV em vez de tabela (fórmulas neutralizadas).
    #[arg(long)]
    csv: bool,
    /// Grava no arquivo em vez da saída padrão.
    #[arg(short, long)]
    output: Option<PathBuf>,
}

#[derive(Subcommand, Debug)]
enum Action {
    /// Lista todos.
    List {
        #[command(flatten)]
        export: Export,
    },
    /// Mostra um (por ID ou nome exato).
    Show { target: String },
    Enable { target: String },
    Disable { target: String },
    /// Pede ao agendador (serviço ou janela) que execute agora.
    Run {
        target: String,
        /// Espera terminar; o código de saída diz o resultado.
        #[arg(long)]
        wait: bool,
        /// Mostra a saída ao vivo enquanto espera (implica --wait).
        #[arg(long)]
        follow: bool,
        /// Segundos de espera com --wait.
        #[arg(long, default_value_t = 6 * 3600)]
        timeout: u64,
    },
    /// Cria a partir de um JSON (mesmo formato da tela; `-` = entrada padrão).
    Create {
        #[arg(long)]
        from_file: PathBuf,
    },
    /// Substitui a configuração a partir de um JSON (`-` = entrada padrão).
    Update {
        target: String,
        #[arg(long)]
        from_file: PathBuf,
    },
    /// Remove (definitivo: exige --yes).
    Delete {
        target: String,
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Subcommand, Debug)]
enum ServiceAction {
    List,
    Show { name: String },
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, ValueEnum)]
enum HistKind {
    Tasks,
    Backups,
    Syncs,
    Retention,
}

#[derive(Args, Debug)]
struct HistoryArgs {
    /// Tipo (repetível). Padrão: todos.
    #[arg(long = "kind", value_enum)]
    kinds: Vec<HistKind>,
    /// Desde (AAAA-MM-DD, hora local, ou RFC 3339).
    #[arg(long)]
    since: Option<String>,
    /// Até (inclusive; AAAA-MM-DD ou RFC 3339).
    #[arg(long)]
    until: Option<String>,
    /// Status exato (success, error, timeout, partial, busy).
    #[arg(long)]
    status: Option<String>,
    /// ID ou nome do alvo (tarefa ou perfil).
    #[arg(long)]
    target: Option<String>,
    #[arg(long, default_value_t = 100)]
    limit: usize,
    #[command(flatten)]
    export: Export,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, ValueEnum)]
enum LogKindArg {
    App,
    Errors,
    Audit,
}

#[derive(Args, Debug)]
struct LogsArgs {
    #[arg(long, value_enum, default_value_t = LogKindArg::App)]
    kind: LogKindArg,
    #[arg(long, default_value_t = 1)]
    days: u32,
    #[arg(long, default_value_t = 200)]
    limit: usize,
    /// Continua mostrando as linhas novas (Ctrl+C para).
    #[arg(short, long)]
    follow: bool,
    #[command(flatten)]
    export: Export,
    /// Para os testes: quantas consultas o --follow faz antes de sair.
    #[arg(long, hide = true)]
    iterations: Option<u32>,
}

#[derive(Args, Debug)]
struct WatchArgs {
    /// ID de uma execução (de `runs`) para seguir a saída dela.
    run_id: Option<String>,
    /// Para os testes: quantas consultas antes de sair.
    #[arg(long, hide = true)]
    iterations: Option<u32>,
}

/// Saída de um comando: humano ou JSON, no idioma do contexto.
pub(crate) struct Out<'a> {
    pub w: &'a mut (dyn Write + Send),
    pub json: bool,
    pub lang: Lang,
}

impl Out<'_> {
    pub fn t(&self, key: &str, args: &[&str]) -> String {
        t(self.lang, key, args)
    }
    pub fn line(&mut self, s: &str) -> CliResult {
        writeln!(self.w, "{s}")?;
        self.w.flush()?;
        Ok(())
    }
    /// JSON de um comando que responde uma vez (bonito).
    pub fn value(&mut self, v: Value) -> CliResult {
        let v = scrub(v);
        self.line(&serde_json::to_string_pretty(&v).map_err(|e| CliError::new(exit::ERROR, "error.json", e.to_string()))?)
    }
    /// Uma linha JSON por evento (`watch`, `logs --follow`).
    pub fn event(&mut self, v: Value) -> CliResult {
        let v = scrub(v);
        self.line(&serde_json::to_string(&v).map_err(|e| CliError::new(exit::ERROR, "error.json", e.to_string()))?)
    }
    pub fn table(&mut self, headers: &[&str], rows: &[Vec<String>]) -> CliResult {
        if rows.is_empty() {
            let e = self.t("empty", &[]);
            return self.line(&e);
        }
        let heads: Vec<String> = headers.iter().map(|h| self.t(h, &[])).collect();
        let mut width: Vec<usize> = heads.iter().map(|h| h.chars().count()).collect();
        for r in rows {
            for (i, c) in r.iter().enumerate() {
                width[i] = width[i].max(c.chars().count());
            }
        }
        let fmt = |cells: &[String]| {
            cells.iter().enumerate().map(|(i, c)| if i + 1 == cells.len() { c.clone() } else { format!("{c}{}", " ".repeat(width[i] - c.chars().count())) }).collect::<Vec<_>>().join("  ")
        };
        let h = fmt(&heads);
        self.line(h.trim_end())?;
        for r in rows {
            let l = fmt(r);
            self.line(l.trim_end())?;
        }
        Ok(())
    }
}

/// Remove todo campo `password` que sobrar no JSON, em qualquer nível.
/// Os tipos do núcleo já não o serializam; isto garante o mesmo para tipos
/// futuros sem depender de alguém lembrar.
pub fn scrub(v: Value) -> Value {
    match v {
        Value::Object(m) => Value::Object(m.into_iter().filter(|(k, _)| !k.eq_ignore_ascii_case("password")).map(|(k, v)| (k, scrub(v))).collect()),
        Value::Array(a) => Value::Array(a.into_iter().map(scrub).collect()),
        v => v,
    }
}

/// Auditoria como a do painel web (`via=web`), com `via=cli`. Nunca o corpo
/// da entrada: pode levar senha.
pub(crate) fn audit(ctx: &Ctx, action: &str, detail: Value, result: &str) {
    tracing::info!(target: "audit", action, actor = %ctx.user, via = "cli", result, detail = %detail, "cli");
}

/// Ponto de entrada: `args` sem o nome do programa nem o `cli`. Devolve o
/// código de saída.
pub async fn run<I, S>(args: I, ctx: &Ctx, out: &mut (dyn Write + Send), err: &mut (dyn Write + Send)) -> i32
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    let args: Vec<String> = args.into_iter().map(Into::into).collect();
    let cli = match parse(&args, out, err) {
        Ok(c) => c,
        Err(code) => return code,
    };
    let mut o = Out { w: out, json: cli.json, lang: cli.lang.unwrap_or(ctx.lang) };
    match dispatch(cli.cmd, ctx, &mut o).await {
        Ok(()) => exit::OK,
        Err(e) => report(&mut o, err, e),
    }
}

/// Ajuda e erro de uso saem daqui, já escritos; `Err` é o código de saída.
fn parse(args: &[String], out: &mut (dyn Write + Send), err: &mut (dyn Write + Send)) -> Result<Cli, i32> {
    let wants_json = args.iter().any(|a| a == "--json");
    match Cli::try_parse_from(std::iter::once("kyrios-chronos-service cli").chain(args.iter().map(String::as_str))) {
        Ok(c) => Ok(c),
        Err(e) => {
            use clap::error::ErrorKind;
            if matches!(e.kind(), ErrorKind::DisplayHelp | ErrorKind::DisplayVersion | ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand) {
                let _ = write!(out, "{}", e.render());
                return Err(if e.kind() == ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand { exit::USAGE } else { exit::OK });
            }
            if wants_json {
                let _ = writeln!(out, "{}", json!({ "error": { "code": "cli.usage", "message": e.render().to_string() } }));
            } else {
                let _ = write!(err, "{}", e.render());
            }
            Err(exit::USAGE)
        }
    }
}

fn report(o: &mut Out<'_>, err: &mut (dyn Write + Send), e: CliError) -> i32 {
    if o.json {
        let mut v = json!({ "error": { "code": e.code, "message": e.message, "exit": e.exit } });
        if let Some(d) = e.data {
            v["data"] = d;
        }
        let _ = writeln!(o.w, "{v}");
    } else {
        let _ = writeln!(err, "{} ({}): {}", o.t("err.prefix", &[]), e.code, e.message);
    }
    e.exit
}

async fn dispatch(cmd: Cmd, ctx: &Ctx, o: &mut Out<'_>) -> CliResult {
    // Conta que ninguém liberou não vê nem o estado do agendador.
    if ctx.rights.scopes.is_empty() {
        audit(ctx, "cli.forbidden", Value::Null, "denied");
        return Err(CliError::new(exit::REFUSED, "cli.notAllowed", o.t("err.notAllowed", &[&ctx.user])));
    }
    match cmd {
        Cmd::Summary => reports::summary(ctx, o).await,
        Cmd::Tasks(r) => resource(Kind::Task, r.action, ctx, o).await,
        Cmd::Backups(r) => resource(Kind::Backup, r.action, ctx, o).await,
        Cmd::Syncs(r) => resource(Kind::Sync, r.action, ctx, o).await,
        Cmd::Retention(r) => resource(Kind::Retention, r.action, ctx, o).await,
        Cmd::Services { action } => match action {
            ServiceAction::List => resources::services(ctx, o, None).await,
            ServiceAction::Show { name } => resources::services(ctx, o, Some(name)).await,
        },
        Cmd::History(a) => reports::history(ctx, o, a).await,
        Cmd::Logs(a) => live::logs(ctx, o, a).await,
        Cmd::Runs => live::runs(ctx, o).await,
        Cmd::Watch(a) => live::watch(ctx, o, a).await,
        Cmd::Scheduler => live::scheduler(ctx, o).await,
        Cmd::Requests { limit } => live::requests(ctx, o, limit).await,
        Cmd::Access { action } => access::run(ctx, o, action).await,
    }
}

async fn resource(kind: Kind, action: Action, ctx: &Ctx, o: &mut Out<'_>) -> CliResult {
    let scope = match &action {
        Action::List { .. } | Action::Show { .. } => "view",
        Action::Enable { .. } | Action::Disable { .. } | Action::Create { .. } | Action::Update { .. } => "write",
        Action::Run { .. } => "run",
        Action::Delete { .. } => "delete",
    };
    ctx.need(o, kind.screen(), scope)?;
    match action {
        Action::List { export } => resources::list(kind, ctx, o, export).await,
        Action::Show { target } => resources::show(kind, ctx, o, &target).await,
        Action::Enable { target } => resources::set_enabled(kind, ctx, o, &target, true).await,
        Action::Disable { target } => resources::set_enabled(kind, ctx, o, &target, false).await,
        Action::Run { target, wait, follow, timeout } => live::run_now(kind, ctx, o, &target, wait || follow, follow, Duration::from_secs(timeout)).await,
        Action::Create { from_file } => resources::create(kind, ctx, o, &from_file).await,
        Action::Update { target, from_file } => resources::update(kind, ctx, o, &target, &from_file).await,
        Action::Delete { target, yes } => resources::delete(kind, ctx, o, &target, yes).await,
    }
}

/// Texto, CSV ou JSON para a saída padrão ou para `--output`.
pub(crate) fn emit_export(ctx: &Ctx, o: &mut Out<'_>, export: &Export, body: String) -> CliResult {
    match &export.output {
        Some(path) => {
            match &ctx.remote {
                // Quem grava é o processo de quem pediu: aqui seria o SYSTEM
                // escrevendo no caminho que uma conta comum mandou.
                Some(c) => c.save(body)?,
                None => std::fs::write(path, body)?,
            }
            if !o.json {
                let msg = o.t("done.exported", &[&path.display().to_string()]);
                o.line(&msg)?;
            }
            Ok(())
        }
        None => {
            write!(o.w, "{body}")?;
            o.w.flush()?;
            Ok(())
        }
    }
}

pub(crate) fn csv(headers: &[&str], rows: &[Vec<String>]) -> String {
    use kyrios_core::logs::csv_cell;
    let mut s = headers.iter().map(|h| csv_cell(h)).collect::<Vec<_>>().join(",");
    s.push('\n');
    for r in rows {
        s.push_str(&r.iter().map(|c| csv_cell(c)).collect::<Vec<_>>().join(","));
        s.push('\n');
    }
    s
}

pub(crate) fn fmt_time(ts: chrono::DateTime<chrono::Utc>) -> String {
    ts.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M:%S").to_string()
}

pub(crate) fn fmt_ms(ms: i64) -> String {
    let s = ms.max(0) / 1000;
    match s {
        0 => format!("{ms} ms"),
        1..=59 => format!("{s} s"),
        60..=3599 => format!("{}m{:02}s", s / 60, s % 60),
        _ => format!("{}h{:02}m", s / 3600, (s % 3600) / 60),
    }
}

/// Lê o JSON de `--from-file` (`-` = entrada padrão).
pub(crate) fn read_input(ctx: &Ctx, lang: Lang, path: &std::path::Path) -> CliResult<String> {
    match &ctx.remote {
        // Mesma razão do `emit_export`: o serviço não abre caminho nenhum.
        Some(c) => c.input(lang),
        None => read_file(lang, path),
    }
}

fn read_file(lang: Lang, path: &std::path::Path) -> CliResult<String> {
    let r = if path.as_os_str() == "-" {
        let mut s = String::new();
        std::io::Read::read_to_string(&mut std::io::stdin(), &mut s).map(|_| s)
    } else {
        std::fs::read_to_string(path)
    };
    r.map_err(|e| CliError::new(exit::USAGE, "cli.readFile", t(lang, "err.readFile", &[&path.display().to_string(), &e.to_string()])))
}

pub(crate) fn parse_input<T: serde::de::DeserializeOwned>(lang: Lang, text: &str) -> CliResult<T> {
    serde_json::from_str(text).map_err(|e| CliError::new(exit::USAGE, "cli.badJson", t(lang, "err.badJson", &[&e.to_string()])))
}

/// Usado pelo binário do serviço: pelo serviço, se ele atende; senão, com o
/// banco e a pasta de logs reais. `on_direct` liga a auditoria em arquivo, que
/// só faz sentido quando é este processo quem grava.
pub fn main_with_args(args: Vec<String>, on_direct: impl FnOnce()) -> i32 {
    use kyrios_core::{db, logs, paths};
    let env = |k: &str| std::env::var(k).ok();
    let rt = match tokio::runtime::Builder::new_multi_thread().enable_all().build() {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("runtime: {e}");
            return exit::ERROR;
        }
    };
    rt.block_on(async move {
        let client = kyrios_local::Client::new(kyrios_local::endpoint());
        let (mut out, mut err) = (std::io::stdout(), std::io::stderr());
        if client.reachable().await {
            return remote::run(&client, args, Lang::from_env(env), &mut out, &mut err).await;
        }
        on_direct();
        let db = match db::Db::open(&db::DbConfig::Local { path: paths::database_file() }).await {
            Ok(db) => db,
            Err(e) => {
                // Conta que só usa a CLI pelo serviço: o que falta é ele.
                let e = match e {
                    kyrios_core::Error::DataAccess(_) => CliError::new(exit::ERROR, "service.offline", t(Lang::from_env(env), "err.serviceOffline", &[])),
                    e => CliError::core(e),
                };
                eprintln!("{} ({}): {}", t(Lang::from_env(env), "err.prefix", &[]), e.code, e.message);
                return e.exit;
            }
        };
        let ctx = Ctx {
            conn: db.conn().clone(),
            log_dir: logs::log_dir(),
            user: Ctx::system_user(env),
            lang: Lang::from_env(env),
            nssm: kyrios_core::nssm::find(),
            poll: Duration::from_secs(1),
            rights: Rights::full(true),
            remote: None,
        };
        run(args, &ctx, &mut out, &mut err).await
    })
}
