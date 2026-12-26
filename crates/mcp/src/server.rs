use std::error::Error;
use std::io::Write;
use std::sync::{Arc, Mutex, PoisonError};

use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{Implementation, ServerCapabilities, ServerConfig};
use rmcp::schemars::JsonSchema;
use rmcp::serde::{Deserialize, Serialize};
use rmcp::{Json, ServerHandler, tool, tool_handler, tool_router};
use stacktite_core::AccountKind;
use stacktite_ledger::{Ledger, StoredAccount};

use crate::Unavailable;

const INSTRUCTIONS: &str = "\
Stacktite is the user's own record of their finances, kept in a file on their computer. This \
server only reads it. So far it can list the user's accounts and nothing else: it can't give \
balances, transactions or reports yet, so say so rather than guessing them.";

const LIST_ACCOUNTS: &str = "\
Lists every account the user keeps in Stacktite, such as current accounts, savings and credit \
cards, with each one's id, name, kind and currency. Use it to answer which accounts the user has, \
and to find the account the user means when they name one. It gives no balances, amounts or \
transactions.";

const MOST_LOGGED: usize = 50;

pub(crate) struct Server {
    ledger: Result<Ledger, Unavailable>,
    log: Arc<Log>,
    pub(crate) tools: ToolRouter<Self>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(crate = "rmcp::serde", deny_unknown_fields)]
#[schemars(crate = "rmcp::schemars", extend("properties" = {}))]
struct NoArguments {}

#[derive(Serialize, JsonSchema)]
#[serde(crate = "rmcp::serde")]
#[schemars(crate = "rmcp::schemars")]
struct AccountList {
    #[schemars(description = "Every account, in order of name. Empty if the user has none yet.")]
    accounts: Vec<ListedAccount>,
}

#[derive(Serialize, JsonSchema)]
#[serde(crate = "rmcp::serde")]
#[schemars(crate = "rmcp::schemars", inline)]
struct ListedAccount {
    #[schemars(
        description = "Identifies the account. It stays the same when the account is renamed and \
                       is never used for another one. Pass it on exactly as it is."
    )]
    id: String,
    #[schemars(description = "What the user calls the account. No two accounts share a name.")]
    name: String,
    #[schemars(extend("enum" = AccountKind::ALL.map(AccountKind::code)))]
    kind: &'static str,
    #[schemars(
        description = "The ISO 4217 code of the one currency the account is in, such as GBP."
    )]
    currency: String,
}

impl From<StoredAccount> for ListedAccount {
    fn from(StoredAccount { id, account }: StoredAccount) -> Self {
        ListedAccount {
            id: id.to_string(),
            name: account.name().to_owned(),
            kind: account.kind().code(),
            currency: account.currency().code().to_owned(),
        }
    }
}

#[tool_router]
impl Server {
    pub(crate) fn new(ledger: Result<Ledger, Unavailable>) -> Self {
        Server {
            ledger,
            log: Arc::default(),
            tools: Self::tool_router(),
        }
    }

    #[tool(
        description = LIST_ACCOUNTS,
        annotations(
            title = "List accounts",
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn list_accounts(
        &self,
        Parameters(NoArguments {}): Parameters<NoArguments>,
    ) -> Result<Json<AccountList>, Unavailable> {
        let (_, accounts) = self.read(Ledger::list_accounts).await?;
        let accounts = accounts.into_iter().map(ListedAccount::from).collect();
        Ok(Json(AccountList { accounts }))
    }

    pub(crate) async fn read<T: Send + 'static>(
        &self,
        read: impl FnOnce(&Ledger) -> stacktite_ledger::Result<T> + Send + 'static,
    ) -> Result<T, Unavailable> {
        let ledger = self.ledger.clone()?;
        let log = self.log.clone();
        tokio::task::spawn_blocking(move || {
            read(&ledger).map_err(|err| {
                log.failed_read(&err);
                Unavailable::unread(&err)
            })
        })
        .await
        .unwrap_or(Err(Unavailable::Panicked))
    }
}

#[tool_handler(router = self.tools)]
impl ServerHandler for Server {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(
                Implementation::new("stacktite", env!("CARGO_PKG_VERSION")).with_title("Stacktite"),
            )
            .with_instructions(INSTRUCTIONS)
    }
}

#[derive(Default)]
struct Log {
    written: Mutex<Vec<String>>,
}

impl Log {
    fn failed_read(&self, err: &stacktite_ledger::Error) {
        let mut line = format!("stacktite mcp: reading the ledger: {err}");
        let mut source = err.source();
        while let Some(cause) = source {
            line.push_str(&format!(": {cause}"));
            source = cause.source();
        }
        if self.is_new(&line) {
            let _ = writeln!(std::io::stderr(), "{line}");
        }
    }

    fn is_new(&self, line: &str) -> bool {
        let mut written = self.written.lock().unwrap_or_else(PoisonError::into_inner);
        if written.len() == MOST_LOGGED || written.iter().any(|before| before == line) {
            return false;
        }
        written.push(line.to_owned());
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_is_logged_once_and_the_log_never_grows_past_its_limit() {
        let log = Log::default();
        assert!(log.is_new("the disk is full"));
        assert!(!log.is_new("the disk is full"));
        let logged = (0..1_000)
            .filter(|n| log.is_new(&format!("failure {n}")))
            .count();
        assert_eq!(logged, MOST_LOGGED - 1);
    }
}
