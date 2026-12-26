#![cfg(target_os = "linux")]

use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[test]
fn without_a_display_a_ledger_that_cannot_be_opened_is_reported_and_the_app_ends() {
    let data = tempfile::tempdir().unwrap();
    let file = data.path().join("stacktite/stacktite.db");
    std::fs::create_dir(file.parent().unwrap()).unwrap();
    std::fs::write(&file, "milk, eggs, bread").unwrap();

    let mut app = Command::new(env!("CARGO_BIN_EXE_stacktite"))
        .env("XDG_DATA_HOME", data.path())
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("WAYLAND_SOCKET")
        .env_remove("DISPLAY")
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    let status = loop {
        if let Some(status) = app.try_wait().unwrap() {
            break status;
        }
        if Instant::now() > deadline {
            app.kill().unwrap();
            app.wait().unwrap();
            panic!("the app is still running");
        }
        std::thread::sleep(Duration::from_millis(20));
    };

    let mut said = String::new();
    app.stderr.unwrap().read_to_string(&mut said).unwrap();
    assert_eq!(status.code(), Some(1), "{said}");
    assert!(
        said.starts_with("stacktite: opening the ledger: file is not a database"),
        "{said}"
    );
    assert_eq!(std::fs::read(&file).unwrap(), b"milk, eggs, bread");
}
