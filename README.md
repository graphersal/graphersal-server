# graphersal-server

**A fast, full-featured graph database server in Rust.** Point your app at it over HTTP and query
in GQL (the ISO standard) or Gremlin, or connect an AI agent to its built-in MCP endpoint. It is
crash-safe: every commit is on disk before anyone can read it. One small binary serves as many
databases as you need, with a web UI, users and permissions, verified backups, and vectors next to
the graph for GraphRAG.

[![crates.io](https://img.shields.io/crates/v/graphersal-server.svg)](https://crates.io/crates/graphersal-server)
[![Release](https://img.shields.io/github/v/release/graphersal/graphersal-server)](https://github.com/graphersal/graphersal-server/releases/latest)
[![License](https://img.shields.io/badge/license-Apache--2.0-blue.svg)](LICENSE-APACHE)

**[Documentation](https://server.graphersal.dev/docs/)** ·
**[Command cheat sheet](https://github.com/graphersal/graphersal-server/blob/main/book/src/cheat_sheet.md)** ·
**[Graphersal, the engine](https://graphersal.dev)** ·
**[Try the engine in your browser](https://play.graphersal.dev)**

![The server's web UI: the databases with their state, memory and size](https://raw.githubusercontent.com/graphersal/graphersal-server/main/book/src/images/web-ui-databases.png)

## Why graphersal-server

Your agents need a memory they can walk, search and trust. Your team needs to see what is in it,
decide who may change it, and get it back after a bad day. graphersal-server gives you both in
one process: the [Graphersal](https://graphersal.dev) graph engine, written in Rust, with
everything a shared database needs around it.

- **Installed and running in a minute.** One command installs one self-contained binary (a
  download of about 25 MB): no JVM, no runtime, no cluster, no external services. `init` and
  `start`, and the server runs with safe defaults: access control on, the first admin token
  printed, the loopback address. Idle, it takes about 12 MB of memory. Every database, user,
  grant, model and backup lives in one directory you can back up as one ZIP file.
- **Built for AI.** One MCP endpoint lets an agent list the databases it may see and pick one per
  session. Each database can carry its own instructions and tools for agents. Embedding models
  run inside the server, so text becomes vectors without a call to an outside service.
- **Built for teams.** A web UI for people, a console for operators, an HTTP API with OpenAPI
  descriptions for programs. Users hold tokens, grants say who reads and who writes. A database
  a user has no grant on does not exist for that user.

## The engine inside

graphersal-server is not a thin wrapper over a library. Each database is a full Graphersal
graph, and you get all of it:

- **Two query languages on one engine.** **GQL** (ISO/IEC 39075) draws the pattern you look for,
  with Cypher spellings such as `CREATE`, `MERGE` and `UNWIND` accepted as aliases. **Gremlin**,
  the language of Apache TinkerPop, walks the graph step by step. Both compile to the same plan,
  with the same optimizer, property indexes and `profile()`.
- **A scripting language around the queries.** Queries run inside [Rhai](https://rhai.rs)
  scripts: variables, loops, functions and several traversals in one call, committed as one
  unit. Save a script as a named, parameterized query and call it by name over HTTP or MCP.
- **Vector search and embeddings.** A `vector` is a value type of its own (`f32`, or quantized to
  `f16`, `i8` or `bit`), searched with `nearest()` and `similarity()` in the same traversal that
  follows the edges. `embed()` and vector rules in the schema turn text into vectors with a local
  [Model2Vec](https://github.com/MinishLab/model2vec) model. The server downloads models from
  Hugging Face and keeps one copy of each, shared by every database.
- **Your data stays safe.** Every query commits completely or leaves nothing behind. The Store
  writes every commit to a write-ahead log, keeps the history (go back to any point in time,
  fork, roll back) and checks itself: verify, repair, and recovery after a crash. Schemas (a
  subset of JSON Schema) are enforced on every write.
- **Compact in memory and on disk.** Elements share their property keys, a rule keeps large texts
  LZ4-compressed in memory or stores repeated values once, and vectors can be quantized. A
  process memory ceiling turns a query that would exhaust the memory into an error, not a crash.
- **Safe to open up.** Per-query limits (time, operations, traversers, materialized bytes) and
  read-only access make it safe to run queries you did not write, including an agent's.
- **Typed values.** Numbers, strings, UUIDs, nested JSON, five date and time types modelled on
  PostgreSQL (with IANA time zones), and vectors.

## Fast

Measured over HTTP on one graph of 1,000,000 vertices (id, name, age, city) and 10,000,000
weighted edges, with an fsync on every commit. Measured in a 4-CPU container on an Apple-silicon
laptop (graphersal-server 0.3.2 on Graphersal 0.10.1, medians):

| What | Time |
|---|---:|
| Load 1M vertices / 10M edges (batches of 10,000, over HTTP) | 8.3 s / 87 s |
| Indexed point lookup, a round trip over HTTP | 0.22 ms |
| Neighbours one, two and three hops away | 0.3–0.7 ms |
| Count all vertices or all edges | 0.2 ms |
| Filter 1M vertices without an index (`age > 60`) | 38 ms |
| Point lookups from 4 clients | 14,100 per second, p99 0.4 ms |
| Durable point updates from 16 clients | 1,800 per second, p99 13 ms |

The whole graph took 2.7 GiB of memory after the load and 0.47 GB on disk. The engine itself,
called from Rust without the network, answers an indexed lookup in 3 µs.

## What the server adds

- **Many databases, one process.** Create, load and unload databases while the server runs.
  Aliases switch a name to another database at once. **Layers** put many writable databases over
  one frozen base, held once in memory: one product catalogue, a layer per customer.
- **The Graphersal playground for every database.** A loaded database `acme` gets the query
  playground (table, graph drawing, schema, plan, profile, Store history) and its HTTP API under
  `/db/acme/`.
- **MCP for agents.** `/mcp` serves every database an agent may see, `/db/acme/mcp` one of them.
  Switch MCP per database, make it read-only, give a database its own instructions and tools.
- **Administration three ways.** Create, clone, import (GraphSON, GraphML, snapshots, Stores),
  export, back up, restore, verify, repair, aliases, models, users, grants, limits and settings:
  the same operations in the web UI, the console (`graphersal-server db ...`) and the admin API.
- **Backups you can trust.** Verified ZIP backups per database, restore into the same or a new
  name, and one archive of the whole server that restores on a new machine.
- **Crash recovery.** After a forced kill the next start checks every database that was open and
  reports what it found. A damaged database is kept in maintenance, repaired into a copy and
  swapped in.
- **Operations built in.** Background service (`start`, `stop`, `status`), live settings, query
  limits per server and per database, journal durability per database, memory figures per
  database, the running queries with a Cancel button, an audit log, Docker.

## Install

Prebuilt binaries for Linux x86_64 and aarch64 (static), macOS on Apple silicon and Windows
x86_64 are on every [GitHub Release](https://github.com/graphersal/graphersal-server/releases).
The installers verify the release's `SHA256SUMS`.

Linux and macOS (into `~/.local/bin`):

```bash
curl -fsSL https://github.com/graphersal/graphersal-server/releases/latest/download/install.sh | sh
```

Windows, in PowerShell (into `%LOCALAPPDATA%\Programs\graphersal-server`, added to your `PATH`):

```powershell
irm https://github.com/graphersal/graphersal-server/releases/latest/download/install.ps1 | iex
```

With Rust 1.88 or newer:

```bash
cargo binstall graphersal-server             # the release binary
cargo install --locked graphersal-server     # from source, on any platform
```

Docker: the repository's `Dockerfile` builds a small image with `/data` as the server directory
([Running in Docker](https://github.com/graphersal/graphersal-server/blob/main/book/src/guide/docker.md)):

```bash
docker build -t graphersal-server .
docker run -d --name gsrv -p 127.0.0.1:8484:8484 -v gsrv-data:/data graphersal-server
docker logs gsrv                             # the first admin token
```

To skip the compilation, `docker/prebuilt/Dockerfile` builds the same image from a released Linux
x86_64 binary, checked against the release's `SHA256SUMS`
([README](https://github.com/graphersal/graphersal-server/blob/main/docker/prebuilt/README.md)).

More: [Installation](https://github.com/graphersal/graphersal-server/blob/main/book/src/getting_started/installation.md).

## Quick start

```bash
graphersal-server init ./srv                     # a server directory; prints the first admin token once
graphersal-server start --dir ./srv              # serve it in the background on 127.0.0.1:8484
graphersal-server db create acme --dir ./srv     # a new database
graphersal-server db load acme --dir ./srv       # serve it under /db/acme/
```

Open <http://127.0.0.1:8484/> and sign in with the admin token. Open `acme` in the playground
and run a query:

```sql
INSERT (:person {name: 'Ada'})-[:knows]->(:person {name: 'Ben'})
```

```sql
MATCH (p:person)-[:knows]->(f) RETURN p.name AS person, f.name AS friend
```

Give a program its own token and a grant, then query over HTTP:

```bash
graphersal-server user add bob --dir ./srv       # prints bob's token once
graphersal-server user grant bob acme read --dir ./srv
TOKEN=...                                        # bob's token
curl -s -H "Authorization: Bearer $TOKEN" -H "Content-Type: application/json" \
  -d '{"script": "g.v().has_label(\"person\").values(\"name\").to_list()"}' \
  http://127.0.0.1:8484/db/acme/api/v1/execute
```

Connect an agent (MCP is off on a new server until you switch it on):

```bash
graphersal-server mcp on --dir ./srv
graphersal-server mcp db acme on --dir ./srv
claude mcp add --transport http --header "Authorization: Bearer <token>" \
  graphersal http://127.0.0.1:8484/mcp
```

The server listens on the loopback address by default. To serve other machines, put a TLS
reverse proxy in front ([Security Model](https://github.com/graphersal/graphersal-server/blob/main/book/src/guide/security.md)). Lost the admin token?
`graphersal-server user token admin --dir ./srv` prints a new one.

## Documentation

The book: **<https://server.graphersal.dev/docs/>** (its source is [`book/src/`](https://github.com/graphersal/graphersal-server/blob/main/book/src/SUMMARY.md)).
Start with the [Feature Tour](https://github.com/graphersal/graphersal-server/blob/main/book/src/features.md), [First Start](https://github.com/graphersal/graphersal-server/blob/main/book/src/getting_started/first_start.md)
and the [Command Cheat Sheet](https://github.com/graphersal/graphersal-server/blob/main/book/src/cheat_sheet.md). The query languages, the playground and
the Store are documented in the [Graphersal book](https://graphersal.dev).

## Versions

graphersal-server follows semantic versioning. Before 1.0, a minor version (0.3 to 0.4) may
change commands, files or routes; every such change is listed in the
[release notes](https://github.com/graphersal/graphersal-server/blob/main/book/src/release_notes/index.md). The public HTTP API (`/api/v1/`) removes
nothing without a deprecation window of at least two minor releases; the
[Compatibility Policy](https://github.com/graphersal/graphersal-server/blob/main/book/src/compatibility.md) has the rules for every surface. Each release
is built on one exact Graphersal version.

## Contributing and security

Issues and pull requests are welcome: [CONTRIBUTING.md](https://github.com/graphersal/graphersal-server/blob/main/CONTRIBUTING.md) (build, tests, the
Contributor License Agreement). Please report vulnerabilities privately:
[SECURITY.md](https://github.com/graphersal/graphersal-server/blob/main/SECURITY.md).

## Licence

Licensed under the [Apache License, Version 2.0](https://github.com/graphersal/graphersal-server/blob/main/LICENSE-APACHE). See [NOTICE](https://github.com/graphersal/graphersal-server/blob/main/NOTICE). The name
"Graphersal" is covered by the [trademark policy](https://github.com/graphersal/graphersal-server/blob/main/TRADEMARKS.md).
