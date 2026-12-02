# Feature Tour

Everything graphersal-server does, on one page, with a link to the details. Two halves: the
Graphersal engine inside every database, and the server around them.

## The engine inside every database

Each database is a full [Graphersal](https://graphersal.dev) graph. What the engine does, every
database does.

### Two query languages, one engine

**GQL** is the ISO standard graph query language (ISO/IEC 39075): draw the pattern you look for,
get one row per match. Familiar Cypher spellings (`CREATE`, `MERGE`, `UNWIND`, `toUpper()`) are
accepted as aliases, so a query you already know usually runs as it is.

```sql
MATCH (a:person)-[:works_on]->(p:project)<-[:works_on]-(b:person)
WHERE a.name < b.name
RETURN a.name AS person, p.name AS project, b.name AS colleague
```

**Gremlin**, the language of Apache TinkerPop, starts somewhere and walks the graph step by step:

```rhai
g.v().has("name", "Ada").out("works_on").in("works_on").dedup().values("name")
```

Both compile to the same traversal plan, with the same optimizer, property indexes, limits and
permissions. `profile()` shows the optimized plan with timings, traverser counts and memory per
step. Details: [GQL Queries](https://graphersal.dev/gql/index.html) and the [step
reference](https://graphersal.dev/traversal/step_reference.html).

### Scripts around the queries

A request is a [Rhai](https://rhai.rs) script: variables, loops, conditions, functions and many
traversals in one call. The whole script is one transaction: it commits when it succeeds and
leaves nothing behind when it fails.

```rhai
for name in ["Ada", "Ben", "Cleo"] {
  g.merge_v(#{"T.label": "person", name: name}).iterate();
}
g.v().has_label("person").count().next()
```

Save a script as a **named, parameterized query** in the database, and every client calls it by
name: over HTTP (`POST /db/<name>/api/v1/query`), from the playground, or as a tool of its own over
MCP. Details: [Saved Queries](https://graphersal.dev/users_guide/saved_queries.html).

### Vector search and embeddings

A `vector` is a value type of its own: `f32`, or quantized to `f16`, `i8` or `bit` to save
memory. `nearest()` and `similarity()` (cosine, dot product, L2, Hamming) search it in the same
traversal that follows the edges. That is **GraphRAG** in one query: find the passages nearest to
a question, then walk to what the graph knows about them.

```rhai
g.v().has_label("doc").nearest("emb", "how do I reset my password?", 3)
  .project("title", "product")
    .by("title")
    .by(__.out("about").values("name"))
```

The embeddings can come from your own provider, or from the database itself: `embed()` and
vector rules in the schema turn text into vectors with a local
[Model2Vec](https://github.com/MinishLab/model2vec) model. The server downloads models from
Hugging Face, keeps one copy of each on disk and shares it between every database that uses it.
Details: [Embedding Models](guide/models.md) and the engine's [Embeddings and Vector
Search](https://graphersal.dev/getting_started/embeddings.html).

### Your data stays safe

- **Atomic.** Every request commits completely or not at all.
- **Durable.** The Store writes each commit to a write-ahead log. Choose per database how often
  it syncs to the disk: on every commit (the default), by the operating system, or at an
  interval ([Journal Durability](guide/durability.md)).
- **History.** Go back to any point in time, fork a database, roll back a change. The history
  of a database is part of its Store, and so are its embedding models.
- **Checked.** `verify` reads and checks every byte a Store holds. A damaged database is
  kept in maintenance, repaired into a copy and swapped in. After a forced kill the next start
  checks every database that was open ([Troubleshooting](troubleshooting.md#a-server-was-killed-by-force)).
- **Typed.** Schemas (a subset of JSON Schema) are enforced on every write and fill defaults
  (`uuidv7`, `now`). A string that looks like a date stays a string: types come from the schema
  or a typed value, never from guessing.

### Compact in memory and on disk

- Elements with the same properties share one layout of the keys: a property costs one value
  slot, however long its key.
- A compression rule keeps large texts (documents, descriptions) LZ4-compressed in memory, and
  another stores repeated values (paths, URLs, categories) once.
- Vectors can be quantized to `f16`, `i8` or one bit per dimension.
- Many layers share one base in memory (see [Layers](#many-databases-one-process) below).
- A process memory ceiling turns a query or a load that would exhaust the memory into an error
  that rolls back, instead of a killed process.

### Safe to open up

Per-query limits (time, operations, traversers, materialized bytes, value sizes) and read-only
access make it safe to run queries you did not write, including an agent's. Set the limits for
the whole server and override them per database; a query may lower them, never raise them
([Configuration Reference](reference/configuration.md)).

### More engine features

Five date and time types modelled on PostgreSQL (IANA time zones, calendar-correct arithmetic),
nested JSON values, UUIDs, property indexes, scheduled jobs inside a Store (queries,
checkpoints, backups),
GraphSON 3.0 and GraphML import. The engine's book covers them all: <https://graphersal.dev>.

## The server around them

### Many databases, one process

- **Create, load and unload** databases while the server runs; databases marked auto-load
  start with the server ([Databases and Aliases](guide/databases.md)).
- **Layers.** Many writable databases over one frozen base, the base held once in memory: one
  product catalogue, a layer per customer or per tenant. A layer can be reset to its base in
  one step.
- **Aliases.** A stable name that points to a database and switches to another at once: build
  `products-v2` next to `products-v1`, then move the alias.
- **Clone, import, export.** Clone a database, import GraphSON, GraphML, packed
  snapshots and Stores (uploaded, from a path, or from an import inbox), export a snapshot.

### A playground for every database

A loaded database `acme` has the Graphersal playground at `/db/acme/`: the query editor for GQL
and Gremlin, results as a table, JSON or a drawing of the graph, the schema, the plan and the
profile, saved queries, indexes, and the Store's history with rollback
([The Web UI](guide/web_ui.md)).

### MCP for AI agents

- `/mcp` serves every database an agent may see: the agent lists them and picks one per session.
  `/db/acme/mcp` serves one database.
- Switch MCP on or off per database, make a database read-only for agents, give each database
  its own instructions and tools (MCP profiles), see which tools agents call and which fail.
- Agents see only the databases their token has a grant on, with the same read or write level
  as over HTTP. Details: [MCP](guide/mcp.md).

### Users, tokens and grants

Users hold tokens; only their SHA-256 hashes are stored. A grant gives a user `read` or `write`
on a database or an alias; a database a user has no grant on does not exist for that user.
People sign in to the web UI with their token and get a browser session; programs and agents
send it as a bearer token. The OS user that owns the server directory is the operator: its
console needs no token ([Users, Tokens and Grants](guide/access.md), [Security
Model](guide/security.md)).

### Administration three ways

The same operations in the **web UI** (tabs for databases, backups, import, export, models,
running queries, users, MCP and settings), the **console** (`graphersal-server db ...`, offline
or through the running server) and the **admin API** (JSON, with an OpenAPI description). Every
change is audited with who made it. Concurrent changes by several admins are checked by
revision, never lost ([Admin API](reference/admin_api.md)).

### Backups you can trust

- Verified ZIP backups per database, restored into the same name or a new one.
- One archive of the whole server (settings, users, grants, MCP settings, models and, if you
  like, every database) that restores into a new directory on another machine.
- Details: [Backups and Restore](guide/backups.md).

### Operations

- `start`, `stop` and `status` run the server in the background; it also runs under systemd,
  launchd or Docker ([Running as a Service](guide/service.md), [Running in
  Docker](guide/docker.md)).
- Settings change at runtime from the web UI, the console or the API; the ones that need a
  restart say so.
- Memory and disk figures per database, the process and the machine; the running queries of
  every database, with a Cancel button.
- HTTP/1.1 and HTTP/2 (h2c), connection limits and timeouts; a TLS reverse proxy in front for
  other machines.
- Prebuilt binaries for Linux (x86_64, aarch64, static), macOS on Apple silicon and Windows.

## Performance

Measured over HTTP on one graph of 1,000,000 vertices (`id`, `name`, `age`, `city`) and
10,000,000 weighted edges, the client on the same machine, with an fsync on every commit.
Measured in a 4-CPU container (12 GB) on an Apple-silicon laptop (graphersal-server 0.3.2 on
Graphersal 0.10.1; GQL queries saved with parameters; medians).

| What | Time |
|---|---:|
| Load 1M vertices (batches of 10,000 over HTTP) | 8.3 s |
| Load 10M edges (each looks up two vertices by an index) | 87 s |
| Indexed point lookup, a round trip over HTTP | 0.22 ms |
| Neighbours one hop away (names) | 0.35 ms |
| Distinct neighbours two hops away | 0.29 ms |
| Paths three hops away | 0.72 ms |
| Count all vertices or all edges | 0.2 ms |
| Filter 1M vertices without an index (`age > 60`) | 38 ms |
| A `STARTS WITH` scan of 1M names | 29 ms |
| Durable point update (one client) | 0.64 ms |

| Concurrent clients | Throughput | p99 latency |
|---|---:|---:|
| Point lookups, 4 clients | 14,100 per second | 0.4 ms |
| Two-hop counts, 4 clients | 9,300 per second | 0.6 ms |
| Durable point updates, 16 clients | 1,800 per second | 13 ms |

**Memory and disk:** after the load the server held the whole graph in 2.7 GiB; its Store took
0.47 GB on disk.

**Without the network:** the same engine called from Rust answers an indexed lookup in 3 µs and
serves 656,000 lookups per second from 4 threads. The server's figures above are mostly HTTP and
JSON around that.
