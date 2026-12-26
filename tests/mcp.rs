#![cfg(target_os = "linux")]

use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use rmcp::model::ServerJsonRpcMessage;
use rmcp::serde_json::{self, Value, json};
use stacktite_core::{Account, AccountKind, Currency};
use stacktite_ledger::Ledger;

const PATIENCE: Duration = Duration::from_secs(20);

struct Server {
    process: Child,
    requests: Option<ChildStdin>,
    lines: Receiver<String>,
    said: Option<JoinHandle<String>>,
}

impl Server {
    fn start(data: &Path) -> Self {
        assert!(data.is_absolute());
        let mut process = Command::new(env!("CARGO_BIN_EXE_stacktite"))
            .arg("mcp")
            .env("XDG_DATA_HOME", data)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let requests = process.stdin.take();
        let output = BufReader::new(process.stdout.take().unwrap());
        let mut errors = process.stderr.take().unwrap();
        let (send, lines) = channel();
        std::thread::spawn(move || {
            for line in output.lines() {
                if send.send(line.unwrap()).is_err() {
                    break;
                }
            }
        });
        let said = std::thread::spawn(move || {
            let mut said = String::new();
            errors.read_to_string(&mut said).unwrap();
            said
        });
        Server {
            process,
            requests,
            lines,
            said: Some(said),
        }
    }

    fn connected(data: &Path) -> Self {
        let mut server = Server::start(data);
        server.initialize();
        server
    }

    fn initialize(&mut self) {
        self.send(&initialize());
        let answer = self.answer();
        assert_eq!(answer["id"], "initialize");
        assert_eq!(answer["result"]["serverInfo"]["name"], "stacktite");
        assert_eq!(answer["result"]["protocolVersion"], "2025-11-25");
        self.send(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }));
    }

    fn send(&mut self, message: &Value) {
        self.send_line(&message.to_string());
    }

    fn send_line(&mut self, line: &str) {
        let requests = self.requests.as_mut().unwrap();
        writeln!(requests, "{line}").unwrap();
        requests.flush().unwrap();
    }

    fn answer(&self) -> Value {
        let line = self
            .lines
            .recv_timeout(PATIENCE)
            .expect("the server did not answer");
        protocol_message(&line)
    }

    fn list_accounts(&mut self, id: u64) -> Value {
        self.send(&list_accounts(id));
        let answer = self.answer();
        assert_eq!(answer["id"], id);
        answer["result"].clone()
    }

    fn account_names(&mut self, id: u64) -> Vec<String> {
        names(&self.list_accounts(id))
    }

    fn close(mut self) -> (ExitStatus, Vec<Value>, String) {
        drop(self.requests.take());
        let status = wait_for(&mut self.process);
        let rest = self.lines.iter().map(|line| protocol_message(&line));
        let rest = rest.collect();
        (status, rest, self.said.take().unwrap().join().unwrap())
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

fn wait_for(process: &mut Child) -> ExitStatus {
    let deadline = Instant::now() + PATIENCE;
    loop {
        if let Some(status) = process.try_wait().unwrap() {
            return status;
        }
        if Instant::now() > deadline {
            process.kill().unwrap();
            process.wait().unwrap();
            panic!("the server is still running");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn initialize() -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": "initialize",
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-11-25",
            "capabilities": {},
            "clientInfo": { "name": "test", "version": "1" },
        },
    })
}

fn list_accounts(id: u64) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "tools/call",
        "params": { "name": "list_accounts", "arguments": {} },
    })
}

fn protocol_message(line: &str) -> Value {
    let message: Value =
        serde_json::from_str(line).unwrap_or_else(|err| panic!("{err} on stdout: {line:?}"));
    assert_eq!(message["jsonrpc"], "2.0", "{line}");
    let kinds = ["result", "error", "method"];
    let kinds = kinds.iter().filter(|kind| message.get(kind).is_some());
    assert_eq!(kinds.count(), 1, "{line}");
    if let Some(error) = message.get("error") {
        assert!(error["code"].is_i64(), "{line}");
        assert!(error["message"].is_string(), "{line}");
    }
    serde_json::from_str::<ServerJsonRpcMessage>(line)
        .unwrap_or_else(|err| panic!("{err} on stdout: {line:?}"));
    message
}

fn names(result: &Value) -> Vec<String> {
    assert_eq!(result["isError"], false, "{result}");
    let accounts = result["structuredContent"]["accounts"].as_array().unwrap();
    accounts
        .iter()
        .map(|account| account["name"].as_str().unwrap().to_owned())
        .collect()
}

fn database(data: &Path) -> PathBuf {
    data.join("stacktite/stacktite.db")
}

fn add_account(ledger: &Ledger, name: &str) {
    let gbp = Currency::new("GBP").unwrap();
    let account = Account::new(name, AccountKind::Current, gbp, None).unwrap();
    ledger.create_account(&account).unwrap();
}

#[test]
fn a_session_writes_only_protocol_messages_to_stdout_and_ends_when_stdin_closes() {
    let data = tempfile::tempdir().unwrap();
    add_account(&Ledger::open(&database(data.path())).unwrap(), "Everyday");

    let mut server = Server::connected(data.path());
    server.send(&json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }));
    let answer = server.answer();
    assert_eq!(answer["result"]["tools"][0]["name"], "list_accounts");
    assert_eq!(server.account_names(2), ["Everyday"]);

    let (status, rest, said) = server.close();
    assert!(status.success(), "{said}");
    assert_eq!(rest, [] as [Value; 0]);
    assert_eq!(said, "");
}

#[test]
fn a_bad_request_is_answered_with_an_error_and_the_server_carries_on() {
    let data = tempfile::tempdir().unwrap();
    let mut server = Server::connected(data.path());

    let request = |method: &str, params: Value| json!({ "jsonrpc": "2.0", "id": "bad", "method": method, "params": params });
    let bad = [
        (request("accounts/list", json!({})), json!(-32601)),
        (
            request("tools/call", json!({ "name": "delete_everything" })),
            json!(-32602),
        ),
        (
            request(
                "tools/call",
                json!({ "name": "list_accounts", "arguments": ["GBP"] }),
            ),
            json!(-32602),
        ),
        (request("tools/call", json!({})), json!(-32602)),
        (
            json!({ "jsonrpc": "2.0", "id": "bad", "method": 5 }),
            json!(-32600),
        ),
        (json!([1, 2, 3]), json!(-32600)),
    ];
    for (id, (request, code)) in (1..).zip(bad) {
        server.send(&request);
        let answer = server.answer();
        assert_eq!(answer["error"]["code"], code, "{request} got {answer}");
        assert_eq!(server.account_names(id), [] as [&str; 0]);
    }

    server.send(&request(
        "tools/call",
        json!({ "name": "list_accounts", "arguments": { "currency": "GBP" } }),
    ));
    let answer = server.answer();
    assert_eq!(answer["id"], "bad");
    assert_eq!(answer["result"]["isError"], true);
    let text = answer["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("currency"), "{text}");

    let (status, rest, said) = server.close();
    assert!(status.success(), "{said}");
    assert_eq!(rest, [] as [Value; 0]);
}

#[test]
fn a_line_that_is_not_json_is_ignored_and_the_server_carries_on() {
    let data = tempfile::tempdir().unwrap();
    let mut server = Server::start(data.path());
    let lines = [
        "milk, eggs, bread",
        r#"{"jsonrpc":"2.0","id":1,"method":"#,
        "",
        "\u{0}",
    ];
    for line in lines {
        server.send_line(line);
    }
    server.initialize();
    for (id, line) in (1..).zip(lines) {
        server.send_line(line);
        assert_eq!(server.account_names(id), [] as [&str; 0]);
    }
    assert!(server.close().0.success());
}

#[test]
fn a_request_before_initialising_is_answered_with_an_error_and_the_session_can_still_start() {
    let data = tempfile::tempdir().unwrap();
    let mut server = Server::start(data.path());
    server.send(&list_accounts(1));
    let answer = server.answer();
    assert_eq!(answer["id"], 1);
    assert_eq!(answer["error"]["code"], -32602);

    server.initialize();
    assert_eq!(server.account_names(2), [] as [&str; 0]);
    assert!(server.close().0.success());
}

#[test]
fn calls_still_running_when_stdin_closes_are_answered_before_the_server_ends() {
    let data = tempfile::tempdir().unwrap();
    add_account(&Ledger::open(&database(data.path())).unwrap(), "Everyday");

    let mut server = Server::connected(data.path());
    for id in 0..100 {
        server.send(&list_accounts(id));
    }
    let (status, answers, said) = server.close();
    assert!(status.success(), "{said}");
    let mut ids: Vec<_> = answers.iter().map(|answer| answer["id"].as_u64()).collect();
    ids.sort();
    assert_eq!(ids, (0..100).map(Some).collect::<Vec<_>>());
    for answer in answers {
        assert_eq!(names(&answer["result"]), ["Everyday"]);
    }
}

#[test]
fn a_client_that_leaves_before_starting_a_session_ends_the_server() {
    let data = tempfile::tempdir().unwrap();
    let (status, answers, said) = Server::start(data.path()).close();
    assert!(status.success(), "{said}");
    assert_eq!(answers, [] as [Value; 0]);
    assert_eq!(said, "");
}

#[test]
fn a_client_that_stops_reading_ends_the_server_while_stdin_is_still_open() {
    let data = tempfile::tempdir().unwrap();
    let mut process = Command::new(env!("CARGO_BIN_EXE_stacktite"))
        .arg("mcp")
        .env("XDG_DATA_HOME", data.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut requests = process.stdin.take().unwrap();
    let mut answers = BufReader::new(process.stdout.take().unwrap());
    writeln!(requests, "{}", initialize()).unwrap();
    let mut line = String::new();
    answers.read_line(&mut line).unwrap();
    protocol_message(&line);
    drop(answers);
    writeln!(requests, "{}", list_accounts(1)).unwrap();

    assert!(wait_for(&mut process).success());
    drop(requests);
}

#[test]
fn without_a_database_the_server_makes_one_that_the_app_then_shares() {
    let data = tempfile::tempdir().unwrap();
    let mut server = Server::connected(data.path());
    assert_eq!(server.account_names(1), [] as [&str; 0]);

    let app = Ledger::open(&database(data.path())).unwrap();
    add_account(&app, "Everyday");
    assert_eq!(server.account_names(2), ["Everyday"]);
    assert!(server.close().0.success());
}

#[test]
fn several_servers_answer_while_the_app_writes_to_the_same_database() {
    const ACCOUNTS: usize = 40;
    let data = tempfile::tempdir().unwrap();
    let app = Ledger::open(&database(data.path())).unwrap();
    let mut servers = [(); 3].map(|()| Server::connected(data.path()));

    let writer = std::thread::spawn(move || {
        for number in 0..ACCOUNTS {
            add_account(&app, &format!("Account {number:02}"));
        }
    });
    let mut seen = [0; 3];
    let mut id = 0;
    let deadline = Instant::now() + PATIENCE;
    while seen != [ACCOUNTS; 3] {
        assert!(Instant::now() < deadline, "the servers saw only {seen:?}");
        for (server, seen) in servers.iter_mut().zip(&mut seen) {
            id += 1;
            let now = server.account_names(id).len();
            assert!(now >= *seen, "{now} accounts after {seen}");
            *seen = now;
        }
    }
    writer.join().unwrap();
    for server in servers {
        let (status, _, said) = server.close();
        assert!(status.success(), "{said}");
        assert_eq!(said, "");
    }
}

#[test]
fn a_database_from_a_newer_build_is_refused_with_a_message_the_client_can_show() {
    let data = tempfile::tempdir().unwrap();
    let app = Ledger::open(&database(data.path())).unwrap();
    let mut running = Server::connected(data.path());
    assert_eq!(running.account_names(1), [] as [&str; 0]);
    app.upgrade_as_a_newer_build_would().unwrap();
    let mut started_after = Server::connected(data.path());

    for server in [&mut running, &mut started_after] {
        for id in 2..4 {
            let result = server.list_accounts(id);
            assert_eq!(result["isError"], true);
            let text = result["content"][0]["text"].as_str().unwrap();
            assert!(text.starts_with("A newer version of Stacktite"), "{text}");
            assert!(text.ends_with("restart this MCP server."), "{text}");
        }
    }

    let (status, _, said) = running.close();
    assert!(status.success(), "{said}");
    let (status, _, said) = started_after.close();
    assert_eq!(status.code(), Some(1), "{said}");
    assert!(
        said.starts_with("stacktite: opening the ledger: database schema version"),
        "{said}"
    );
}

#[test]
fn a_failure_that_keeps_happening_is_logged_once_so_stderr_never_fills_up() {
    let data = tempfile::tempdir().unwrap();
    let app = Ledger::open(&database(data.path())).unwrap();
    let mut server = Server::connected(data.path());
    app.upgrade_as_a_newer_build_would().unwrap();
    for id in 0..1_000 {
        assert_eq!(server.list_accounts(id)["isError"], true);
    }
    let (status, _, said) = server.close();
    assert!(status.success(), "{said}");
    assert_eq!(said.lines().count(), 1, "{said}");
    assert!(
        said.starts_with("stacktite mcp: reading the ledger:"),
        "{said}"
    );
}

#[test]
fn a_file_that_is_not_a_ledger_is_refused_without_telling_the_client_where_it_is() {
    let data = tempfile::tempdir().unwrap();
    let file = database(data.path());
    std::fs::create_dir(file.parent().unwrap()).unwrap();
    std::fs::write(&file, "milk, eggs, bread").unwrap();

    let mut server = Server::connected(data.path());
    let result = server.list_accounts(1);
    assert_eq!(result["isError"], true);
    let text = result["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("isn't a Stacktite file"), "{text}");
    assert!(!text.contains(data.path().to_str().unwrap()), "{text}");

    let (status, _, said) = server.close();
    assert_eq!(status.code(), Some(1), "{said}");
    assert_eq!(std::fs::read(&file).unwrap(), b"milk, eggs, bread");
}

#[test]
fn a_data_folder_that_cannot_be_made_is_refused_with_a_message_the_client_can_show() {
    let data = tempfile::tempdir().unwrap();
    std::fs::write(data.path().join("stacktite"), "in the way").unwrap();

    let mut server = Server::connected(data.path());
    let result = server.list_accounts(1);
    assert_eq!(result["isError"], true);
    let text = result["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("can't create the folder"), "{text}");
    assert_eq!(server.close().0.code(), Some(1));
}
