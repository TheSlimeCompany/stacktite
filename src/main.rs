use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Context, Result};
use stacktite_ledger::Ledger;
use stacktite_ui::Unopened;

const USAGE: &str = "\
Usage: stacktite [COMMAND]

Commands:
  (none)   Open the desktop app
  mcp      Run the MCP server over stdio (for Claude Code, Claude Desktop, Codex, Pi)
  help     Show this message";

fn main() -> ExitCode {
    match run() {
        Ok(code) => code,
        Err(err) => {
            report(&err);
            ExitCode::FAILURE
        }
    }
}

fn report(err: &anyhow::Error) {
    eprintln!("stacktite: {err:#}");
}

fn run() -> Result<ExitCode> {
    let mut args = std::env::args().skip(1);
    match args.next().as_deref() {
        None => Ok(open_app()),
        Some("mcp") => {
            eprintln!("stacktite mcp: not implemented yet");
            Ok(ExitCode::FAILURE)
        }
        Some("help" | "-h" | "--help") => {
            println!("{USAGE}");
            Ok(ExitCode::SUCCESS)
        }
        Some(other) => {
            eprintln!("stacktite: unknown command {other:?}\n\n{USAGE}");
            Ok(ExitCode::from(2))
        }
    }
}

fn open_app() -> ExitCode {
    let (unopened, err) = match database_path() {
        Ok(path) => match Ledger::open(&path) {
            Ok(ledger) => {
                stacktite_ui::run(ledger);
                return ExitCode::SUCCESS;
            }
            Err(err) => (
                Unopened::ledger(&path, &err),
                anyhow::Error::new(err).context("opening the ledger"),
            ),
        },
        Err(err) => (Unopened::no_home_folder(), err),
    };
    report(&err);
    stacktite_ui::run_unopened(unopened);
    ExitCode::FAILURE
}

fn database_path() -> Result<PathBuf> {
    let dirs = directories::ProjectDirs::from("", "", "stacktite")
        .context("could not find a home directory for the data file")?;
    Ok(dirs.data_dir().join("stacktite.db"))
}
