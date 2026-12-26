# Stacktite

A lifelong record of your financial life, kept in one SQLite file you own. You import the export files your bank already gives you, and a native desktop app shows your accounts and transactions. An MCP server lets AI clients (Claude Code, Claude Desktop, Codex, Pi) read the same data, so you can check every answer they give against your own records. [VISION.md](VISION.md) says where it is going and why.

> **Status:** 0.1.0, the first release. The app opens on a sidebar with its four places. The Ledger lists every transaction, newest first, and Accounts lists your accounts with their balances and lets you add one; opening an account shows the Ledger with only its transactions, under its balance, money in, money out and last import, and is where you edit or delete it and undo an import. Home and Trends have no content yet. You can import a bank's CSV export from the sidebar or with ⌘I (Ctrl-I on Linux and Windows): the import sheet asks which column holds what, remembers the answer for the account, and shows what the file would add before adding it. Lines already imported are skipped, so importing the same or an overlapping file again adds nothing twice. Settings shows where the ledger is stored and saves a copy of it as a backup. OFX and QFX import, categorising transactions and `stacktite mcp` are not implemented yet.

## Building and running

You need a recent stable Rust toolchain (the workspace uses edition 2024).

```sh
cargo run              # open the desktop app on your real database
cargo run -- mcp       # run the MCP server over stdio (not implemented yet)
cargo run -- help      # show usage
cargo test --workspace # run every crate's tests
```

`cargo run` opens your real `stacktite.db` (see [Where your data lives](#where-your-data-lives)). To try a build you are working on without touching it, point Linux at a throwaway data directory:

```sh
XDG_DATA_HOME="$(mktemp -d)" cargo run
```

On macOS and Windows the data directory can't be overridden yet, so a development build there always opens the real file.

### Linux

The desktop app needs a Wayland session to run: there is no X11 build yet, so on an X11 desktop, over SSH or from a service it says so on stderr and exits. It uses GPUI's Wayland backend, which links against system libraries found through `pkg-config`: fontconfig, freetype, wayland and libxkbcommon. At run time it also loads the Vulkan loader. Install them with your distribution's package manager, for example on Debian or Ubuntu:

```sh
sudo apt install pkg-config libfontconfig-dev libfreetype-dev libwayland-dev libxkbcommon-dev libvulkan1
```

On NixOS, open a shell that provides them, and puts the ones loaded at run time on `LD_LIBRARY_PATH`, then use `cargo` as usual inside it:

```sh
nix-shell -E 'with import <nixpkgs> {}; mkShell {
  packages = [ pkg-config fontconfig freetype wayland libxkbcommon vulkan-loader ];
  LD_LIBRARY_PATH = lib.makeLibraryPath [ wayland libxkbcommon vulkan-loader ];
}'
```

## Where your data lives

Everything is stored in one SQLite database, `stacktite.db`, in the platform's data directory:

- Linux: `$XDG_DATA_HOME/stacktite/` (usually `~/.local/share/stacktite/`)
- macOS: `~/Library/Application Support/stacktite/`
- Windows: `%APPDATA%\stacktite\data\`

On Linux and macOS, only you can open the directory when Stacktite creates it. A directory that already exists keeps its permissions, so to close one made by an earlier version, run `chmod 700` on it.

The database runs in WAL mode, so the desktop app and several MCP server processes can open it at the same time without a background daemon. Schema changes are forward-only migrations, and a build refuses to open, read or write a database whose schema is newer than it knows. An app that is open when a newer build upgrades the database stops using it and asks to be restarted.

If the app can't open the database when it starts, a window says why and what to do. The error itself goes to stderr.

To back up your data, open Settings at the foot of the sidebar (⌘, on macOS, Ctrl-, elsewhere) and choose **Copy the database file…**. It saves everything in the ledger as one complete file, even while Stacktite or an MCP server is writing. On Linux and macOS only you can read the copy, but it isn't encrypted, so keep it somewhere you trust. If Stacktite is killed, or quits while the last of a copy is being written to a slow disk, it can leave a file whose name starts with `stacktite-copy-` and ends in `.partial` or `.partial-journal`, which you can delete. Don't copy `stacktite.db` yourself while Stacktite is open: a `stacktite.db-wal` file beside it can hold changes that are not in the main file yet.

To go back to a copy, close Stacktite and every `stacktite mcp`, move `stacktite.db` and any `stacktite.db-wal` and `stacktite.db-shm` out of the data directory, and put the copy there as `stacktite.db`.

## Workspace layout

| Crate | Path | Role |
| --- | --- | --- |
| `stacktite` | `src/` | The binary: opens the app, or runs the MCP server with `stacktite mcp` |
| `stacktite-core` | `crates/core` | Domain types: money, dates, accounts, transactions and statements. No I/O. |
| `stacktite-import` | `crates/import` | Builds normalised statements with a dedupe fingerprint per transaction. Reads CSV exports with a column mapping; OFX and QFX are still to come. Never touches the database. |
| `stacktite-ledger` | `crates/ledger` | The SQLite schema, migrations and use cases. The only data API. |
| `stacktite-ui` | `crates/ui` | The GPUI desktop app |
| `stacktite-mcp` | `crates/mcp` | The MCP server, which will also own the privacy policy and the audit log of tool calls. Empty so far. |

The frontends (`ui`, `mcp` and the binary) never run SQL. They call use-case methods on `stacktite_ledger::Ledger`, so the schema can change behind one interface and every frontend reports the same numbers.

## Further reading

- [VISION.md](VISION.md): what Stacktite is for, its principles and milestones.
- [GLOSSARY.md](GLOSSARY.md): what the domain terms mean.
- [docs/adr/](docs/adr/): the architecture decisions and why they were made.
- [AGENTS.md](AGENTS.md): rules for coding agents working in this repository, which are a useful checklist for human contributors too.
