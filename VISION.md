# Stacktite vision

Stacktite is the lifelong record of your financial life, kept in one file you own. You import the export files your bank already gives you (CSV, OFX, QFX), and a native desktop app shows your money as tables and charts. An MCP server lets AI clients (Claude Code, Claude Desktop, Codex, Pi) query the same data, using cloud or local models, so you can ask real questions about your finances and check every answer against your own records.

Your data stays in one file on your machine. Nothing is uploaded unless you choose an AI client that sends it somewhere, and Stacktite tells you exactly what each client asked for.

## The problem

Most people's financial picture is scattered across several banks, cards and savings accounts. The tools that join it up tend to ask for a lot in return:

- **Aggregator apps** want your bank credentials or an open-banking link, and keep a copy of every transaction on their servers.
- **Spreadsheets** keep the data private but are tedious: every month means pasting exports, fixing dates, and re-categorising the same coffee shop.
- **Asking an AI about your money** today means pasting statements into a chat window. The model sees everything, remembers nothing between sessions, and its arithmetic is unchecked.
- **None of it lasts.** Banks often show only a few years of history, and an app that shuts down takes your records with it.

Stacktite aims to be the private home for a lifetime of that data, and a source of answers you can check for the AI tools you already use.

## What Stacktite is

1. **A record that lasts.** Every account, transaction, category and rule lives in a single SQLite file in your data directory. It works offline, needs no account and can be backed up as one file. It is built to hold decades of history from every bank you have used, and to outlive any bank, app or AI vendor.
2. **An importer that respects messy data.** Bank exports are inconsistent. Stacktite parses CSV, OFX 1.x/2.x and QFX into normalised statements, fingerprints each transaction so re-importing an overlapping file never creates duplicates, and shows you what will change before anything is committed.
3. **A dashboard worth opening.** A fast, native GPUI app with a considered dark design: a home overview, a ledger table that stays smooth at tens of thousands of rows, import and review flows, per-account views, and charts for spending, income and balances over time.
4. **A trustworthy data source for AI.** `stacktite mcp` exposes curated, read-only tools and reports over MCP. An AI client can answer "how much did I spend on travel this year compared with last?" by calling the same report the app draws its chart from, so the number in the chat matches the number on screen, and comes with a reference that leads back to the transactions behind it.

## Principles

These decide arguments when the right answer isn't obvious.

- **Local first, always.** The app is fully useful with no network connection. No telemetry, no sync service, no Stacktite cloud. If sync ever exists, it will be something you bring (a folder you already sync), not something we host.
- **The file is the product.** The database is an ordinary SQLite file with a documented, versioned schema. You can open it with any SQLite tool, other tools can read it, and it will still be readable in thirty years. Schema changes are forward-only migrations, and an older build refuses to open a newer file rather than damage it.
- **One source of truth.** The `ledger` crate is the only code that reads or writes data (ADR-0002). The app, the MCP server and any future CLI call the same use cases, so they can never disagree.
- **Money is exact.** Amounts are integers in minor units with a currency attached. No floats, ever, and no silent conversion between currencies.
- **Every figure can be checked.** A number Stacktite gives an AI client comes from a ledger report and carries a reference to it. You can open the same report in the app and see the transactions that make it up. A figure that can't be traced is a bug.
- **AI reads; you decide.** AI clients get read-only access by default. When an AI suggests a change (a new category rule, a recategorised transaction), it becomes a proposal in the app's Review queue, and nothing changes until you accept it.
- **Privacy is visible, not assumed.** You choose what each AI client may see, and every MCP tool call is recorded in an audit log you can read in the app. Using a cloud model is your decision, made with a clear view of what leaves the machine.
- **Native and fast.** Startup, scrolling and filtering should feel instant. Heavy work runs off the UI thread, and aggregations happen in SQL, not in the view.

## How it fits together

```
bank exports ──▶ import ──▶ review ──▶ ledger (SQLite, WAL) ◀── stacktite mcp ◀── AI clients
 (CSV/OFX/QFX)   (parse,     (you        │                       (curated,         (Claude Code,
                 dedupe)     confirm)    ▼                        read-only,        Claude Desktop,
                                      desktop app                 audited)          Codex, Pi …)
                                    (tables, charts)
```

The app and each MCP server process open the same file directly; SQLite's WAL mode lets them share it without a background daemon (ADR-0001). The MCP server works whether or not the app is open, and the app notices changes made by any process and refreshes.

## What working with AI looks like

The goal is insight, not a chatbot bolted onto a spreadsheet. Some questions Stacktite should make easy to answer well:

- "What are my recurring subscriptions, and which ones went up in price this year?"
- "Why was October so expensive?"
- "How long would my savings last at my average monthly spend over the last six months?"
- "Find transactions that look like duplicates or refunds that never arrived."
- "Suggest category rules for my uncategorised transactions." (These land in Review as proposals.)

To make answers reliable, the MCP server offers:

- **Reports, not raw tables.** Tools such as spending by category over a period, cash flow, balances over time, recurring payments and merchant history. These do the arithmetic in the ledger so the model doesn't have to.
- **References, not just figures.** Every report result says which report produced it, over which period and with which filters, so the AI client can cite it and you can open the same view in the app.
- **Search.** Full-text search over payees and notes, and later semantic search, so "that bike shop in Bristol" finds the right merchant.
- **A guarded escape hatch.** A free-form query tool that runs on a separate read-only connection against curated views, for questions the reports don't cover.

### Cloud and local models

Stacktite doesn't run a model itself. It serves data to whichever MCP client you use, and that client decides where the model runs. The same tools work with Claude or GPT in the cloud and with a local model behind an MCP-capable client. Privacy settings let you match exposure to the model's location: for example, full detail for a local model, and amounts and categories without payee names or notes for a cloud one.

Local models are first-class, not a fallback. The tools are designed so that a small model running on your own machine picks the right one and gets the right answer, which makes full privacy a real choice.

## Non-goals

- **Direct bank connections.** No screen-scraping and no stored bank credentials. File import is the deliberate starting point; an open-banking importer could come later only if it keeps the data local.
- **A hosted service or multi-user product.** Stacktite is for one person (or one household) on their own machine.
- **Double-entry accounting or business bookkeeping.** It tracks what one person or household owns, owes and spends, not ledgers for accountants or tax filing.
- **An in-app AI that acts on its own.** Intelligence comes through the AI clients you choose, and changes always go through you.
- **Financial advice.** Stacktite helps you see your data clearly. A forecast shows where your own numbers lead; it doesn't tell you what to buy.

## Milestones

Rough order, not dates.

1. **Ledger and import** (0.1.0). Schema for accounts, transactions and categories; CSV import with deduplication and an import preview; the ledger table and the accounts list in the app.
2. **Making sense of it** (0.3.0). Categories, rules and monthly targets; the Review queue; the home overview, recurring payments and the first charts. Transfers between your own accounts are suggested in Review and linked once you confirm them, so they don't count as spending ([ADR-0007](docs/adr/0007-a-transfer-links-two-transactions.md)).
3. **MCP, read-only** (0.3.0). `stacktite mcp` with report tools whose results carry references, search, per-client privacy settings and the audit log, plus a Settings page for connecting clients.
4. **AI proposals** (0.3.0). MCP tools that let an AI suggest categories and rules, which arrive in Review for you to accept or reject.
5. **Every file, checked.** OFX and QFX import, and checking an account's balance against the bank's statement.
6. **Deeper insight.** Multi-currency views, finding suspicious transactions, and semantic search.

## Horizon

Beyond the milestones, in no fixed order. None of this is committed until it becomes a milestone, and all of it must hold to the principles above.

- **Whole net worth.** Investments, pensions, mortgages, loans and property alongside bank accounts and cards, so the file holds everything you own and owe.
- **Forward as well as back.** Forecasts and scenarios ("what if my rent rises 8%?"), computed in the ledger from your own history with the same exact arithmetic as the reports.
- **Any bank, without a parser from us.** For an export Stacktite doesn't recognise, you or an AI client describe how its columns map to a statement. The mapping arrives in Review, and once accepted it is saved as a format definition: a small file you can keep and share.
- **Standing questions.** An AI client proposes a watch, such as "tell me when a subscription goes up". Once you accept it, Stacktite checks it locally whenever the data changes, with no model involved.
- **An open format.** A published specification of the file, stable enough for other tools to rely on, with Stacktite as the reference implementation.
- **A shared household ledger.** Two people keeping one record, without a server between them.

## What success looks like

- A question that used to take an evening with a spreadsheet takes under a minute.
- Stacktite catches a price rise or a duplicate charge you would have missed.
- Ten years of history from five banks lives in one file, and you trust it enough to stop keeping the spreadsheet.
- Importing a month of statements from three banks takes under a minute, and re-importing the same file changes nothing.
- The app opens instantly and scrolls a decade of transactions without stutter.
- An AI client answers a real question about your finances correctly on the first try, and the figure it gives matches the app.
- A local model gets a fixed set of real questions right, with no data leaving the machine.
- Any figure in a chat can be traced back to its transactions in the app.
- You can read every request an AI client made and see exactly what it was sent.
- Your data is still yours, in a file you understand, long after you stop using Stacktite.

## Open questions

- How privacy settings are expressed: per client, per tool, per field, or as a few presets.
- Whether the audit log records full tool results or only the request and a summary.
- Whether semantic search uses sqlite-vec with a bundled local embedding model, or is left to the AI client.
- How a household shares one ledger without a server.
- How a reference in a chat leads back to the app: something you paste into the search palette, or a link the system opens.
- What the open format promises other tools: stable views they can read, or a schema they may also write to, which ADR-0002 rules out today.
- How holdings whose value moves without a transaction (investments, property) are valued while the app stays offline.
- Where an accepted watch reports what it finds, given the app has four places and Review is for proposals.
