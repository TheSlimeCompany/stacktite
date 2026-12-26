#![cfg(target_os = "linux")]

use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const NEEDS_WAYLAND: &str = "stacktite: there is no Wayland display to open a window on.";

fn start(data: &Path, x11_display: Option<&str>) -> (Option<i32>, String) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_stacktite"));
    command
        .env("XDG_DATA_HOME", data)
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("WAYLAND_SOCKET")
        .env_remove("DISPLAY")
        .stderr(Stdio::piped());
    if let Some(display) = x11_display {
        command.env("DISPLAY", display);
    }
    let mut app = command.spawn().unwrap();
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
    (status.code(), said)
}

#[test]
fn without_a_display_the_app_says_it_needs_one_and_ends() {
    let data = tempfile::tempdir().unwrap();
    let (code, said) = start(data.path(), None);
    assert_eq!(code, Some(1), "{said}");
    assert!(said.starts_with(NEEDS_WAYLAND), "{said}");
}

#[test]
fn an_x11_display_is_not_enough() {
    let data = tempfile::tempdir().unwrap();
    let (code, said) = start(data.path(), Some(":0"));
    assert_eq!(code, Some(1), "{said}");
    assert!(said.starts_with(NEEDS_WAYLAND), "{said}");
}

#[test]
fn without_a_display_a_ledger_that_cannot_be_opened_is_reported_too() {
    let data = tempfile::tempdir().unwrap();
    let file = data.path().join("stacktite/stacktite.db");
    std::fs::create_dir(file.parent().unwrap()).unwrap();
    std::fs::write(&file, "milk, eggs, bread").unwrap();

    let (code, said) = start(data.path(), None);
    assert_eq!(code, Some(1), "{said}");
    assert!(
        said.starts_with("stacktite: opening the ledger: file is not a database"),
        "{said}"
    );
    assert!(said.contains(NEEDS_WAYLAND), "{said}");
    assert_eq!(std::fs::read(&file).unwrap(), b"milk, eggs, bread");
}
