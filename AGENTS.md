# AGENTS.md

Instructions for coding agents working in this repository. Read [README.md](README.md) for what Stacktite is and how it is laid out, and [VISION.md](VISION.md) for where it is going and the principles that settle design arguments.

If a rule here fights the task in front of you, say so plainly and get the developer's agreement before breaking it. Don't work around it quietly.

## Terminology

- **You**: the coding agent reading this file.
- **The developer**: the person directing your work in this repository. Questions, and anything this file says to ask about first, go to them.
- **The user**: the person who uses Stacktite and whose finances are in the database. The developer is usually a user too, so their real data is on the machine you are working on.
- **AI client**: an assistant connected to `stacktite mcp` to read the user's data, such as Claude Desktop or Codex. You may run in a program that can also be an AI client, but while you work on this repository you are not one: connect to `stacktite mcp` only on a throwaway database.

Domain terms (statement, fingerprint, posted date and so on) are defined in [GLOSSARY.md](GLOSSARY.md).

## Ways to hurt yourself

These mistakes do lasting damage or are hard to notice. Most are covered in more detail below.

1. **Touching the real database.** `cargo run` opens `$XDG_DATA_HOME/stacktite/stacktite.db`, which is the user's real financial data, and so does `cargo run -- mcp`. Always run the binary with a throwaway data directory, as the Commands section shows. On macOS and Windows the path can't be overridden yet, so don't run the binary there. Never read, copy or modify the real file, not even to look at it; tests use `Ledger::open_in_memory()` or a `tempfile` directory.
2. **Killing by pattern.** Never `pkill`, `killall` or `kill` a PID you found by matching a name or path such as `stacktite`. The user's own app may be running against their real database, perhaps in the middle of a write, and other agents and worktrees may be running their own copies. Kill only a PID you captured when you started the process.
3. **Editing a committed migration.** Migrations are forward-only. A user's database may already have run the old one, and it will never run your edit.
4. **Adding a network call.** No telemetry, analytics, crash reporting or fetches of any kind. The app must work fully offline.
5. **Printing to stdout from `stacktite mcp` code.** stdout carries the MCP protocol, and a stray line breaks every AI client connected to it.
6. **Calling `read` or `write` inside a `read` or `write` closure** when writing a use case in `ledger`. It panics by design, because it would otherwise deadlock.

## Commands

```sh
cargo build                                    # build the workspace
XDG_DATA_HOME="$(mktemp -d)" cargo run         # open the desktop app on a throwaway database (Linux)
XDG_DATA_HOME="$(mktemp -d)" cargo run -- mcp  # MCP server over stdio, on a throwaway database (Linux)
cargo test --workspace                         # all tests
cargo test -p stacktite-ledger                 # one crate's tests
cargo run -p stacktite-ui --example text_input # one component in a window; opens no database
cargo run -p stacktite-ui --example category_combobox -- [--changing]  # the category combobox at both sizes; opens no database, prints what it reports
cargo run -p stacktite-ui --example period_picker -- [--empty]  # the period picker over an in-memory ledger
cargo run -p stacktite-ui --example ledger_drill  # the Ledger opened on one category, over an in-memory ledger
cargo run -p stacktite-ui --example import_sheet -- [FILE] [--empty]  # the import sheet over an in-memory ledger
cargo run -p stacktite-ledger --example synthetic_ledger -- "$dir/stacktite/stacktite.db" 50000  # fills a new database for XDG_DATA_HOME="$dir"
cargo fmt --check                              # formatting
cargo clippy --workspace --all-targets -- -D warnings
```

On Linux every one of these needs the system libraries listed under [Linux](README.md#linux) in the README, or the build fails in `yeslogic-fontconfig-sys`. On NixOS, run them inside the `nix-shell` given there.

Before you call a change done, run `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings` and `cargo test --workspace`, and make sure all three pass. Run the smallest relevant test first while iterating.

The toolchain is recent stable Rust and the workspace uses edition 2024. There is no CI yet, so these local checks are the only gate.

## Hit every surface

The most likely defect is a change that works on the path you tested and is missing everywhere else. Before you call a change done, walk this list and say in your handoff which entries applied and what you did about each:

- **Frontends.** Does the MCP server need this as well as the app, or the other way round? Both reach data through ledger use cases, so decide for each frontend, even if the decision is "not yet".
- **Entry points.** A feature may be reached from a place, the ⌘1–⌘4 shortcuts, the search palette and the Review, Import and Settings actions. Fixing one is not fixing the feature.
- **States.** Empty, loading and error states, and the data changing underneath the view because another process wrote to the database (the view reloads when `Ledger::revision()` moves).
- **Money.** More than one currency, negative and zero amounts, and currencies with no or three decimal places (JPY, KWD).
- **Importers.** A change to statements, statement lines or fingerprints needs a decision for every bank format we parse.
- **Reverse states.** Every way in needs a way out and a way to see it: what the user can add, they can remove; what an AI client proposes, the user can accept or reject. A one-way door is a bug unless the design says otherwise.
- **Docs.** Check whether the change makes this file, the README, `VISION.md`, `GLOSSARY.md` or an ADR inaccurate. See [Keeping docs accurate](#keeping-docs-accurate).

## Architecture rules

The crate boundaries are deliberate. Don't cross them to save a few lines.

| Crate | May depend on | Must not |
| --- | --- | --- |
| `stacktite-core` | nothing but small utility crates | do any I/O |
| `stacktite-import` | `core` | touch the database or the filesystem; it parses the bytes it is handed |
| `stacktite-ledger` | `core` | know about the UI or MCP |
| `stacktite-ui`, `stacktite-mcp` | `ledger`, `core`, `import` | run SQL or open the database themselves |
| `stacktite` (binary) | `ui`, `mcp`, `ledger` | do more than pick the frontend, open the `Ledger` and hand it over |

- **The ledger is the only data API** (ADR-0002). Frontends call use-case methods on `stacktite_ledger::Ledger`, such as `list_accounts` or `list_transactions`. If a frontend needs a new query or report, add a use case to `ledger`, even if only one frontend uses it. This keeps the app and the MCP server reporting the same numbers.
- **One SQLite file, shared by several processes** (ADR-0001). The app and one `stacktite mcp` process per AI client open the same WAL-mode database with no daemon between them. Don't add a server, a lock file or IPC.

## Working in `ledger`

- Writes happen only inside `Ledger::write`, whose closure is synchronous. Keep write transactions short: another process may be waiting on the lock (busy timeout 5 s). Never do I/O, parsing or anything slow inside a write closure; prepare the data first.
- Helpers that a use case composes take `&Connection` or `&Transaction`, never `&Ledger`, so they can't nest a `read` or `write`.
- Use cases that load data for a view return the `Revision` they read at (see `read_with_revision`), so the view can tell when what it shows has gone stale.
- `Ledger` calls block on SQLite. The UI must call them from the background executor, never the main thread.
- **To change the schema, append a new entry to `MIGRATIONS`** in `crates/ledger/src/migrations.rs`. Foreign key actions such as `ON DELETE CASCADE` don't fire while a migration runs ([ADR-0004](docs/adr/0004-ids-are-never-reused.md)), so a migration that deletes parent rows must delete their children itself.
- **Ids are never reused** (ADR-0004). A table whose ids leave the ledger declares its key as `INTEGER PRIMARY KEY AUTOINCREMENT`.
- Only SQLite opens the live database file. Don't open it any other way in the app's process, not even to read, copy or show it (GPUI's `reveal_path` opens the path it is given): on Unix, closing that handle drops the locks SQLite holds on the file, and another process can then damage it. To copy the ledger, use `Ledger::back_up`.
- Aggregations for charts and reports belong in SQL, not in Rust loops over every row.

## Money

- Amounts are `stacktite_core::Money`: integers in minor units (pence, cents) with a `Currency`. Never use `f32`/`f64` for money, not even temporarily in a parser or a chart.
- Never add or compare amounts in different currencies without an explicit conversion step.
- Store amounts as integers in SQLite too.

## Importing

- Bank files are untrusted and inconsistent. Parsers must return errors rather than panic on malformed input, and must handle odd encodings, date formats, sign conventions and trailing junk.
- Each imported transaction gets a dedupe fingerprint, so re-importing an overlapping file must not create duplicates. [ADR-0003](docs/adr/0003-content-fingerprint-for-import-dedupe.md) defines the fingerprint and [ADR-0005](docs/adr/0005-each-stored-transaction-answers-for-one-line.md) the matching rules; read the one you are about to touch. Any change to fingerprinting needs a test showing that old imports still match.

## The MCP server

- Logs and diagnostics go to stderr, because stdout carries the MCP protocol.
- Tools read the ledger through `Server::read` in `crates/mcp/src/server.rs`. It keeps blocking calls off the runtime's only thread, so that a slow one doesn't hold up the others, and turns a failure or a panic into an answer. A call that fails is answered with a tool result marked `isError`, not a protocol error, because that is what a model reads and passes on. Its words come from `Unavailable` and never hold a path or a SQLite error, which go to stderr.
- Don't turn on `rmcp`'s `transport-io` feature: it compiles in tokio's networking. The server uses tokio's own stdin and stdout.
- Tools are read-only by default and expose curated reports and views, never raw tables. A free-form query tool must use a separate read-only connection against curated views.
- Respect the privacy policy and record every tool call in the audit log, once those exist. A tool that bypasses either is a bug.
- An AI client can only propose changes. Proposals go to the app's Review queue and change nothing until the user accepts them.
- The MCP server must work whether or not the desktop app is running.
- Tool names, descriptions and input schemas are written for a model to read: they decide which tool a client calls and what it passes. A change to them is a behaviour change even when no code moves. Say in your handoff how you checked that a model still picks the right tool with the right arguments (for example by connecting an AI client to a throwaway database), or that you didn't. Once an eval suite for them exists, run it, and add a case that fails before your fix whenever you fix how a model uses a tool.

## The desktop app

- The UI is built on raw GPUI, pinned exactly (`gpui` and `gpui_platform` at `=0.3.0`) because its API still moves. Don't change the version without being asked, and when you do, fix every break in the same change.
- On Linux only the Wayland backend builds: `x11` is off because `gpui_platform_linux` 0.3.0 needs `zed-xim =0.3.0`, which is not published. Don't try to turn it on.
- Don't add GPUI Kit or `gpui-component`; their styling fights the design. The text input, with IME, and the category combobox are our own (`crates/ui/src/input.rs`, `crates/ui/src/category_combobox.rs`): extend them, don't replace them. `gpui-base` builds on official `gpui` from 1.0.0, but we chose not to use it for the combobox: its own leaves the matching, the list and the styling to the app, and it pins `gpui` exactly, so our `gpui` version would wait for its releases. If another behaviour of that size is needed, check what `gpui-base` would do for it, and ask first.
- The design reference is the **stacktite** Paper file, page "Design system": <https://app.paper.design/file/01M9KXSZTZJCSFPMXKHQN434RN/p-1-0>. It holds the foundations and design tokens (colours, type scale, spacing, radii, column widths; Inter and JetBrains Mono) and a spec board for each component and screen. Each spec board ends with its rules; follow them.
- The app has exactly four places in the nav: Home, Ledger, Trends and Accounts (⌘1–⌘4). Review is a sheet that opens over any place, MCP settings live in Settings, and Review, Import and Settings are actions at the foot of the sidebar, not places. Adding a fifth place is a design change, not a code decision. Shortcuts written with ⌘ use Ctrl off macOS, as the input's key bindings do.
- When the Paper MCP tools are available, take exact sizes, colours and spacing from the design with them (tokens, `get_computed_styles`, `get_jsx`), not from screenshots.
- Views get small view models from the ledger. Don't hold rows or connections in views.
- Views don't poll the ledger themselves. Each observes the app's one `LedgerWatch` and keeps a `Freshness` to decide when to reload, and the app's writes go through `LedgerWatch::write` so every view reloads at once (`crates/ui/src/watch.rs`).
- A change the user can undo goes through the app's one `Changes` (`crates/ui/src/changes.rs`), whichever view makes it. It runs changes in the order they were made and holds the last one for ⌘Z.
- Views don't handle `SchemaTooNew`. Once any ledger call is refused with it, the shell draws the "Updated while open" board in place of everything else. Draw anything that opens over the app, such as a sheet or dialog, inside the shell's window so that it is replaced too.
- Model anything with phases, such as loading or a multi-step sheet, as one enum whose variants hold only the data that phase has, as `Load` does in `crates/ui/src/places/ledger.rs`. Don't spread the phase over booleans and `Option`s that have to be reset together.
- Background work can finish after the user has moved on. Before applying a result, check that it answers the latest request, as `fetch_more` in the same file does with `generation`, and drop it if it doesn't.
- Draw only when something has changed. Don't call `cx.notify()` or `window.request_animation_frame()` on a timer or every frame: GPUI renders on the GPU, and an animation that never stops keeps it busy and drains the battery. An animation that runs only while something happens, such as a short transition, is fine. The ledger watch's once-a-second check is fine too, because it notifies only when the revision has moved.
- Long lists, such as an account's transactions, render only the rows on screen. Use GPUI's `uniform_list` for rows of one height or `list` for rows of varying height, rather than building an element for every row.
- Before you hand back a change the user can see, run the app on a throwaway database (see Commands) and use the feature as someone would. Compare layout, spacing, type and every state with its spec board, and fix what is off. Put only synthetic data in that database. If you can't run the app or can't see its window, for example because there is no display or the desktop refuses scripted screenshots (GNOME does), say so in your handoff and list what the developer should check by eye, rather than skipping the check without a word.
- Keep UI logic testable without a window, as `crates/ui/src/input/edit.rs` does. GPUI's own test harness (`TestAppContext`) is not available here: its `test-support` feature turns on `x11`. When a test does need a window, `gpui_platform::headless()` opens one that lays out and takes keys without a display on Linux, as the shell's tests in `crates/ui/src/lib.rs` do.

## GPUI documentation

- Check the API before writing or changing GPUI code. Don't guess it from memory or from other projects.
- Use the docs for the exact version pinned here first. `cargo doc -p gpui` builds them into `target/doc/gpui/`, and the source they come from is in `~/.cargo/registry/src/*/gpui-0.3.0/`, where you can search it directly. They always match the code you compile against.
- Use <https://gpui.rs/docs/> for guides and concepts that the API docs don't explain. It may describe a different release, so when it disagrees with the pinned crate, the crate wins.

## Privacy and data

- Never commit real financial data. Test fixtures and examples use synthetic accounts, payees and amounts.
- This repository is public, and anything pushed stays in its history. Keep these out of files, commit messages and PR text: secrets and tokens; screenshots, logs or bank file headers taken from real data; home directory paths and machine names (tests use made-up ones, such as `/home/sam`); links to or quotes from private chats and agent sessions; and handoff notes. Read `git diff --cached` with this list in mind before you commit.
- The rules on the real database and on network calls are in [Ways to hurt yourself](#ways-to-hurt-yourself).

## Code style

- Library crates define errors with `thiserror`. `anyhow` is only for the `stacktite` binary.
- Shared dependencies go in `[workspace.dependencies]` in the root `Cargo.toml`, and crates refer to them with `.workspace = true`. Ask before adding a new dependency.
- Lints are set once in `[workspace.lints]` in the root `Cargo.toml`. Every crate, including any new one, must opt in with `[lints] workspace = true` in its `Cargo.toml`. `unsafe_code` is forbidden there: don't write `unsafe`, and don't loosen the lint.
- Don't write comments. There are two exceptions: a comment that holds nothing but a URL, such as a link to the Paper design, an upstream source or an external bug report; and a licence credit for code that follows or copies someone else's, naming the source, its licence and its URL. This applies to doc comments (`///`, `//!`, `#[doc]`) and to comments in TOML, CSS and other files too. A reason the code can't show goes in the commit message or an ADR.
- Tests live next to the code in a `#[cfg(test)] mod tests`. Name tests as sentences about behaviour (`failed_write_rolls_back`, `refuses_a_database_from_a_newer_build`). Every behaviour change comes with a test.
- Aim to keep a Rust file under 800 lines, not counting tests, and never take one past 1,500. If a file is already past 1,500, move the part you are changing into its own module first, in its own commit, so the file only ever shrinks. Don't split a file under the limit that reads well as one piece.
- Write docs, UI copy and commit messages in plain British English ("normalised", "categorise").

## Commits

- Imperative summary line under about 60 characters, such as `Add Ledger::read_with_revision`. Add a body when the reason isn't obvious; it explains why, not what.
- One logical change per commit. Don't commit, push or rewrite history unless asked.
- Stacktite's tickets live in its own project in Linear (team Slime). The team's other projects belong to a different product and share the `SLI-` prefix, so check a ticket's project before you cite or close it.
- Name the Linear tickets a change completes with `Fixes SLI-123` (one line per ticket) in the commit body and the PR description. `Refs` only links a ticket; Linear won't close it.
- Whoever merges work into `main` moves every ticket it completes to Done in Linear in the same step. Linear only closes tickets on merged PRs, so a branch merged locally closes none, and a PR whose branch names several tickets may close none either. Check each ticket's "Done when" list first, and leave a ticket open if any item isn't met.

## Decisions and local files

- `docs/adr/` holds the architecture decision records. Read the ones that touch your change before changing storage, crate boundaries, import matching or ids. When you make a decision that is hard to reverse, propose a new ADR.
- `.agents/skills/` holds locally installed agent skills. It is gitignored, so it may be missing from a fresh clone.

If you settle on a domain term (for example, what counts as a "transfer"), record it in [GLOSSARY.md](GLOSSARY.md).

## Keeping docs accurate

- Link to the ADR, the code or the Paper board rather than copying or listing what is there. Anything that can drift will drift: a catalogue of ADRs, spec boards, files or migration numbers goes stale the first time someone adds one.
- When a rule or definition in this file, the README or `GLOSSARY.md` changes, rewrite the affected text. Don't append a second account of the new behaviour next to the old one. An ADR is a record, so a changed decision gets a new ADR that supersedes the old one.
- Before adding a paragraph, ask what an agent or maintainer would get wrong without it. If reading the code answers the question, leave it out.
