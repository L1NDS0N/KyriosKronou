//! Textos da saída humana, em pt-BR e en. A saída `--json` não passa por
//! aqui: chaves e códigos são estáveis e não dependem do idioma.

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum, serde::Serialize, serde::Deserialize)]
pub enum Lang {
    #[value(name = "pt-BR", alias = "pt", alias = "pt-br")]
    Pt,
    #[value(name = "en")]
    En,
}

impl Lang {
    /// `KYRIOS_LANG`, depois `LC_ALL`/`LC_MESSAGES`/`LANG`. Sem nada (o comum
    /// no Windows), pt-BR, o idioma de referência do app.
    pub fn from_env(get: impl Fn(&str) -> Option<String>) -> Self {
        for var in ["KYRIOS_LANG", "LC_ALL", "LC_MESSAGES", "LANG"] {
            if let Some(v) = get(var).filter(|v| !v.is_empty() && v != "C" && v != "POSIX") {
                return if v.to_ascii_lowercase().starts_with("en") { Lang::En } else { Lang::Pt };
            }
        }
        Lang::Pt
    }
}

/// Texto de `key`; `{0}`, `{1}`... são trocados por `args`. Chave sem texto
/// volta como ela mesma (o teste `toda_chave_tem_os_dois_idiomas` impede).
pub fn t(lang: Lang, key: &str, args: &[&str]) -> String {
    let s = text(lang, key).unwrap_or(key);
    let mut out = s.to_string();
    for (i, a) in args.iter().enumerate() {
        out = out.replace(&format!("{{{i}}}"), a);
    }
    out
}

macro_rules! texts {
    ($($key:literal => $pt:literal, $en:literal;)*) => {
        #[cfg(test)]
        pub(crate) const KEYS: &[&str] = &[$($key),*];
        fn text(lang: Lang, key: &str) -> Option<&'static str> {
            match key {
                $($key => Some(match lang { Lang::Pt => $pt, Lang::En => $en }),)*
                _ => None,
            }
        }
    };
}

texts! {
    "app.title" => "Κύριος Χρόνος", "Κύριος Χρόνος";
    "yes" => "sim", "yes";
    "no" => "não", "no";
    "none" => "—", "—";
    "empty" => "(nada)", "(nothing)";
    "col.id" => "ID", "ID";
    "col.name" => "NOME", "NAME";
    "col.enabled" => "ATIVO", "ENABLED";
    "col.schedule" => "AGENDA", "SCHEDULE";
    "col.lastRun" => "ÚLTIMA EXECUÇÃO", "LAST RUN";
    "col.status" => "STATUS", "STATUS";
    "col.kind" => "TIPO", "KIND";
    "col.target" => "ALVO", "TARGET";
    "col.started" => "INÍCIO", "STARTED";
    "col.duration" => "DURAÇÃO", "DURATION";
    "col.detail" => "DETALHE", "DETAIL";
    "col.progress" => "PROGRESSO", "PROGRESS";
    "col.step" => "PASSO", "STEP";
    "col.state" => "ESTADO", "STATE";
    "col.application" => "APLICATIVO", "APPLICATION";
    "col.startup" => "INÍCIO DO SERVIÇO", "STARTUP";
    "col.requested" => "PEDIDO EM", "REQUESTED";
    "col.by" => "POR", "BY";
    "col.account" => "CONTA", "ACCOUNT";
    "col.scopes" => "PODE", "ALLOWED";
    "kind.task" => "tarefa", "task";
    "kind.backup" => "backup", "backup";
    "kind.sync" => "sincronismo", "sync";
    "kind.retention" => "retenção", "retention";
    "kind.memory" => "limpeza de RAM", "memory cleanup";
    "summary.title" => "Resumo — {0}", "Summary — {0}";
    "summary.tasks" => "Tarefas: {0} ({1} ativas)", "Tasks: {0} ({1} enabled)";
    "summary.today" => "Hoje: {0} com sucesso, {1} com erro", "Today: {0} succeeded, {1} failed";
    "summary.backups" => "Backups: {0} perfis ({1} ativos); histórico {2} execuções, {3} com falha, {4} gravados", "Backups: {0} profiles ({1} enabled); history {2} runs, {3} failed, {4} written";
    "summary.syncs" => "Sincronismos: {0} ({1} ativos)", "Syncs: {0} ({1} enabled)";
    "summary.retention" => "Retenções: {0} ({1} ativas)", "Retention: {0} ({1} enabled)";
    "summary.running" => "Em andamento: {0}", "Running: {0}";
    "scheduler.owner" => "Agendador: {0} (pid {1}, {2}), último sinal há {3}", "Scheduler: {0} (pid {1}, {2}), last heartbeat {3} ago";
    "scheduler.none" => "Agendador: ninguém executando (serviço e janela parados)", "Scheduler: nobody running (service and window stopped)";
    "scheduler.stale" => "Agendador: o último dono ({0}, pid {1}) parou de responder há {2}", "Scheduler: last owner ({0}, pid {1}) stopped responding {2} ago";
    "scheduler.pending" => "Pedidos pendentes: {0}", "Pending requests: {0}";
    "role.service" => "serviço", "service";
    "role.gui" => "janela", "window";
    "done.enabled" => "Ativação concluída: {0} \"{1}\"", "{0} \"{1}\" enabled.";
    "done.disabled" => "Desativação concluída: {0} \"{1}\"", "{0} \"{1}\" disabled.";
    "done.created" => "Criação concluída: {0} \"{1}\" ({2})", "{0} \"{1}\" created ({2}).";
    "done.updated" => "Alteração concluída: {0} \"{1}\"", "{0} \"{1}\" updated.";
    "done.deleted" => "Remoção concluída: {0} \"{1}\"", "{0} \"{1}\" deleted.";
    "done.exported" => "Exportado para {0}", "Exported to {0}";
    "run.queued" => "Pedido {0} enviado ao agendador ({1}). Ele executa no próximo tique (até 15 s).", "Request {0} sent to the scheduler ({1}). It runs on the next tick (up to 15 s).";
    "run.finished" => "Terminou: {0}{1}", "Finished: {0}{1}";
    "run.waiting" => "Aguardando o agendador...", "Waiting for the scheduler...";
    "watch.idle" => "Nenhuma execução em andamento.", "Nothing running.";
    "watch.at" => "— {0} —", "— {0} —";
    "err.prefix" => "erro", "error";
    "err.notFound" => "{0} inexistente: {1}", "{0} not found: {1}";
    "err.ambiguous" => "\"{0}\" corresponde a mais de um item; use o ID", "\"{0}\" matches more than one item; use the ID";
    "err.deleteNeedsYes" => "remover é definitivo: repita com --yes", "deleting is permanent: repeat with --yes";
    "done.granted" => "{0} liberada: {1}", "{0} allowed: {1}";
    "done.revoked" => "{0} não usa mais o serviço", "{0} can no longer use the service";
    "access.elevates" => "Atenção: criar ou alterar tarefas e perfis equivale a ser administrador desta máquina, porque o serviço os executa como SYSTEM.", "Warning: creating or changing tasks and profiles amounts to being an administrator of this machine, because the service runs them as SYSTEM.";
    "err.forbidden" => "{0} não tem permissão para isto ({1}). Um administrador libera com: cli access grant", "{0} is not allowed to do this ({1}). An administrator can allow it with: cli access grant";
    "err.notAllowed" => "{0} não está liberada para usar o serviço. Um administrador libera com: cli access grant", "{0} is not allowed to use the service. An administrator can allow it with: cli access grant";
    "err.serviceOffline" => "o serviço não está atendendo e esta conta não abre os dados direto; um administrador precisa iniciar o serviço", "the service is not answering and this account cannot open the data directly; an administrator must start the service";
    "err.adminOnly" => "só um administrador (terminal elevado) decide quem usa o serviço", "only an administrator (elevated terminal) decides who may use the service";
    "err.accountNotFound" => "conta de usuário não encontrada: {0} (grupos não são aceitos)", "user account not found: {0} (groups are not accepted)";
    "err.accountNotGranted" => "{0} não estava na lista", "{0} was not on the list";
    "err.badScope" => "escopo inexistente: {0} (exemplos: tasks:view, backups, *:view)", "unknown scope: {0} (examples: tasks:view, backups, *:view)";
    "err.passwordRequired" => "para mudar o servidor ou o destino, informe a senha de novo", "to change the server or destination, provide the password again";
    "err.connectionLost" => "a conexão com o serviço caiu antes do fim; confira o resultado antes de repetir", "the connection to the service was lost before the end; check the result before retrying";
    "err.noScheduler" => "nenhum agendador em execução (serviço ou janela); a CLI não executa por conta própria", "no scheduler running (service or window); the CLI never runs work itself";
    "err.busy" => "{0} já está em execução", "{0} is already running";
    "err.expired" => "o agendador não consumiu o pedido a tempo", "the scheduler did not pick up the request in time";
    "err.missing" => "o item foi removido antes de executar", "the item was removed before running";
    "err.waitTimeout" => "tempo esgotado esperando a execução (o pedido continua: {0})", "timed out waiting for the run (the request remains: {0})";
    "err.runFailed" => "a execução terminou com status {0}", "the run finished with status {0}";
    "err.nssmMissing" => "NSSM não encontrado", "NSSM not found";
    "err.invalidDate" => "data inválida: {0} (use AAAA-MM-DD ou RFC 3339)", "invalid date: {0} (use YYYY-MM-DD or RFC 3339)";
    "err.readFile" => "não foi possível ler {0}: {1}", "could not read {0}: {1}";
    "err.badJson" => "JSON inválido: {0}", "invalid JSON: {0}";
    "err.runNotFound" => "execução não encontrada: {0}", "run not found: {0}";
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toda_chave_tem_os_dois_idiomas_e_troca_argumentos() {
        for k in KEYS {
            assert!(text(Lang::Pt, k).is_some() && text(Lang::En, k).is_some(), "{k}");
        }
        assert_eq!(t(Lang::En, "err.notFound", &["task", "x"]), "task not found: x");
        assert_eq!(t(Lang::Pt, "err.notFound", &["tarefa", "x"]), "tarefa inexistente: x");
    }

    #[test]
    fn idioma_pelo_ambiente() {
        let env = |pairs: &'static [(&'static str, &'static str)]| move |k: &str| pairs.iter().find(|(n, _)| *n == k).map(|(_, v)| v.to_string());
        assert_eq!(Lang::from_env(env(&[])), Lang::Pt);
        assert_eq!(Lang::from_env(env(&[("LANG", "en_US.UTF-8")])), Lang::En);
        assert_eq!(Lang::from_env(env(&[("LANG", "en_US.UTF-8"), ("KYRIOS_LANG", "pt-BR")])), Lang::Pt);
        assert_eq!(Lang::from_env(env(&[("LC_ALL", "C"), ("LANG", "en_GB")])), Lang::En);
    }
}
