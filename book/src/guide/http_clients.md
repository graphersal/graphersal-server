# HTTP Clients and OpenAPI

How a program talks to `graphersal-server` over HTTP: the OpenAPI descriptions to generate a
client from, the token, the error format and the revisions. The routes themselves are
documented in [Admin API](../reference/admin_api.md) (the admin API) and in the descriptions below;
access control in [Users, Tokens and Grants](access.md); the MCP endpoints, which are not REST, in
[MCP](mcp.md).

## The OpenAPI descriptions

| Description | URL | Offline | Describes |
|---|---|---|---|
| the server's | `GET /openapi.json` (also `/api/v1/openapi.json`; public, no token) | `graphersal-server openapi --dir DIR` | the server's public API: the probes, `GET /api/info`, `GET /api/v1/databases`, the whole admin API (`/api/v1/admin/...`) |
| the web UI's | `GET /openapi-ui.json` (also `/api/ui/openapi.json`; public, no token) | | the few routes only the server's own web UI uses (`/api/ui/...`: the browser login and logout, the settings screen's view, the MCP profile editor's helpers): **not a public API**, it may change in any release; do not build a client on it |
| the client core | `GET /openapi-client.json` (public, no token) | | the 19 client-core operations of the server and of every database in ONE static file (`client.json`): see [`client.json`](#clientjson-for-generated-clients) |
| a database's data access | `GET /db/<name>/openapi.json` (also `/db/<name>/api/v1/openapi.json`) | `graphersal-server openapi --dir DIR --db NAME` | the public data access of the database below `/db/<name>/api/v1/`: queries (GQL `POST /api/v1/gql`, Gremlin with parameters `POST /api/v1/gremlin`, saved queries `POST /api/v1/query`), their profiling and cancelling, the graph's summary, schema, statistics, elements, the change feed, the saved query list, the MCP endpoint |
| a database's management | `GET /db/<name>/openapi-admin.json` (also `/db/<name>/api/v1/openapi-admin.json`) | `graphersal-server openapi --dir DIR --db NAME --file admin` | the public management of the database: schema writes, saved query definitions, indexes, compression, jobs, the Store (checkpoints, backups, history), memory and workload reports, export, layers, the journal |
| a database's playground endpoints | `GET /db/<name>/openapi-ui.json` (also `/db/<name>/api/ui/openapi.json`) | `graphersal-server openapi --dir DIR --db NAME --file ui` | the endpoints only the playground uses (`/db/<name>/api/ui/...`): **not a public API** (internal, not covered by the compatibility policy; every operation `x-internal: true`) |

All are OpenAPI 3.1 JSON. Use a database's data-access description for data access (its
management description to manage it), the server's for administration. `GET /api/info` names
them (`openapi`: `/openapi.json`, `openapi_files`: `{"server": "/openapi.json", "ui":
"/openapi-ui.json"}`, `database_openapi`: `/db/{name}/openapi.json`, `database_openapi_files`:
`{"data": "/db/{name}/openapi.json", "admin": "/db/{name}/openapi-admin.json", "ui":
"/db/{name}/openapi-ui.json"}`); `GET /api/v1/databases` names each reachable database's as
`openapi` (the data file) and `openapi_files` (all three). A database's own
`GET /db/<name>/api/info` names its files and prefixes too (`openapi_files`, `api_paths`), under
its mount.

### `client.json` for generated clients

A client library is built against `client.json`, one static OpenAPI 3.1 file that is the same
for every server of a release and for every database: `GET /openapi-client.json` serves the
bytes of the release's `crates/graphersal-server/openapi/client.json` (only `info.version`
names the server). It holds the 19 client-core operations:

- the server's: `GET /healthz`, `GET /readyz`, `GET /api/v1/info`, `GET /api/v1/databases`;
- each database's, below `/db/{db}` (`db` is a path parameter, a database or an alias name):
  `GET /api/v1/info`, `GET /api/v1/graph`, `POST /api/v1/gql`, `POST /api/v1/gremlin`, `POST
  /api/v1/query` (a saved query), `POST /api/v1/cancel`, `GET /api/v1/queries`, `GET
  /api/v1/queries/get`, `POST /api/v1/queries/define`, `POST /api/v1/queries/drop`, `GET
  /api/v1/schema/stored`, `GET /api/v1/schema/infer`, `POST /api/v1/schema/set`, `POST
  /api/v1/schema/patch`, `POST /api/v1/schema/validate`.

`servers[0].url` is the variable `{base}` (the server's URL), the security is `bearerAuth` or
`sessionCookie` (a database may be open to anonymous requests too), `info.x-graphersal-engine-version`
names the Graphersal engine the release is built on, and `info.x-graphersal-error-codes` lists
every problem code of the engine and of the server with its status, stable title and whether a
retry can help. The engine marks the client-core operations (`x-graphersal-client-core`); the
server checks the marked set against the agreed one when it generates the file. The per-database
descriptions of a running server (`/db/<name>/openapi.json`, `openapi-admin.json`) are made by
the same function and carry the same operations with `{db}` replaced by the name; they may only
leave an operation out for one database, never add one or change a shape. The other
operations (changes, statistics, indexes, jobs, the Store, the admin API) are in those
descriptions and in `/openapi.json`, not in the client core. `graphersal-server openapi`
does not write `client.json`; it is the file in the repository and the release archive's
crate, or the route above.

**Versions.** The server's public routes live under `/api/v1/` (`GET /api/info` names the
prefixes as `api_paths`); new endpoints and new answer fields come without a new version, so a
client must ignore fields it does not know. The unversioned paths of 0.3 and before
(`/api/admin/...`, `/api/databases`, `/api/login`) were removed in 0.5.0: they answer `404`
(code `0009`, `details.served_at` names the versioned path); move a client to it ([Paths and
versions](../reference/admin_api.md#paths-and-versions); what each release may change:
[Compatibility Policy](../compatibility.md)). Each database's API is versioned the same way by
the engine: its public endpoints under `/db/<name>/api/v1/...`, the playground's under
`/db/<name>/api/ui/...`; the former unversioned paths `/db/<name>/api/...` were removed in
Graphersal 0.12 and answer the engine's `404` (code `0009`) naming the served path. The web UI links them: "My databases" has an "OpenAPI" link per database, the
admin's Databases tab "OpenAPI description" in each row's "…" menu.

**`servers`** is the URL the request came to: `server.toml [http] public_scheme` (`https`
behind a TLS proxy) and the request's `Host` (the listen address's names, or a name of `[http]
allowed_hosts`), plus `/db/<name>` for a database. `<name>` may be an alias: the description
then names `/db/<alias>`, so a client built from it follows the alias (and its flips). The
console writes the same documents without a running server; their `servers` URL is `--server
URL` (`https://db.example.com`; a bare `host:port` gets the public scheme), else the first
`[http] allowed_hosts` name, else the listen address. Everything but `servers` is the same as
what the server answers.

**A database's descriptions and the access layer.** Each of the three needs at least a read grant on the
name, like every route below `/db/<name>/` (anonymous without a grant: `401`; a user without
one: `404`), and is answered also while the database is not loaded. Every principal that
reaches the name gets the SAME document: it is not filtered by the caller's level. Instead
every operation carries `x-graphersal-access`:

| `x-graphersal-access` | With a read grant | With a write grant |
|---|---|---|
| `read` | answered | answered |
| `query` (`POST /api/v1/gql`, `POST /api/v1/gremlin`, `POST /api/v1/query`, the playground's `POST /api/ui/execute`; the engine's `x-graphersal-query`) | runs under the reading authorizer: a query that writes fails and changes nothing | runs, may write |
| `write` (schema, elements, saved queries, indexes, jobs, save, Store operations, ...; the engine's `x-graphersal-writes`) | `403`, code `2010` (`read_only_request`, the engine's answer) | answered (a read-only database or a base still refuses: `409`, code `7003`) |

Every operation also carries the access layer's answers: `401` (no credentials and no
anonymous grant, or a token nobody holds), `404` (unknown or not granted), `409` (not loaded),
`503` (loading); where the engine itself answers the same code the description names both.
The routes the server does not serve below a mount are left out (the probes, the engine's own
run administration, the AI Chat of the dev server). The MCP endpoint `/mcp` stays `read`: a
read grant gets the read-only MCP profile there. The two public files are covered by the engine's
compatibility policy; the playground's file is not.

The engine's part comes from graphersal-serve (the version this server is built with): its write
and query markers, its problem documents (the `Problem` schema, the same as the server's), the
`403` of a request marked read-only and of a backup or fork path outside the server's backup
root.

## Security

Every description declares two security schemes and accepts either:

| Scheme | OpenAPI | Use |
|---|---|---|
| `bearerAuth` | `{type: http, scheme: bearer}` | `Authorization: Bearer <token>`: a user token, 64 hex digits (256 random bits), shown once by `graphersal-server user add NAME` / `user token NAME` or the admin API (`POST /api/v1/admin/users`). The console's operator token (`server.run`) works the same. Programs use this. |
| `sessionCookie` | `{type: apiKey, in: cookie, name: gs_session}` | the browser session cookie `POST /api/ui/login {"token"}` sets (`HttpOnly`, `SameSite=Strict`). The web UI uses this. |

The global `security` of a database's description is `[{bearerAuth: []}, {sessionCookie: []}]`;
when anonymous reaches that name too (an anonymous grant, or `server.toml [access] enabled =
false`) it adds `{}` (no credentials). In the server's description the public operations
(`/openapi.json`, login, logout, the probes) say `security: [{}]`, `/api/info`,
`/api/v1/databases` and a database's descriptions accept anonymous too, and every admin operation
needs a token of the admin role (`x-graphersal-access: admin`).

Wrong credentials are always `401`, never treated as anonymous. Tokens travel in clear text
over plain HTTP: use `https` behind a TLS proxy (`public_scheme = "https"`) for anything but
the loopback address.

Every request but the probes must name the server in `Host` (curl does), and a browser page of
another origin is refused (`403`).

## curl

```bash
TOKEN=...   # graphersal-server user add alice  (printed once)
BASE=http://127.0.0.1:8484

# The descriptions
curl -s "$BASE/openapi.json" -o server.openapi.json
curl -s -H "Authorization: Bearer $TOKEN" "$BASE/db/acme/openapi.json" -o acme.openapi.json
curl -s -H "Authorization: Bearer $TOKEN" "$BASE/db/acme/openapi-admin.json" -o acme.openapi-admin.json

# The databases this token reaches, with its level
curl -s -H "Authorization: Bearer $TOKEN" "$BASE/api/v1/databases"

# A GQL query with parameters (one unit: it commits when it succeeds):
# {results, columns, mutated, changes, counters, commit_seq}, every row as JSON

curl -s -H "Authorization: Bearer $TOKEN" -H "Content-Type: application/json" \
  -d '{"query": "MATCH (p:person) WHERE p.age > $min RETURN p.name AS name", "params": {"min": 30}}' \
  "$BASE/db/acme/api/v1/gql"

# A Gremlin text with parameters (each a variable of the text, never spliced into it): the same answer
curl -s -H "Authorization: Bearer $TOKEN" -H "Content-Type: application/json" \
  -d '{"query": "g.V().has(\"person\", \"name\", who).values(\"age\")", "params": {"who": "marko"}}' \
  "$BASE/db/acme/api/v1/gremlin"

# A saved query with named arguments: the same answer
curl -s -H "Authorization: Bearer $TOKEN" -H "Content-Type: application/json" \
  -d '{"name": "people_older_than", "params": {"age": 30}}' \
  "$BASE/db/acme/api/v1/query"

# Admin: the databases, then a revision-checked change
curl -s -H "Authorization: Bearer $ADMIN_TOKEN" "$BASE/api/v1/admin/databases"
curl -s -i -H "Authorization: Bearer $ADMIN_TOKEN" "$BASE/api/v1/admin/databases/acme" | grep -i etag
curl -s -X PUT -H "Authorization: Bearer $ADMIN_TOKEN" -H "Content-Type: application/json" \
  -H 'If-Match: "3f9c0a17d2b84e61"' -d '{"description": "the ACME graph"}' \
  "$BASE/api/v1/admin/databases/acme/settings"
```

The console writes the descriptions offline (no running server needed, nothing written in
the directory):

```bash
graphersal-server openapi --dir /srv/graphs --out server.openapi.json
graphersal-server openapi --dir /srv/graphs --db acme --server https://db.example.com --out acme.openapi.json
graphersal-server openapi --dir /srv/graphs --db acme --file admin --out acme.openapi-admin.json
```

## Generating a client

Any OpenAPI 3.1 generator works on the downloaded file; the schemas are deliberately loose
(objects with the documented keys; [Admin API](../reference/admin_api.md) and the engine's book pages
are the authoritative descriptions of every answer). Examples:

```bash
# TypeScript types (openapi-typescript), then fetch with openapi-fetch
npx openapi-typescript acme.openapi.json -o acme.d.ts

# A Python client (openapi-generator)
npx @openapitools/openapi-generator-cli generate -i acme.openapi.json -g python -o acme-client

# A Rust client
npx @openapitools/openapi-generator-cli generate -i server.openapi.json -g rust -o graphersal-admin
```

Configure the generated client's bearer token (`bearerAuth`) with the user token; its base URL
comes from `servers` (override it when the client runs elsewhere). A description follows the
server's version: regenerate the client when you upgrade the server, and pin the server
version you generated against (`info.version`; a database's description names the
engine's version as `info.x-graphersal-engine-version`).

## Errors

An error the server makes is a problem document of RFC 9457 (`Content-Type:
application/problem+json`) with a 4xx or 5xx status:

```json
{"type": "https://server.graphersal.dev/docs/reference/errors.html#7503",
 "title": "Database not loaded", "status": 409,
 "detail": "database 'acme' is not loaded",
 "code": 7503, "retryable": false,
 "help": "load it: POST /api/v1/admin/databases/acme/load",
 "details": {"name": "acme", "state": "unloaded"}}
```

Branch on `code` (every code: [Error Codes](../reference/errors.md)); show `detail` and
`help`; retry only when `retryable` is `true` (after `Retry-After`). Answers of a database's own
API below `/db/<name>/` are the engine's problem documents: the same shape, the engine's codes
and `type` URIs (`info.x-graphersal-error-codes` of [`client.json`](#clientjson-for-generated-clients)
lists both tables).

- `400` an invalid body, name, query or schema (an unknown body field: code `0004`); `401` no or
  wrong credentials (`details.login: "/"`, `WWW-Authenticate: Bearer`); `403` a refused `Host`/`Origin`, a path outside
  the backup root, a write under a read grant (`2010`), or the principal `everyone` asking for a server backup or a shutdown; `404`
  unknown (or not granted); `405` method not allowed; `409` a rule refuses it (not loaded,
  read-only, name taken, ...); `412` a stale `If-Match`; `413` too large; `415` an unknown upload
  format; `422` the engine refuses (a database route); `500` a Store or file operation failed;
  `503` starting or stopping, or a database loading (`Retry-After: 1`), or MCP switched off.
- A database's definitions (`*/define`, `*/create`) refuse input field by field: `400`, code
  `1040` (`1011` for a saved query), `details.errors: [{field, message, help?}]`; the server's
  own check of a backup job's absolute `path` answers the same form. A failing query of the
  public API is a problem document too; only the playground's `POST /api/ui/execute` keeps its
  `200` with `ok: false` and `execution.error`.

## Closing the connection cancels the query

A query, a GQL or Gremlin text or a saved query of a database (below `/db/<name>/`) stops when
its client goes away: close the socket (HTTP/1.1) or reset the stream (HTTP/2) and the server
cancels every run the request started; a write in it is rolled back like any cancelled run (the
answer, which nobody reads, is the engine's `6001`). Cancelling a run on purpose from another
connection is still the database's cancel operation. A request whose answer was produced is not
affected: closing the connection afterwards cancels nothing. Admin jobs (an import, a backup)
are not cancelled by a closed connection.

## Revisions

Shared objects carry a `revision` (users and grants, aliases, each database's settings, the MCP
settings): `GET` answers it in the body and as `ETag`. A change may name the revision it is
based on as `If-Match: "<revision>"`. When someone else changed the object since, the change
is refused with `412` and nothing changes:

```json
{"type": "https://server.graphersal.dev/docs/reference/errors.html#5009",
 "title": "Revision mismatch", "status": 412,
 "detail": "... changed by someone else since you read them (now revision 3f9c0a17d2b84e61); nothing was changed",
 "code": 5009, "retryable": false,
 "help": "changed by someone else: reload", "details": {"revision": "3f9c0a17d2b84e61"}}
```

Read the object again, then repeat the change with the new revision. Without `If-Match` a
change is applied to the current state. The server's description marks these operations with
the `If-Match` parameter and a `412` (`RevisionMismatch`). Details:
[Admin API](../reference/admin_api.md#revisions-concurrent-changes).
