//! `access`: quais contas do Windows usam o serviço, e para quê
//! (`kyrios_core::local_access`). Só administrador.

use clap::Subcommand;
use kyrios_core::local_access::{self, Grant};
use serde_json::{json, Value};

use crate::{audit, exit, CliError, CliResult, Ctx, Out};

#[derive(Subcommand, Debug)]
pub enum Action {
    /// Lista as contas liberadas.
    List,
    /// Libera uma conta, ou troca o que ela pode.
    Grant {
        /// `DOMÍNIO\usuário`, `usuário` ou SID.
        account: String,
        /// O que ela pode, como no painel web: `tasks:view`, `backups`, `*:view`, `*`.
        #[arg(long, value_delimiter = ',', default_value = "*:view")]
        scopes: Vec<String>,
    },
    /// Tira uma conta da lista.
    Revoke { account: String },
}

fn not_found(o: &Out<'_>, account: &str) -> CliError {
    CliError::new(exit::NOT_FOUND, "cli.accountNotFound", o.t("err.accountNotFound", &[account]))
}

pub async fn run(ctx: &Ctx, o: &mut Out<'_>, action: Action) -> CliResult {
    if !ctx.rights.admin {
        audit(ctx, "cli.forbidden", json!({ "scope": "access" }), "denied");
        return Err(CliError::new(exit::REFUSED, "cli.adminOnly", o.t("err.adminOnly", &[])));
    }
    match action {
        Action::List => {
            let list = local_access::load(&ctx.conn).await?;
            if o.json {
                return o.value(serde_json::to_value(&list).unwrap_or(Value::Null));
            }
            let rows: Vec<Vec<String>> = list.into_iter().map(|g| vec![g.name, g.scopes.join(", "), g.sid]).collect();
            o.table(&["col.account", "col.scopes", "col.id"], &rows)
        }
        Action::Grant { account, scopes } => {
            let (sid, name) = kyrios_local::lookup(&account).ok_or_else(|| not_found(o, &account))?;
            let scopes: Vec<String> = scopes.iter().map(|s| s.trim().to_lowercase()).filter(|s| !s.is_empty()).collect();
            let detail = json!({ "sid": sid, "name": name, "scopes": scopes });
            let g = Grant { sid, name, scopes };
            if let Err(e) = local_access::grant(&ctx.conn, g.clone()).await {
                audit(ctx, "cli.access.grant", detail, "failure");
                let text = e.to_string();
                return Err(match text.split_once("access.badScope|") {
                    Some((_, bad)) => CliError::new(exit::USAGE, "cli.badScope", o.t("err.badScope", &[bad])),
                    None => e.into(),
                });
            }
            audit(ctx, "cli.access.grant", detail, "success");
            if o.json {
                return o.value(serde_json::to_value(&g).unwrap_or(Value::Null));
            }
            let l = o.t("done.granted", &[&g.name, &g.scopes.join(", ")]);
            o.line(&l)?;
            // `tasks:write` escolhe o comando que o serviço roda; o mesmo vale
            // para o pré/pós e as ferramentas dos outros perfis.
            if kyrios_core::perms::expand(&g.scopes).iter().any(|s| s.ends_with(":write")) {
                let w = o.t("access.elevates", &[]);
                o.line(&w)?;
            }
            Ok(())
        }
        Action::Revoke { account } => {
            // A conta pode já ter sido apagada do Windows: vale o que está na lista.
            let list = local_access::load(&ctx.conn).await?;
            let hit = list.iter().find(|g| g.sid == account || g.name.eq_ignore_ascii_case(&account)).map(|g| (g.sid.clone(), g.name.clone()));
            let (sid, name) = hit.or_else(|| kyrios_local::lookup(&account)).ok_or_else(|| not_found(o, &account))?;
            if !local_access::revoke(&ctx.conn, &sid).await? {
                return Err(CliError::new(exit::NOT_FOUND, "cli.accountNotGranted", o.t("err.accountNotGranted", &[&name])));
            }
            audit(ctx, "cli.access.revoke", json!({ "sid": sid, "name": name }), "success");
            if o.json {
                return o.value(json!({ "revoked": sid }));
            }
            let l = o.t("done.revoked", &[&name]);
            o.line(&l)
        }
    }
}
