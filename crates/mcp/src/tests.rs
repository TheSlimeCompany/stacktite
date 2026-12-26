use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use rmcp::handler::server::tool::{ToolCallContext, ToolRoute};
use rmcp::model::{CallToolResult, Tool};
use rmcp::serde_json::{self, Value, json};
use stacktite_core::{Account, AccountKind, Currency, Date, Money, OpeningBalance};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream, Lines};

use super::*;

const SLOW: &str = "slow";
const PANICS: &str = "panics";

fn ledger_with_an_account() -> (Ledger, String) {
    let ledger = Ledger::open_in_memory().unwrap();
    let gbp = Currency::new("GBP").unwrap();
    let opening = OpeningBalance {
        amount: Money::from_minor(987_654, gbp),
        on: Date::new(2026, 12, 1).unwrap(),
    };
    let account = Account::new("Everyday", AccountKind::Current, gbp, Some(opening)).unwrap();
    let id = ledger.create_account(&account).unwrap();
    (ledger, id.to_string())
}

fn with_tool(
    mut server: Server,
    name: &'static str,
    read: impl Fn() + Clone + Send + Sync + 'static,
) -> Server {
    let tool = Tool::new(name, "", rmcp::model::JsonObject::new());
    server.tools.add_route(ToolRoute::new_dyn(
        tool,
        move |call: ToolCallContext<'_, Server>| {
            let read = read.clone();
            Box::pin(async move {
                let done = call.service.read(move |_| {
                    read();
                    Ok(())
                });
                Ok(match done.await {
                    Ok(()) => CallToolResult::success(Vec::new()).into(),
                    Err(err) => {
                        CallToolResult::error(rmcp::model::IntoContents::into_contents(err)).into()
                    }
                })
            })
        },
    ));
    server
}

struct Client {
    runtime: tokio::runtime::Runtime,
    requests: DuplexStream,
    answers: Lines<BufReader<DuplexStream>>,
    server: thread::JoinHandle<Result<(), Error>>,
}

impl Client {
    fn connect(server: Server) -> Self {
        let (requests, input) = tokio::io::duplex(64 * 1024);
        let (output, answers) = tokio::io::duplex(64 * 1024);
        let mut client = Client {
            runtime: tokio::runtime::Builder::new_current_thread()
                .enable_time()
                .build()
                .unwrap(),
            requests,
            answers: BufReader::new(answers).lines(),
            server: thread::spawn(move || run_over(server, input, output)),
        };
        client.send(json!({
            "jsonrpc": "2.0",
            "id": 0,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-11-25",
                "capabilities": {},
                "clientInfo": { "name": "test", "version": "1" },
            },
        }));
        client.answer();
        client
    }

    fn send(&mut self, message: Value) {
        let line = format!("{message}\n");
        self.runtime
            .block_on(self.requests.write_all(line.as_bytes()))
            .unwrap();
    }

    fn call(&mut self, id: u64, tool: &str) {
        self.send(json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "tools/call",
            "params": { "name": tool, "arguments": {} },
        }));
    }

    fn answer(&mut self) -> Value {
        let next = async {
            tokio::time::timeout(Duration::from_secs(20), self.answers.next_line())
                .await
                .expect("the server did not answer")
        };
        let line = self.runtime.block_on(next).unwrap().unwrap();
        serde_json::from_str(&line).unwrap()
    }
}

fn ended(server: thread::JoinHandle<Result<(), Error>>, within: Duration) {
    let deadline = Instant::now() + within;
    while !server.is_finished() {
        assert!(Instant::now() < deadline, "the server is still running");
        thread::sleep(Duration::from_millis(10));
    }
    server.join().unwrap().unwrap();
}

fn text(answer: &Value) -> &str {
    answer["result"]["content"][0]["text"].as_str().unwrap()
}

#[test]
fn the_accounts_are_listed_without_anything_that_amounts_to_a_balance() {
    let (ledger, id) = ledger_with_an_account();
    let mut client = Client::connect(Server::new(Ok(ledger)));

    client.call(1, "list_accounts");
    let answer = client.answer();
    assert_eq!(
        answer["result"]["structuredContent"],
        json!({ "accounts": [
            { "id": id, "name": "Everyday", "kind": "current", "currency": "GBP" },
        ] })
    );
    let copy: Value = serde_json::from_str(text(&answer)).unwrap();
    assert_eq!(copy, answer["result"]["structuredContent"]);
}

#[test]
fn the_only_tool_says_that_it_reads_and_takes_no_arguments() {
    let (ledger, _) = ledger_with_an_account();
    let mut client = Client::connect(Server::new(Ok(ledger)));

    client.send(json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }));
    let answer = client.answer();
    let tools = answer["result"]["tools"].as_array().unwrap();
    let [tool] = tools.as_slice() else {
        panic!("{answer}");
    };
    assert_eq!(tool["name"], "list_accounts");
    assert_eq!(tool["annotations"]["readOnlyHint"], true);
    assert_eq!(tool["annotations"]["openWorldHint"], false);
    assert_eq!(tool["inputSchema"]["type"], "object");
    assert_eq!(tool["inputSchema"]["properties"], json!({}));
    assert_eq!(tool["inputSchema"]["additionalProperties"], false);
    let account = &tool["outputSchema"]["properties"]["accounts"]["items"];
    assert_eq!(
        account["required"],
        json!(["id", "name", "kind", "currency"])
    );
    assert_eq!(
        account["properties"]["kind"]["enum"],
        json!(["current", "savings", "credit_card", "cash"])
    );
}

#[test]
fn a_slow_call_does_not_hold_up_the_others() {
    let (ledger, _) = ledger_with_an_account();
    let (release, released) = mpsc::channel::<()>();
    let released = std::sync::Arc::new(std::sync::Mutex::new(released));
    let server = with_tool(Server::new(Ok(ledger)), SLOW, move || {
        released.lock().unwrap().recv().unwrap();
    });
    let mut client = Client::connect(server);

    client.call(1, SLOW);
    client.call(2, "list_accounts");
    client.send(json!({ "jsonrpc": "2.0", "id": 3, "method": "ping" }));
    let mut others = [client.answer(), client.answer()].map(|answer| answer["id"].clone());
    others.sort_by_key(Value::as_u64);
    assert_eq!(others, [2, 3]);

    release.send(()).unwrap();
    assert_eq!(client.answer()["id"], 1);
}

#[test]
fn a_call_that_panics_is_answered_with_an_error_and_the_server_carries_on() {
    let (ledger, _) = ledger_with_an_account();
    let server = with_tool(Server::new(Ok(ledger)), PANICS, || {
        panic!("a tool panicked, as this test asks it to");
    });
    let mut client = Client::connect(server);

    client.call(1, PANICS);
    let answer = client.answer();
    assert_eq!(answer["id"], 1);
    assert_eq!(answer["result"]["isError"], true);
    assert_eq!(text(&answer), Unavailable::Panicked.to_string());

    client.call(2, "list_accounts");
    assert_eq!(client.answer()["result"]["isError"], false);
}

#[test]
fn a_ledger_upgraded_while_the_server_runs_is_refused_from_then_on() {
    let (ledger, _) = ledger_with_an_account();
    let mut client = Client::connect(Server::new(Ok(ledger.clone())));
    client.call(1, "list_accounts");
    assert_eq!(client.answer()["result"]["isError"], false);

    ledger.upgrade_as_a_newer_build_would().unwrap();
    for id in 2..4 {
        client.call(id, "list_accounts");
        let answer = client.answer();
        assert_eq!(answer["result"]["isError"], true);
        assert_eq!(answer["result"]["structuredContent"], Value::Null);
        assert_eq!(
            text(&answer),
            Unavailable::Unread(stacktite_ledger::OpenFailure::NewerSchema).to_string()
        );
    }
}

#[test]
fn without_a_ledger_every_call_says_why() {
    let mut client = Client::connect(Server::new(Err(Unavailable::NoHomeFolder)));
    client.call(1, "list_accounts");
    let answer = client.answer();
    assert_eq!(answer["result"]["isError"], true);
    assert_eq!(text(&answer), Unavailable::NoHomeFolder.to_string());
}

#[test]
fn a_call_that_never_finishes_does_not_outlive_the_client() {
    let (ledger, _) = ledger_with_an_account();
    let (hold, held) = mpsc::channel::<()>();
    let (started, starts) = mpsc::channel::<()>();
    let held = std::sync::Arc::new(std::sync::Mutex::new(held));
    let server = with_tool(Server::new(Ok(ledger)), SLOW, move || {
        started.send(()).unwrap();
        let _ = held.lock().unwrap().recv();
    });
    let mut client = Client::connect(server);

    client.call(1, SLOW);
    starts.recv_timeout(Duration::from_secs(20)).unwrap();
    drop(client.requests);
    ended(client.server, Duration::from_secs(20));
    drop(hold);
}

#[test]
fn a_client_that_stops_listening_ends_the_server_even_if_it_never_closes_stdin() {
    let (ledger, _) = ledger_with_an_account();
    let mut client = Client::connect(Server::new(Ok(ledger)));

    client.call(1, "list_accounts");
    client.answer();
    client.answers = BufReader::new(tokio::io::duplex(1).0).lines();
    client.call(2, "list_accounts");
    ended(client.server, Duration::from_secs(4));
    drop(client.requests);
}
