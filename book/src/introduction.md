# Introduction

**graphersal-server** is a self-hosted graph database for AI agents and teams. It serves many
[Graphersal](https://graphersal.dev) databases from one process and one directory on disk.
People use its web UI, programs its HTTP API, agents its MCP endpoint.

![The server's web UI: the databases with their state, memory and size](images/web-ui-databases.png)

## Why it is worth a try

- **A real graph engine.** Each database is a full Graphersal graph, written in Rust: GQL (the
  ISO standard) and Gremlin on the same engine, Rhai scripts around the queries, vector search
  and local embeddings, schemas, property indexes, a query optimizer and `profile()`.
- **Fast and compact.** An indexed lookup answers in 0.29 ms over HTTP. A graph of 1M vertices
  and 10M edges loads in about 90 s and takes 2.7 GiB of memory and 0.47 GB on disk
  ([Performance](features.md#performance)).
- **Your data stays safe.** Atomic queries, a write-ahead log on every commit, point-in-time
  history, verified backups, verify and repair, recovery after a crash.
- **Ready for agents.** One MCP endpoint serves every database an agent may see. Per-database
  instructions and tools, read-only switches, query limits and timeouts make it safe to let an
  agent query your data.
- **Ready for a team.** Users and tokens, read and write grants per database, a web UI with a
  playground for every database, an admin API with OpenAPI descriptions, a console.
- **Installed and running in a minute.** One command installs one self-contained binary (a
  download of about 25 MB): no JVM, no runtime, no cluster, no external services. `init` and
  `start`, and the server runs with safe defaults: access control on, the first admin token
  printed, the loopback address. Idle, it takes about 12 MB of memory. Everything it keeps
  lives in one directory.

The [Feature Tour](features.md) shows all of it in one page.

## A first look

Every loaded database has the Graphersal playground: a query editor for GQL and Gremlin, the
results as a table, a drawing of the graph, the schema, the query plan and the Store's history.

![The playground of a database: a GQL query, its results and the graph](images/playground-gql.png)

## Who it is for

- **Operators** who run graph databases for a team, a product or a fleet of agents. Start with
  [Installation](getting_started/installation.md) and [First Start](getting_started/first_start.md).
- **Developers and programs** that query the databases. Read [HTTP Clients and
  OpenAPI](guide/http_clients.md).
- **AI agents** and the people who connect them. Read [MCP](guide/mcp.md).
- **Anyone fixing a problem.** Go to [Troubleshooting](troubleshooting.md).

The [Command Cheat Sheet](cheat_sheet.md) lists every console command as a copy-paste line.

## Relation to Graphersal

Graphersal is an in-memory graph database and traversal engine in Rust, with persistent Stores,
a browser playground and an MCP endpoint. You can embed it in your own program as a library, or
use its command line, whose dev server serves ONE graph on a developer's machine.
graphersal-server is the server for many graphs and many people: it adds the server directory,
the registry of databases, users and grants, backups, MCP for many databases and the admin
tools.

graphersal-server uses the Graphersal crates from crates.io (`graphersal`, `graphersal-serve`,
`graphersal-session`, `graphersal-mcp`), pinned to one exact version. The query languages, the
playground, the Store format and the MCP tools are Graphersal's: its book at
<https://graphersal.dev> describes them in depth.

## Versions

graphersal-server follows semantic versioning. Before 1.0, a minor version (0.3 to 0.4) may
change commands, files or routes; every such change is listed in the [release
notes](release_notes/index.md). The public HTTP API (`/api/v1/`) removes nothing without a
deprecation window of at least two minor releases; the [Compatibility
Policy](compatibility.md) has the rules for every surface. Each release is built on one exact
Graphersal version.

## Reading this book

The book is online at <https://server.graphersal.dev/docs/>. Its source is in the repository
(`book/src/`); to read the book of the version you run, build it from that version's checkout:

```bash
mdbook serve book --open
```
