# SQLite in WAL mode, opened directly by the app and by each MCP server process

Stacktite stores everything in one SQLite file (`rusqlite`, bundled) in WAL mode. AI clients (Claude Code, Claude Desktop, Codex, Pi) each start their own `stacktite mcp` process over stdio. Each of those processes opens the same file as the desktop app, with no daemon or IPC between them. WAL allows many readers and one writer across processes. The app notices writes from any process by polling the ledger's revision, which is built on `PRAGMA data_version`. We chose this so the MCP server works whether or not the app is running, so aggregations for charts stay fast, and so the user's data is a durable, universally readable file.

## Consequences

- Write transactions must stay short, because another process may be waiting on the lock (busy timeout: 5 s). `Ledger` enforces this: a write transaction exists only inside a synchronous closure, so it can't be held across an `await` or a frame.
- Schema changes go through forward-only migrations tracked in `user_version`. A build refuses to open a database whose schema is newer than it knows.
