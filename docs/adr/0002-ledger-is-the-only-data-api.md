# The ledger crate is the only way to read or write data

The workspace is split into `core` (domain types, no I/O), `import` (bank files → normalised statements, no database), `ledger` (schema, migrations, use cases, reports), and thin frontends: `ui` (GPUI), `mcp` (MCP server) and the `stacktite` binary. Frontends never run SQL; they call use-case methods on `Ledger`, such as `spending_summary` or `commit_import`. We chose this so the numbers an AI client gets through MCP always match what the app shows, and so the schema can change behind one interface.

## Consequences

- A report the UI needs and the MCP server doesn't (or the reverse) still lives in `ledger`, never in the frontend.
- The MCP server does not expose raw tables. Any free-form query tool must run on a separate read-only connection against curated views.
