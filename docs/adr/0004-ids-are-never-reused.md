# Row ids are never reused: tables whose ids leave the ledger use AUTOINCREMENT

A plain SQLite `INTEGER PRIMARY KEY` hands out one more than the highest id in the table, so after the newest row is deleted its id is given to the next row that is inserted. Ids do not stay inside the ledger. They go to views, to the Review queue, to the audit log and to MCP clients, which may hold one for a long time: a proposal that says "recategorise transaction 41" must never land on a different transaction because 41 was deleted and reused in between.

So every table whose ids leave the ledger declares its key as `INTEGER PRIMARY KEY AUTOINCREMENT`. SQLite then records the highest id the table has ever used in `sqlite_sequence`, and a deleted row's id is never handed out again. This starts with `accounts` and `transactions`, rebuilt by migration 3. A later table that hands out ids (rules, categories, proposals and so on) follows the same rule from its first migration, and a table whose ids never leave the ledger may leave it out, saying so in its migration comment.

We considered two alternatives and rejected both:

- **Never hard-delete rows.** It would make reuse impossible, but it constrains every later feature that removes data: deleting an account, undoing an import, and the user's right to erase their own data would each need a tombstone and a filter on every query.
- **Accept reuse.** Every holder of an id (the UI, the Review queue, the audit log, every MCP client) would have to cope with an id that now names something else, usually by also keeping a copy of what it pointed at. That is many places to get wrong, against one place to get right.

## The rebuild

SQLite cannot add `AUTOINCREMENT` to an existing table, so migration 3 rebuilds both tables, copying every row with its id as it is. Each new table is created under a temporary name, filled with `INSERT ... SELECT`, and the old one dropped before the new one is renamed to the real name. The old table is never renamed aside: since SQLite 3.26, a rename rewrites foreign keys in other tables, so `transactions` would end up referring to the renamed old `accounts`. The same migration tightens the schema checks (real calendar dates from 0001-01-01 to 9999-12-31, and account names without the edge whitespace that Rust's `str::trim` removes), because a table is only rebuilt once. A row that breaks the new checks fails the migration, and the database stays at version 2 with every row intact.

Dropping a table that others refer to needs foreign keys off, and `PRAGMA foreign_keys` cannot change inside a transaction. The migration runner therefore turns foreign keys off before opening each migration's transaction, runs `PRAGMA foreign_key_check` before committing, and rolls back if it reports any row. It puts the connection's setting back afterwards, whether the migration succeeded or not. Every migration runs this way, so a later rebuild needs nothing special. The cost is that foreign key actions such as `ON DELETE CASCADE` don't fire inside a migration: one that relies on them leaves orphan rows, and the check then rolls it back. A migration that deletes parent rows must delete their children itself.

## Consequences

- Each insert into such a table also updates its row in `sqlite_sequence`. The cost is small beside the insert itself, and it happens inside the same write transaction.
- Ids can have gaps, and nothing may rely on them being dense. Code must not assume that the highest id is the number of rows.
- The sequence only moves forward. A table's highest id is remembered even if every row is deleted.
- Rebuilding such a table later must copy ids as they are, follow the same create, copy, drop, rename order, and carry the table's `sqlite_sequence` value across. Copying the ids alone is not enough: if the newest rows were deleted before the rebuild, the new table's sequence would restart from the highest id still present, and their ids could be handed out again.
