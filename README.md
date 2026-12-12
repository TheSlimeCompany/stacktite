# Stacktite

A local-first personal finance desktop app. You import your bank's export files, and Stacktite keeps your accounts and transactions in a single SQLite file on your machine. An MCP server lets AI clients (Claude Code, Claude Desktop, Codex, Pi) read the same data, so their answers match what the app shows.

> **Status:** early development. The app opens an empty window, and `stacktite mcp` is not implemented yet.

## Building and running

You need a recent stable Rust toolchain (the workspace uses edition 2024).

```sh
cargo run              # open the desktop app
cargo run -- mcp       # run the MCP server over stdio (not implemented yet)
cargo run -- help      # show usage
cargo test             # run the tests
```

### Linux

The desktop app uses GPUI's Wayland backend (there is no X11 build yet), which links against system libraries found through `pkg-config`: fontconfig, freetype, wayland and libxkbcommon. At run time it also loads the Vulkan loader. Install them with your distribution's package manager, for example on Debian or Ubuntu:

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

The database runs in WAL mode, so the desktop app and several MCP server processes can open it at the same time without a background daemon. Schema changes are forward-only migrations, and a build refuses to open a database whose schema is newer than it knows.

## Workspace layout

| Crate | Path | Role |
| --- | --- | --- |
| `stacktite` | `src/` | The binary: opens the app, or runs the MCP server with `stacktite mcp` |
| `stacktite-core` | `crates/core` | Domain types (money, accounts, transactions, categories, rules). No I/O. |
| `stacktite-import` | `crates/import` | Turns bank exports (CSV, OFX, QFX) into normalised statements. Never touches the database. |
| `stacktite-ledger` | `crates/ledger` | The SQLite schema, migrations, use cases and reports. The only data API. |
| `stacktite-ui` | `crates/ui` | The GPUI desktop app |
| `stacktite-mcp` | `crates/mcp` | The MCP server, with its privacy policy and audit log |

The frontends (`ui`, `mcp` and the binary) never run SQL. They call use-case methods on `stacktite_ledger::Ledger`, so the schema can change behind one interface and every frontend reports the same numbers.
