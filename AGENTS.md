# AGENTS.md

Instructions for coding agents working in this repository. Read [README.md](README.md) for what Stacktite is and how it is laid out, and [VISION.md](VISION.md) for where it is going and the principles that settle design arguments.

## Commands

```sh
cargo build                                  # build the workspace
cargo run                                    # open the desktop app
cargo run -- mcp                             # MCP server over stdio (not implemented yet)
cargo test --workspace                       # all tests
cargo test -p stacktite-ledger               # one crate's tests
cargo fmt --check                            # formatting
cargo clippy --workspace --all-targets -- -D warnings
```

Before you call a change done, run `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings` and `cargo test --workspace`, and make sure all three pass. Run the smallest relevant test first while iterating.

The toolchain is recent stable Rust and the workspace uses edition 2024. There is no CI yet, so these local checks are the only gate.

## Architecture rules

The crate boundaries are deliberate. Don't cross them to save a few lines.

| Crate | May depend on | Must not |
| --- | --- | --- |
| `stacktite-core` | nothing but small utility crates | do any I/O |
| `stacktite-import` | `core` | touch the database or the filesystem; it parses the bytes it is handed |
| `stacktite-ledger` | `core` | know about the UI or MCP |
| `stacktite-ui`, `stacktite-mcp`, `stacktite` (binary) | `ledger`, `core`, `import` | run SQL or open the database themselves |

- **The ledger is the only data API** (ADR-0002). Frontends call use-case methods on `stacktite_ledger::Ledger`, such as `spending_summary` or `commit_import`. If a frontend needs a new query or report, add a use case to `ledger`, even if only one frontend uses it. This keeps the app and the MCP server reporting the same numbers.
- **One SQLite file, shared by several processes** (ADR-0001). The app and one `stacktite mcp` process per AI client open the same WAL-mode database with no daemon between them. Don't add a server, a lock file or IPC.

## Working in `ledger`

- Writes happen only inside `Ledger::write`, whose closure is synchronous. Keep write transactions short: another process may be waiting on the lock (busy timeout 5 s). Never do I/O, parsing or anything slow inside a write closure; prepare the data first.
- Never call `read` or `write` on any `Ledger` from inside a `read` or `write` closure. It panics by design, because it would otherwise deadlock. Helpers that a use case composes take `&Connection` or `&Transaction`, never `&Ledger`.
- Use cases that load data for a view return the `Revision` they read at (see `read_with_revision`), so the view can poll `Ledger::revision()` and reload when it changes.
- `Ledger` calls block on SQLite. The UI must call them from the background executor, never the main thread.
- **Migrations are forward-only.** Append a new entry to `MIGRATIONS` in `crates/ledger/src/migrations.rs`. Never edit, reorder or delete a migration that has been committed: a user's database may already have run it.
- Aggregations for charts and reports belong in SQL, not in Rust loops over every row.

## Money

- Amounts are `stacktite_core::Money`: integers in minor units (pence, cents) with a `Currency`. Never use `f32`/`f64` for money, not even temporarily in a parser or a chart.
- Never add or compare amounts in different currencies without an explicit conversion step.
- Store amounts as integers in SQLite too.

## Importing

- Bank files are untrusted and inconsistent. Parsers must return errors rather than panic on malformed input, and must handle odd encodings, date formats, sign conventions and trailing junk.
- Each imported transaction gets a dedupe fingerprint, so re-importing an overlapping file must not create duplicates. Any change to fingerprinting needs a test showing that old imports still match.

## The MCP server

- stdout carries the MCP protocol. Never print to stdout from `stacktite mcp` code paths; logs and diagnostics go to stderr.
- Tools are read-only by default and expose curated reports and views, never raw tables. A free-form query tool must use a separate read-only connection against curated views.
- Respect the privacy policy and record every tool call in the audit log, once those exist. A tool that bypasses either is a bug.
- An AI client can only propose changes. Proposals go to the app's Review queue and change nothing until the user accepts them.
- The MCP server must work whether or not the desktop app is running.

## The desktop app

- The UI is built on raw GPUI, pinned exactly (`gpui = "=0.3.0"`) because its API still moves. Don't change the version without being asked, and when you do, fix every break in the same change.
- Don't add GPUI Kit or `gpui-component`; their styling fights the design. If a behaviour such as text input with IME or a combobox is needed, check whether a `gpui-base` release built on official `gpui` exists, and ask first.
- The design reference is the **stacktite** Paper file, page "Design system": <https://app.paper.design/file/01M9KXSZTZJCSFPMXKHQN434RN/p-1-0>. It holds the foundations and design tokens (colours, type scale, spacing, radii, column widths; Inter and JetBrains Mono) and specs for the nav, buttons, inputs, ledger row, category row, review sheet, empty state, period picker, Ledger header (drill-down), account row, recurring payment row, rule offer, import sheet, search palette, Settings · MCP and charts. Each spec board ends with its rules; follow them.
- The app has exactly four places in the nav: Home, Ledger, Trends and Accounts (⌘1–⌘4). Review is a sheet that opens over any place, MCP settings live in Settings, and Review, Import and Settings are actions at the foot of the sidebar, not places. Adding a fifth place is a design change, not a code decision.
- When the Paper MCP tools are available, take exact sizes, colours and spacing from the design with them (tokens, `get_computed_styles`, `get_jsx`), not from screenshots.
- Views get small view models from the ledger. Don't hold rows or connections in views.

## GPUI documentation

- Check the API before writing or changing GPUI code. Don't guess it from memory or from other projects.
- Use the docs for the exact version pinned here first. `cargo doc -p gpui` builds them into `target/doc/gpui/`, and the source they come from is in `~/.cargo/registry/src/*/gpui-0.3.0/`, where you can search it directly. They always match the code you compile against.
- Use <https://gpui.rs/docs/> for guides and concepts that the API docs don't explain. It may describe a different release, so when it disagrees with the pinned crate, the crate wins.

## Privacy and data

- Never commit real financial data. Test fixtures and examples use synthetic accounts, payees and amounts.
- Never add telemetry, analytics, crash reporting or any network call. The app must work fully offline.
- Never read, copy or modify the user's real database (`~/.local/share/stacktite/stacktite.db` on Linux) while developing. Use `Ledger::open_in_memory()` or a `tempfile` directory.

## Code style

- Library crates define errors with `thiserror`. `anyhow` is only for the `stacktite` binary.
- Shared dependencies go in `[workspace.dependencies]` in the root `Cargo.toml`, and crates refer to them with `.workspace = true`. Ask before adding a new dependency.
- Lints are set once in `[workspace.lints]` in the root `Cargo.toml`. Every crate, including any new one, must opt in with `[lints] workspace = true` in its `Cargo.toml`. `unsafe_code` is forbidden there: don't write `unsafe`, and don't loosen the lint.
- Public items get doc comments that explain what they guarantee and why, as the existing code does. Module docs state the module's role and what it must not do.
- Tests live next to the code in a `#[cfg(test)] mod tests`. Name tests as sentences about behaviour (`failed_write_rolls_back`, `refuses_a_database_from_a_newer_build`). Every behaviour change comes with a test.
- Write docs, comments, UI copy and commit messages in plain British English ("normalised", "categorise").

## Commits

- Imperative summary line under about 60 characters, such as `Add Ledger::read_with_revision`. Add a body when the reason isn't obvious; it explains why, not what.
- One logical change per commit. Don't commit, push or rewrite history unless asked.
- Name the Linear tickets a change completes with `Fixes SLI-123` (one line per ticket) in the commit body and the PR description. `Refs` only links a ticket; Linear won't close it.
- Whoever merges work into `main` moves every ticket it completes to Done in Linear in the same step. Linear only closes tickets on merged PRs, so a branch merged locally closes none, and a PR whose branch names several tickets may close none either. Check each ticket's "Done when" list first, and leave a ticket open if any item isn't met.

## Decisions and local files

- `docs/adr/` holds the architecture decision records. ADR-0001 covers the shared SQLite file and ADR-0002 the ledger as the only data API. Read them before changing storage or crate boundaries. When you make a decision that is hard to reverse, propose a new ADR.
- `.agents/skills/` holds locally installed agent skills (domain modelling, codebase design, Rust best practices). It is gitignored, so it may be missing from a fresh clone.

If you settle on a domain term (for example, what counts as a "transfer" or a "pending" transaction), record it in `GLOSSARY.md` at the root, creating the file if it doesn't exist yet.
