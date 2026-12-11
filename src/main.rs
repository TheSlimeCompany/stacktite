use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Context, Result};
use stacktite_ledger::Ledger;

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
            eprintln!("stacktite: {err:#}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<ExitCode> {
    let mut args = std::env::args().skip(1);
    match args.next().as_deref() {
        None => {
            let ledger = Ledger::open(&database_path()?).context("opening the ledger")?;
            stacktite_ui::run(ledger);
            Ok(ExitCode::SUCCESS)
        }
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

/// `$XDG_DATA_HOME/stacktite/stacktite.db` on Linux; the platform equivalent elsewhere.
fn database_path() -> Result<PathBuf> {
    let dirs = directories::ProjectDirs::from("", "", "stacktite")
        .context("could not find a home directory for the data file")?;
    Ok(dirs.data_dir().join("stacktite.db"))
}
