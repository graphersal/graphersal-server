# Admin API

The admin HTTP API of `graphersal-server`, below `/api/v1/admin/`. The server's web UI at `/` (the
`server` UI profile, `crates/graphersal-server/ui/`, model `ui/admin-api.js`) and the console (`graphersal-server db ...`, when a server runs on the directory) are its
clients. Both the API and the console's offline mode call the same admin core, so the answers
below are also what `graphersal-server db ... --json` (and `user ... --json`) prints.

Machine-readable: `GET /openapi.json` (public) is the OpenAPI 3.1 description of these routes
(and of `/api/info` and `/api/v1/databases`), `graphersal-server openapi --dir DIR` writes
it offline; how to generate a client from it: [HTTP Clients and OpenAPI](../guide/http_clients.md).
`GET /openapi-ui.json` describes the few routes only the web UI uses (see below).

## Paths and versions

The server's own API is versioned in its path, the same way as each database's API below
`/db/<name>/`:

| Prefix | What | Described by |
|---|---|---|
| `/api/v1/` | the public API: `/api/v1/info`, `/api/v1/databases` and the admin API `/api/v1/admin/...` | `GET /openapi.json` (also `/api/v1/openapi.json`) |
| `/api/ui/` | the routes only the server's own web UI uses: the browser login and logout (`POST /api/ui/login`, `POST /api/ui/logout`), the settings screen's view (`GET /api/ui/admin/databases/<name>/settings`) and the MCP profile editor's helpers (`GET /api/ui/admin/mcp/builtin`, `POST /api/ui/admin/mcp/preview`). Not a public API: they may change in any release; every operation carries `x-internal: true`. A program logs in with a Bearer token and never needs them; it changes a database's settings with the public `PUT /api/v1/admin/databases/<name>/settings` | `GET /openapi-ui.json` (also `/api/ui/openapi.json`) |
| `/api/info` | the version-neutral discovery endpoint (also `/api/v1/info`); no other unversioned `/api/...` path is served | `GET /openapi.json` |

- **A new field is not a new version.** New endpoints, new optional request fields and new
  answer fields come in any release under `/api/v1/`; a client must ignore answer fields it
  does not know. Only a change `v1` cannot take compatibly would make a `/api/v2/` beside it.
- **The unversioned aliases are gone.** The paths of 0.3 and before (`/api/admin/databases`,
  `/api/login`, ...) were deprecated in 0.4.0 and removed in 0.5.0 (a one-time exception to the
  two-minor window, [release notes](../release_notes/0.5.0.md)). They answer like any endpoint
  asked under the wrong prefix: `404`, code `0009` (`endpoint_moved`), `details.served_at` naming
  the versioned path (`/api/v1/admin/databases`; `/api/ui/login` for the browser login). Only
  `GET /api/info` stays unversioned.
- **Deprecation, then removal**: any public element (a route, a request or answer field, an
  enum value) goes the same way: first marked deprecated in `/openapi.json` with its
  replacement (and, for a route, the two headers), then removed in a minor release at least
  two minor releases later, listed in that release's notes. A release that breaks a public
  element without that window is a minor one and its notes say so. Before every release a
  compatibility check compares `/openapi.json` with the last release's and lists every break,
  removal and new deprecation for review. The rules for every surface of the server (the
  console, the configuration files, the server directory, MCP):
  [Compatibility Policy](../compatibility.md).
- **The internal file carries no promise**: a route of `/openapi-ui.json` may change or go
  away in any release; it is not checked.
- **`GET /api/info` is not deprecated**: it is the version-neutral discovery endpoint (also at
  `/api/v1/info`). Its `api` (`graphersal-database/1`, the engine's API marker) names the major
  version of the API, `api_paths` (`{"v1": "/api/v1", "ui": "/api/ui"}`) where the routes live and `openapi_files`
  (`{"server": "/openapi.json", "ui": "/openapi-ui.json"}`) the two descriptions;
  `database_openapi` (`/db/{name}/openapi.json`) and `database_openapi_files` (`{"data":
  "/db/{name}/openapi.json", "admin": "/db/{name}/openapi-admin.json", "ui":
  "/db/{name}/openapi-ui.json"}`) name a database's descriptions.
- **The wrong prefix is `404`**: a public route asked under `/api/ui/`, or a UI route under
  `/api/v1/`, answers `404` (code `0009`, `details.served_at`: the right path) with `detail`
  `unknown endpoint <path>: it is served at <right path>`.
- The probes (`/healthz`, `/readyz`), `/openapi.json`, `/db/<name>/...`, `/mcp` and
  `/server-ui/...` keep their paths. Below `/db/<name>/` each database's API is versioned by
  the engine (`/db/<name>/api/v1/...`, `/db/<name>/api/ui/...`; Graphersal 0.12 removed its
  unversioned `/db/<name>/api/...` paths: they answer `404`, code `0009`): [HTTP Clients and
  OpenAPI](../guide/http_clients.md).

The tables below name the versioned paths; a path without a prefix (`databases/<name>/load`)
is below `/api/v1/admin/`.

The MCP endpoints (`/mcp`, `/db/<name>/mcp`) are documented in [MCP](../guide/mcp.md), the server
directory and its files (`server.toml`, `database.toml`, `models/`, `backups/`) in
[The Server Directory](server_directory.md), the access model (principals, grants, levels, tokens, the
401/404/303 rules) in [Users, Tokens and Grants](../guide/access.md).

The admin API is for admins only (a user with the `admin` role in `access.toml`, or the
console with the run's operator token from `server.run`): send `Authorization: Bearer
<token>` or the browser session cookie. Without credentials it answers `401` (code `2501`,
`details.login: "/"`); a logged-in user without the admin role gets `404` as if the API did not
exist (code `0007`); a token nobody holds is `401` (code `2502`). Every request is also checked by `Host` and `Origin` (DNS
rebinding, cross-site pages): send `Host: <the server's address>`; a browser page of another
origin is refused with `403`.

Browser login (beside the admin API): `POST /api/ui/login {"token": "<user token>"}` answers
`200 {"principal": {"id", "kind", "admin"}}` with the cookie `gs_session` (`Max-Age=<[sessions]
lifetime_secs, default 30 days; 400 days with 0>; HttpOnly; SameSite=Strict; Path=/`, plus `Secure` when
`server.toml [http] public_scheme = "https"`), `401` for a token nobody holds, `413` for a body over 4 KiB; `POST /api/ui/logout` ends the session
of the request's cookie and clears it (`200 {"logged_out": bool}`). Browser sessions survive a
server restart (kept in `sessions/browser.json`, hashes only) and last until the logout, a
change of the user's token, the user's removal, or the `[sessions]` limits of `server.toml`
(30 days since the login and 7 days since the last request by default; [Configuration Reference](configuration.md#servertoml)); a user holds at most 32 sessions (a new login ends the oldest); an ended session's cookie answers `401` and is cleared. `GET /api/info` names the
request's `principal` (`{id, kind, admin}`), the server's `version`, the engine's
`engine_version` and the largest upload `upload_bytes`; for anonymous it answers only `server`, `api`, `dev`, `version` and
`engine_version` (both left out with `server.toml [http] show_version_to_anonymous = false`,
[Configuration Reference](configuration.md#servertoml); the flag also hides `server.version`
and `engine_version` of a database's `GET /db/<name>/api/info` from anonymous), `ui_profile`, `principal`, `login: "/"`, `openapi`,
`openapi_files`, `api_paths`, `database_openapi` and `database_openapi_files` (every principal gets
the description fields: `/openapi.json`, the server's API description, `/db/{name}/openapi.json`,
a database's data-access description, and the path templates of a database's three
descriptions `{data, admin, ui}`). Its `ui_profile`
follows the principal: an admin gets the management tabs and Users, a user without the admin
role only "My databases" (`mine`), anonymous only "Sign in" (`login`). The login page follows
the `next` of its address after a login only when it is a path from the server root (starts
with `/`, not `//`, no backslash, space or control character); otherwise it loads `/`.

### Initialization in the browser

Only for a server started with `serve --init-in-browser` (or
`GRAPHERSAL_SERVER_INIT_IN_BROWSER=1`) on a directory that is not initialized (no
`access.toml`); UI-internal, under `/api/ui/`, before authentication, `Host`/`Origin` checked:

| Method and path | Answer |
|---|---|
| `GET /api/ui/init` | `{"initialized": bool}`; always `true` on a server that started initialized |
| `POST /api/ui/init` | no body. Runs the initialization of `graphersal-server init` on the directory, completes the server's start on it (the same process serves on) and answers `200 {"initialized": true, "user": "admin", "token": "<64 hex digits>"}`: the first admin's token, ONCE, in this answer only (not logged; the audit line says `server initialized via the browser`). The requests are serialized: exactly one gets the token; every later one, and every one to a server that started initialized, `409` code 7512 |

While the server waits, `/healthz` answers `200 {"status": "ok", "initialized": false}`,
`/readyz` `200 {"status": "ready", "initialized": false}`, `GET /api/info` the anonymous answer
with `initialized: false` and the "Initialize" view of `ui_profile` (`init`), the web UI's files
are served, and every other request answers `503` code 7511 (not retryable, no `Retry-After`).
A failure of the initialization after the first admin was made removes its `access.toml`
again, so a later `POST` can try once more.

### My databases (any principal)

`GET /api/v1/databases` (beside the admin API, for every principal, anonymous included) answers
the databases and aliases the caller may reach, sorted by name:

```json
{"databases": [{"name": "acme", "state": "loaded", "level": "write", "read_only": false,
  "description": "", "playground": "/db/acme/", "openapi": "/db/acme/openapi.json",
  "openapi_files": {"data": "/db/acme/openapi.json", "admin": "/db/acme/openapi-admin.json",
  "ui": "/db/acme/openapi-ui.json"}, "kind": "database"},
  {"name": "cur", "state": "loaded", "level": "read", "read_only": true, "description": "",
  "playground": "/db/cur/", "openapi": "/db/cur/openapi.json", "openapi_files": {...}, "kind": "alias",
  "alias_of": "acme-2026"}]}
```

`level` is the caller's effective level (its highest grant, capped by the database's mode: a
read-only database or a base is `read`; an admin: `write`), `read_only` is the database's own
mode (`true` for a read-only database or a base, whatever the caller's grant: the admin
entry's `read_only`; before 0.5.0 it meant `level == "read"`),
`state` is the entry's state without the admin's `reason`, `playground` the path of its
playground from the server root, `openapi` the path of its HTTP API's (data access) OpenAPI
description, `openapi_files` the paths of its three descriptions (`data`, `admin`, `ui`)
([HTTP Clients and OpenAPI](../guide/http_clients.md)), `kind` `database` or `alias`, `alias_of` (alias rows) the
database the alias names now. A database the caller has no grant on is never listed; an alias is
listed when the caller has a grant on its database or on the alias itself (a grant on an alias
reaches the alias's current database only through the alias, see [Grants on
aliases](../guide/access.md#grants-on-aliases)); anonymous without anonymous grants
gets an empty list (`200`). Wrong credentials are `401`; any method but `GET`/`HEAD` is `405`.

## Conventions

- Request bodies are JSON objects with `Content-Type: application/json` (else `415`), at most
  16 MiB (else `413`); the one exception is an import upload (the file itself as the body, see
  Import). Unknown fields are refused (`400`, code `0004`, `details.field`), so a typo is never
  ignored.
- Answers are JSON. An error is a problem document of RFC 9457 (`application/problem+json`):
  `{"type", "title", "status", "detail", "code", "retryable", "help"?, "details"?}`; branch on
  `code`, show `detail` and `help`. Every code: [Error Codes](errors.md).
- Every answer carries `Cache-Control: no-store` (exactly once; the export download too): no
  browser or proxy keeps an answer, so a client always reads the current state.
- Shared objects carry a `revision` (users and grants, aliases, each database's settings): a
  change may name the revision it was based on in `If-Match` and is then refused with `412`
  (code `5009`) when someone else changed the object since
  ([Revisions](#revisions-concurrent-changes)). Without `If-Match` a change is applied as
  before.
- Every `GET` route but the export also answers `HEAD`.
- The actions take **real database names**; an alias is not followed (`404`). Only
  `GET /api/v1/admin/databases/<name>` also answers an alias. Names are case-insensitive and
  answered in lower case; databases and aliases share one namespace. A NEW name (create,
  clone, import, restore under a new name, alias set of a new alias, alias rename, user add)
  has at most 32 characters, `[a-z0-9]` first, `[a-z0-9._-]` inside, a letter or digit last,
  no `..` and no Windows device name; otherwise `400` `invalid name "<name>": <reason>` (the
  web UI checks the same rule with the same texts before sending). A new database or alias
  cannot take the reserved name `jobs` either: `400` with help (the default backup root
  `backups/jobs/` would collide with that database's admin backups). A name made before 0.3.0
  under the older rule `[a-z0-9][a-z0-9._-]{0,62}` (not ending in `.`) keeps working in every
  route: lookups, `/db/<name>/`, grants, flipping its alias, restoring a backup under its own
  name.
- Status codes: `200`/`201`/`202` success; `400` invalid name, body or schema; `404` no such
  database, alias, model or endpoint; `405` method not allowed on an existing endpoint; `409` a rule
  refuses it (name taken `7506`, database loaded or busy `7507`, a base or read-only database
  `7003`, a failed database `7504`, named by an alias, base of layers, a layer without its base:
  `9501`); `412` a stale `If-Match` (`5009`); `413`/`415` body (`415` also: an import source of
  no known format, `1504`); `500` a Store or file operation failed; `503` the server is
  starting (`7002`) or stopping (`7004`) (retry, `Retry-After: 1`). The code of each case:
  [Error Codes](errors.md).

## Entry

The object describing one database (listing rows, and the answer of most actions):

| Field | Type | When | Meaning |
|---|---|---|---|
| `name` | string | always | the database's name (for an alias row: the alias) |
| `state` | string | always | `unloaded`, `loading`, `loaded`, `needs-model`, `failed`, `maintenance` (loaded and served READ-ONLY because its Store is damaged: the engine opened it in maintenance mode, or a verify of the open Store found damage under the damage policy `maintenance`; see [Verify, repair and swap](#verify-repair-and-swap)) |
| `kind` | string | config readable | `plain` or `layer` |
| `role` | string | config readable | `normal` or `base` |
| `read_only` | bool | config readable | served read-only (a base: always `true`) |
| `auto_load` | bool | config readable | loaded at server start |
| `description` | string | config readable | free text |
| `base` | string | layers | the base database |
| `created` | string | when known | UTC, RFC 3339 |
| `reason` | string | `failed`, `needs-model`, `maintenance` | why |
| `damage` | string | `maintenance` | the damage report in words (the engine's `DamageReport`: the damaged items, the readable state, whether a repair keeps all data; or the verify's problems) |
| `model` | string | `needs-model` | the missing model's repository |
| `alias_of` | string | alias rows | the database the alias names (other fields are that database's) |
| `import` | object | import answers | see Import |
| `size_bytes` | number | listing rows | the database's directory on disk (every file once: Store snapshots, journal, models, settings; a model blob linked from `models/` counts in full in each database holding it, so the sum over databases exceeds the disk use); measured at most once per 5 s per database |
| `memory_bytes` | number \| null | listing rows | a loaded database's graph in memory: the engine's footprint (`memory_footprint_bytes`: the graph's own data, cached by the engine per commit; loaded embedding models and workload statistics not included). A plain database: its graph; a layer: its own changes; a base loaded for reading: the frozen base graph. `null` when it is not loaded (or a writer held it since its load, so it was never measured: a busy graph answers its last figure). A graph is asked at most once per 5 s per database, like `size_bytes`; the settings of one database (and `GET databases/<name>`) read only its own graph (a layer: and its base), never another loaded database |
| `shared_memory_bytes` | number | listing rows of a loaded layer | its base's memory, shared with the base and every other layer over it (not part of `memory_bytes`) |
| `pooled` | bool | listing rows of a pooled base | `true`: the base is held in memory in the shared pool (by its loaded layers or itself) |
| `pooled_by` | [string] | with `pooled` | the loaded layers holding it (empty: only the base itself, loaded for reading) |
| `link_warning` | string | listing rows | some of its model blobs are copies, not hard links to `models/` (the file system has no links there: correct, no disk saving; unix only) |
| `revision` | string | config readable | the revision of its settings (`database.toml`): send it as `If-Match` with a read-only or auto-load change ([Revisions](#revisions-concurrent-changes)) |
| `last_verify` | object \| null | listing rows | the database's last verify (kept in `databases/<name>/verify.json`, also across restarts): `at`, `verdict` (`ok`, `needs-model`, `damaged`, `failed`), `problem_count`, `models_missing`; `null` = never verified ([Verify, repair and swap](#verify-repair-and-swap)) |

Listing rows are the answers of `GET /api/v1/admin/databases` and `GET /api/v1/admin/databases/<name>`.
A listing never waits for a graph: a database a writer holds answers its last measured memory.

A `failed` database whose `database.toml` cannot be read has only `name`, `state`, `reason`.

## Routes

| Method | Path | Body | Answer |
|---|---|---|---|
| GET | `/api/v1/admin/databases` | | `200 {"databases": [entry...], "aliases": {alias: database}, "aliases_revision", "problems": [string...], "new_databases": {"auto_load", "read_only", "durability", "mcp"}}` (rows sorted by name, alias rows included; `new_databases`: what a create or import gets when it does not say: `server.toml [defaults]` and `mcp.toml expose_new`) |
| POST | `/api/v1/admin/databases` | `{"name", "kind"?, "role"?, "base"?, "schema"?, "description"?, "auto_load"?, "read_only"?, "mcp"?, "models"?, "default_model"?}` (`auto_load`/`read_only` left out: `server.toml [defaults]`; `models`/`default_model`: [Give a database a model](#give-a-database-a-model)) | `201` entry (state `unloaded`) + `"mcp_exposed"` |
| GET | `/api/v1/admin/databases/<name>` | | `200` entry (`<name>` may be an alias: an alias row); `ETag`: its `revision` |
| DELETE | `/api/v1/admin/databases/<name>` | | `200 {"name", "trash": "trash/<name>-<UTC time>", "grants_removed"}` (every grant on the database goes with it; a restore does not bring them back) |
| POST | `/api/v1/admin/databases/<name>/clone` | `{"name", "mcp"?}` | `201` entry of the new database + `"mcp_exposed"` |
| POST | `/api/v1/admin/databases/<name>/load` | | `202` entry + `"load": "started"` or `"already-loading"`; `200` entry + `"load": "already-loaded"` |
| POST | `/api/v1/admin/databases/<name>/unload` | | `200` entry + `"unloaded": true` (was loaded) or `false` (was not) |
| POST | `/api/v1/admin/databases/<name>/promote` | | `200` entry (`role: base`, `readOnly: true`; one way) |
| POST | `/api/v1/admin/databases/<name>/reset-layer` | `{"confirm": true}` | `200` entry + `"base"`, `"discarded"`, `"schema_reset"`, `"definitions_reset"`, `"jobs_kept"`, `"in_place"` (a layer's changes discarded: [Reset a layer](#reset-a-layer)) |
| PUT | `/api/v1/admin/databases/<name>/read-only` | `{"read_only": bool}` | `200` entry (with its new `revision`) |
| PUT | `/api/v1/admin/databases/<name>/auto-load` | `{"auto_load": bool}` | `200` entry (with its new `revision`) |
| PUT | `/api/v1/admin/databases/<name>/default-model` | `{"model": "<repo>" \| null}` | `200` entry + `"default_model"`, `"previous_default_model"`, `"changed"`, `"loaded"`, `"models"` ([The default model](#the-default-model)) |
| POST | `/api/v1/admin/databases/<name>/models` | `{"repo", "default"?: bool}` | `200` entry + `"model"`, `"attached"`, `"default_changed"`, `"changed"`, `"default_model"`, `"loaded"`, `"models"`, `"warnings"` ([Give a database a model](#give-a-database-a-model)) |
| GET | `/api/ui/admin/databases/<name>/settings` | | `200` the settings: everything about the database (see Database settings; `<name>` may be an alias; `ETag`: its `revision`) |
| PUT | `/api/v1/admin/databases/<name>/settings` | `{"description"?, "read_only"?, "auto_load"?, "durability"?, "limits"?: {key: n \| null}}` | `200` the settings + `"changed": [field...]` |
| POST | `/api/v1/admin/databases/<name>/backup` | | `201` backup |
| GET | `/api/v1/admin/databases/<name>/backups` | | `200 {"database", "backups": [backup...]}` (oldest first; also for the name of a deleted database) |
| POST | `/api/v1/admin/databases/<name>/restore` | `{"backup", "name"?, "mcp"?}` | `201` entry + `"restored_from": {"database", "backup"}`, `"replaced": bool`, `"trash"` (when replaced), `"mcp_exposed"` |
| GET | `/api/v1/admin/databases/<name>/export?models=true\|false&materialize=true\|false` | | `200` the `.gsnap` file as a download |
| POST | `/api/v1/admin/import?name=<n>&base=<b>&format=<f>&description=<d>&role=<normal\|base>&mcp=<true\|false>&rebaseJobs=<true\|false>` | the file itself (`Content-Type: application/octet-stream`, or anything but JSON) | `201` entry + `"import"`, `"mcp_exposed"` |
| POST | `/api/v1/admin/import` | JSON `{"path" \| "inbox", "name", "base"?, "format"?, "description"?, "role"?, "mcp"?, "rebase_jobs"?}` | `201` entry + `"import"`, `"mcp_exposed"` |
| GET | `/api/v1/admin/imports` | | `200 {"dir", "imports": [{"name", "kind", "directory", "bytes", "modified"}...]}`: the import inbox |
| GET | `/api/v1/admin/models` | | `200 {"models": [model...], "missing": [{"database", "model"}...]}` |
| POST | `/api/v1/admin/models` | `{"path"?, "repo"?, "license"?}` | `201` (from a path) or `200` (a repository) `{"added": [model...], "resolved": [database...], "still_missing": [{"database", "model"}...], "notes": [string...]}` |
| POST | `/api/v1/admin/models?repo=<r>&license=<l>&format=<gsnap\|tar>` | the file itself (anything but JSON): a `.gsnap` carrying model blobs or a `.tar` (or gzip-compressed `.tar.gz`/`.tgz`) of a Model2Vec model directory | `201`, the same answer |
| DELETE | `/api/v1/admin/models/<repo or blob hash>` | | `200 {"model", "removed": [blob...], "bytes"}` |
| POST | `/api/v1/admin/models/download` | `{"repo", "model_revision"?}` | `202 {"download": download}`: the download from Hugging Face runs in the background ([Model download](#model-download)) |
| GET | `/api/v1/admin/models/download` | | `200 {"download": download \| null}`: the running or last download |
| POST | `/api/v1/admin/models/download/cancel` | | `200 {"cancelled": bool, "download": download \| null}` |
| GET | `/api/v1/admin/aliases` | | `200 {"aliases": {alias: database}, "revision"}` (`ETag`: the revision) |
| PUT | `/api/v1/admin/aliases/<alias>` | `{"target", "mcp"?}` | `200 {"alias", "target", "mcp_exposed", "leftover_grants_removed"?}` (new alias or flip; `mcp` applies to a new alias only) |
| DELETE | `/api/v1/admin/aliases/<alias>` | | `200 {"alias", "removed": true, "grants_removed"}` (the grants on the alias go with it) |
| POST | `/api/v1/admin/aliases/<alias>/rename` | `{"name"}` | `200 {"alias", "renamed_from", "target", "mcp_sessions_moved", "grants_moved", "leftover_grants_removed"?}` (see Aliases) |
| GET | `/api/v1/admin/runs` | | `200 {"runs": [run...], "text_head_chars": 200}` (every loaded database) |
| GET | `/api/v1/admin/databases/<name>/runs` | | `200 {"database", "loaded": bool, "runs": [run...], "text_head_chars": 200}` |
| POST | `/api/v1/admin/databases/<name>/runs/cancel` | `{"id"}` | `200 {"database", "id", "cancelled": bool}` |
| GET | `/api/v1/admin/users` | | `200 {"users": [user...], "grants": [grant...], "revision"}` (users by name; every grant, also of `anonymous`; `ETag`: the revision) |
| POST | `/api/v1/admin/users` | `{"name", "admin"?}` | `201` user + `"token"` (shown once); `everyone` (access control off) `403` |
| GET | `/api/v1/admin/users/<name>` | | `200` user |
| DELETE | `/api/v1/admin/users/<name>` | | `200 {"name", "removed": true, "grants_removed", "mcp_sessions_ended"}` |
| POST | `/api/v1/admin/users/<name>/token` | | `200` user + `"token"` (shown once) + `"mcp_sessions_ended"`; `everyone` (access control off) `403` |
| DELETE | `/api/v1/admin/users/<name>/token` | | `200` user (`hasToken: false`) + `"mcp_sessions_ended"` |
| PUT | `/api/v1/admin/users/<name>/admin` | `{"admin": bool}` | `200` user |
| PUT | `/api/v1/admin/users/<name>/roles` | `{"roles": [string...]}` | `200` user |
| GET | `/api/v1/admin/grants` | | `200 {"grants": [grant...], "revision"}` (`ETag`: the revision) |
| POST | `/api/v1/admin/grants` | `{"subject", "database", "level"}` | `200` grant (new, or its level replaced) |
| DELETE | `/api/v1/admin/grants/<subject>/<database>` | | `200 {"subject", "database", "revoked": bool}` |
| GET | `/api/v1/admin/mcp` | | `200` the MCP state (see MCP; `ETag`: its revision) |
| PUT | `/api/v1/admin/mcp` | `{"enabled"?: bool, "expose_new"?: bool}` (at least one) | `200` the MCP state |
| PUT | `/api/v1/admin/mcp/databases/<name>` | `{"exposed"?: bool, "read_only"?: bool}` | `200` the MCP state + `"changed": {"name", "exposed", "read_only"}` |
| POST | `/api/v1/admin/databases/<name>/verify` | | `200` a verify result (see Verify, repair and swap) |
| POST | `/api/v1/admin/verify` | | `200 {"results": [verify result \| {"database", "ok": false, "error"}...], "ok"}` (every database) |
| POST | `/api/v1/admin/databases/<name>/repair` | `{"name"?}` (optional body) | `201` entry of the NEW database + `"repaired_from"`, `"repair"`, `"next"` |
| POST | `/api/v1/admin/databases/<name>/swap` | `{"with", "confirm": true}` | `200` entry + `"swapped_with"`, `"trash"`, `"reloaded"`, `"grants_removed"` |
| GET | `/api/v1/admin/recovery` | | `200 {"unclean_shutdown": report \| null}` (the last unclean shutdown, see Server) |
| GET | `/api/v1/admin/config` | | `200` the server settings: every key of `server.toml` (see Server settings; `ETag`: the file's revision) |
| PUT | `/api/v1/admin/config` | `{"set": {key: value \| null}}` | `200` the server settings + `"changed"`, `"applied"`, `"rewritten"` |
| GET | `/api/v1/admin/server` | | `200 {"server", "version", "allocator", "libc", "pid", "address", "url", "directory", "started_at", "uptime_ms", "databases": {"total", "loaded": [name...], "loading": [name...], "maintenance": [name...]}, "aliases", "unclean_shutdown": report \| null, "restart_pending": [key...], "readers", "query_cache_capacity", "memory": {"process_bytes", "live_bytes", "databases_bytes", "models_bytes", "models": [{"model", "bytes", "exact"}...], "machine_total_bytes", "machine_available_bytes", "limit_bytes", "limit_source", "configured_limit", "headroom_bytes", "available_bytes", "free_bytes", "free_basis"}}` (see Server) |
| POST | `/api/v1/admin/shutdown` | | `202 {"stopping": true, "pid"}`, then the server stops (see Server) |
| GET | `/api/v1/admin/server-backup?with_databases=1` | | `200` the server backup (a ZIP) as a download; the operator and admin users only (`everyone` `403`); see Server backup |

### Revisions (concurrent changes)

Several admins (browsers, scripts, the console) may change the server at once. Every change is
serialized on the server and written atomically, so no change is ever half applied or torn.
What a revision adds: a change made from a page that shows an OLD state (someone else changed
the object meanwhile) is refused instead of silently overwriting the other change.

| Object | File | Its revision | Changes that check it |
|---|---|---|---|
| users and grants | `access.toml` | `revision` of `GET users` and `GET grants` (and their `ETag`) | `POST users`, `DELETE users/<n>`, `POST`/`DELETE users/<n>/token`, `PUT users/<n>/admin`, `PUT users/<n>/roles`, `POST grants`, `DELETE grants/<s>/<d>` |
| aliases | `aliases.toml` | `revision` of `GET aliases` (and its `ETag`), `aliases_revision` of `GET databases` | `PUT aliases/<a>`, `DELETE aliases/<a>`, `POST aliases/<a>/rename` |
| the server settings | `server.toml` | `revision` of `GET config` (and its `ETag`) | `PUT config` |
| a database's settings | `databases/<name>/database.toml` | `revision` of its entry (every listing row; `GET databases/<name>` and `GET databases/<name>/settings` also as `ETag`) | `PUT databases/<name>/read-only`, `PUT databases/<name>/auto-load`, `PUT databases/<name>/settings` |

A revision is an opaque string (16 hex digits derived from the file's content: the same state
has the same revision, also after a restart or a console change). Send it as the `If-Match`
header (`"<revision>"`; `If-Match: *` checks nothing); a body field `revision` is refused as an
unknown field (`400`, code `0004`; it was accepted before 0.5.0). When the object has another
revision now, the change is refused with `412 Precondition Failed` and nothing changes:

```json
{"type": "https://server.graphersal.dev/docs/reference/errors.html#5009",
 "title": "Revision mismatch", "status": 412,
 "detail": "the users and grants changed by someone else since you read them (now revision 3f9c0a17d2b84e61); nothing was changed",
 "code": 5009, "retryable": false,
 "help": "changed by someone else: reload",
 "details": {"revision": "3f9c0a17d2b84e61"}}
```

Read the object again (it may already be what you wanted) and repeat the change with the new
revision. A change WITHOUT `If-Match` is applied to the current state, as before 0.3.0: the
console's commands, scripts and older clients send none. The web UI sends the revision of what
it shows with every change of an existing object (the Users tab, alias set/flip/rename/remove,
the read-only and auto-load toggles, every change of the Settings tab) and on a `412` shows the notice and reads the tab's data
again. Creating a database, deleting one, load/unload, promote, backups, restores, imports and
models take no revision (they create or remove whole objects and refuse what is no longer
possible on their own).

### Create

`POST /api/v1/admin/databases` makes a new EMPTY database:

- `kind`: `"plain"` (default) or `"layer"`; a `base` without `kind` makes a layer.
- `role`: `"normal"` (default) or `"base"`. A base is always read-only and may carry layers;
  a layer cannot be a base.
- `base`: a layer's base, which must be a `role = "base"` database (`409` otherwise).
- `schema`: a graphersal schema (JSON object) for the new graph; `400` when it does not parse,
  or when a layer's base data does not fit it.
- `description` (default `""`), `auto_load` (default `false`), `read_only` (default `false`).

The database is built in `tmp/` and renamed into `databases/` in one step: a failure leaves no
database (and a crash leaves only debris in `tmp/`, removed at the next start). The new Store
takes `server.toml`'s `[defaults]` (`chunk_bytes`, `damage_policy`). The answer comes when the
Store is written; the database is `unloaded`.

### Delete

Only an UNLOADED database (`409` with help `POST .../unload` otherwise). The directory moves to
`trash/<name>-<UTC time>/` (recoverable by hand). Refused (`409`) while an alias names the
database (help: remove or flip the alias) and for a base database that layers name.

Every grant on the database goes with it: `grants_removed` in the answer, each audited as a
revoked grant. A later database or alias of that name inherits nothing, and a restore of its
backup does not bring the grants back. If `access.toml` cannot be rewritten after the database
is gone, the answer is an error (`500`) and the grants stay, listed as `missing`, until revoked
or until the name is taken again (below).

### Grants left on a name

A grant on a name nothing holds (`kind: missing` in the grant listings: written by 0.2.0 or an
earlier 0.3.0 build, which kept a deleted database's grants, or left by a failed rewrite of
`access.toml`) never reaches what takes the name later. Create, clone, import, a restore into a
new or a deleted database's name, a new alias (`PUT aliases/<alias>`) and the new name of an
alias rename remove those grants first, before the name becomes reachable, each audited as a
revoked grant; the answer then carries `"leftover_grants_removed": N` (absent when there were
none), the console prints a warning and the web UI shows a warning notice. When `access.toml`
cannot be rewritten then, the operation is refused and nothing changes. Until then such a grant
is listed and can be revoked (`DELETE grants/<subject>/<name>`).

### Clone

A fork of the database's latest state into a new database: same `kind`, `role`, `base`,
`description` and `read_only`, `auto_load` off, a new Store identity, independent afterwards.
Works on a loaded database (no unload needed) and on an unloaded one. Built in `tmp/` like a
create.

### Load and unload

`load` answers at once; poll `GET /api/v1/admin/databases/<name>` until `state` is no longer
`loading` (then `loaded`, `failed` with `reason`, or `needs-model` with `model`). Loading a
layer loads its base into a shared pool first. Requests to `/db/<name>/...` of a database that
is not loaded answer `409` (code `7503`, `details.state`, help `load it: POST
/api/v1/admin/databases/<name>/load`); while it loads, `503` with `Retry-After: 1` (code
`7002`).

`unload` answers once the database is unloaded: running requests and scheduled jobs get up to
30 s, then its Store is closed. Unloading a base that loaded layers use is refused (`409`).

### Promote

`POST /api/v1/admin/databases/<name>/promote` (no body) turns an UNLOADED plain database into a
base: `role` becomes `base` and `read_only` `true` in its `database.toml`; its data stays as it
is, and layers can be created over it at once (`POST /api/v1/admin/databases {"name", "base":
"<name>"}`). A layer binds to the base's identity (its graph id and last commit), and nothing
writes a base's Store after this (a base is never opened for writing: it is served as an
empty, read-only layer over the shared base), so that identity stays fixed.

**A base is frozen forever** (a design decision): promotion is one way, and no route turns a
base back into an ordinary database. To change a base's data, build a new base (clone the
database before promoting it, or import again) and rebuild the layers over the new one.

Refused with `409`: a database that is loaded, being loaded or unloaded (help: `POST
.../unload`, then promote again); a layer (help: export it with `materialize=true` and import
the file with `role=base`); a base; a `needs-model` database (help: add the model first; a
base cannot get a model later); a failed one. An unknown name is `404`.

### Reset a layer

`POST /api/v1/admin/databases/<name>/reset-layer` with `{"confirm": true}` discards every change
of the layer database `<name>` over its base; the base and the other layers over it are not
touched. The reset is ONE commit of the layer's own Store (the engine's layer reset): the Store
and its history stay, so a rollback of the Store (or a backup) can go back before it ([Reset a
layer](../guide/databases.md#reset-a-layer)).

Kept: the name, kind and base, `database.toml` (description, read-only and auto-load flags,
query limit overrides), the grants (also via aliases), the aliases, the MCP settings, the
history and the layer's scheduled job definitions (set back in the same commit). Discarded: the
data changes and the layer's own schema and other catalog changes. A loaded layer is reset in
place and stays loaded (`inPlace: true`); the reset waits for queries running on it at most
30 s.

The answer is the entry plus:

```json
{
  "name": "scratch", "kind": "layer", "base": "world", "state": "loaded",
  "discarded": {
    "added": {"vertices": 2, "edges": 1},
    "modified": {"vertices": 1, "edges": 0},
    "removed": {"vertices": 0, "edges": 1}
  },
  "schema_reset": false,
  "definitions_reset": 1,
  "jobs_kept": 1,
  "in_place": true
}
```

`schema_reset`: the layer's own schema was discarded; `definitions_reset`: catalog definitions
that differed from the base's (before the layer's jobs were set back).

`400` without `"confirm": true`. `409` for a plain database (help: restore a backup), a base
(help: names its layers' reset), a failed database, a layer being loaded or unloaded, or a
loaded layer whose queries did not end within 30 s (help: its runs, to cancel them); `500` when
the layer Store cannot be opened or written (a damaged layer: restore a backup, or delete and
create it again; nothing changed). Audited as `LayerReset`.

### Read-only and auto-load

`read-only` is persisted in the database's `database.toml` and, when the database is loaded,
applied at once: writes through its API and MCP endpoint are refused with a read-only error;
a running request finishes. A base refuses `false` (`409`). `auto-load` is persisted only.

### Give a database a model

`POST /api/v1/admin/databases/<name>/models` with `{"repo": "<repo>"}` adds the embedding model
`repo` of the shared models (`models/`) to the plain database's own Store: ONE commit of its
Store defining it, from the files of its shared blob; the blob is hard-linked to the shared copy
afterwards (copied with a warning in `warnings` where the file system has no hard links). With
`"default": true` the model then becomes the default model, as [The default
model](#the-default-model) (its own commit, only when it changes). A model its Store holds
already is not imported again (`"attached": false`).

- A loaded database takes the model through its open Store: its next queries can use it
  (`"loaded": true`).
- An unloaded database (also `needs-model`, or offline through the console) is changed on its
  closed Store, without loading its graph.

| Status | When |
|---|---|
| `200` | the entry + `model`, `attached`, `default_changed`, `changed` (`attached` or `default_changed`), `default_model` (now), `loaded`, `models` (the repositories its Store holds now), `warnings` |
| `400` | `repo` missing, empty or not a string; an unknown field |
| `404` | no such database; a repository the shared models lack (help: the repositories they hold, or how to add one) |
| `409` | a layer (its base's models serve it), a base (frozen), a read-only database (help: `PUT .../read-only {"read_only": false}` first), one being loaded or unloaded |

The create body (`POST /api/v1/admin/databases`) takes `"models": ["<repo>", ...]` and
`"default_model": "<repo>"` (one of `models`, or a repository the shared models hold: it is added
to `models`): the models go into the new Store in `tmp/` before the database appears; `400` for a
layer or base (before anything is built), `404` for a repository the shared models lack; a
failure leaves no database.

Audited: `database '<n>': embedding model <repo> added from the shared models` (and the default
model's line when it changes). The console: `models attach NAME REPO [--default]`, `db create
NAME --model REPO --default-model REPO`.

### The default model

`PUT /api/v1/admin/databases/<name>/default-model` with `{"model": "<repo>"}` makes that embedding
model the database's default (the one `embed(text)` and text queries use without a model name);
`{"model": null}` clears it (then `embed()` without a name uses `hash-ngram/1`). `model` is
required. The change is ONE commit of the database's own Store (it follows the Store's history);
nothing is committed when it is the default already (`"changed": false`).

- A loaded database is changed through its open Store: its next queries use the new default
  (`"loaded": true`); a model already loaded stays loaded, nothing is unloaded or loaded.
- An unloaded database (also `needs-model`, or offline through the console) is changed on its
  closed Store, without loading its graph (a commit appended to its journal); it uses the new
  default from its next load.

| Status | When |
|---|---|
| `200` | the entry + `default_model` (now), `previous_default_model`, `changed`, `loaded`, `models` (the repositories its Store holds) |
| `400` | `model` missing or neither a string nor `null`; a model its Store does not hold (the error names the ones it holds; help: the settings list them, and `POST .../models` adds one of the shared models) |
| `404` | no such database |
| `409` | a layer (its base's models serve it), a base (frozen), a read-only database (help: `PUT .../read-only {"read_only": false}` first), one being loaded or unloaded |

Audited: `database '<n>': default embedding model <repo> (was <repo>)`. The console: `models
default NAME MODEL` / `models default NAME --none`.

### Database settings

`GET /api/ui/admin/databases/<name>/settings` answers everything about one database (the web UI's
Settings tab, `graphersal-server db info NAME`); `<name>` may be an alias (then
`requested` names it and the rest is its database's):

| Field | Meaning |
|---|---|
| `name`, `requested`? | the database's real name; the alias asked for (absent otherwise) |
| `revision` | of its `database.toml` (also the `ETag`): what a change is based on |
| `database` | its listing row, measured for this database alone (Entry, plus `size_bytes`, `memory_bytes`, `shared_memory_bytes`, `pooled`/`pooled_by`, `link_warning`): state, kind, role, base, `read_only`, `auto_load`, `description`, `created` |
| `aliases` | the aliases naming it |
| `layers` | a base: the layers over it |
| `limits` | `loaded`, `reload_needed` (loaded, and what its next load reads differs from what it runs under now), `applies` (when a change applies, as text), `server_error` (a `server.toml` that cannot be read, else `null`), `keys`: one row per key of `[limits.query]` in file order: `key`, `override` (the database's own value, `null` when none), `server` (`server.toml`'s or `null`), `effective` (what the next load uses: the override, else the server's), `source` (`database` \| `server` \| `none`), `in_effect` (only while loaded: what its session runs under now) |
| `durability` | S3: the journal durability ([Journal Durability](../guide/durability.md)): `value` (the mode in its `database.toml`, `every-commit` when unset), `loaded`, `in_effect` (the mode its loaded Store was opened with; `null` when not loaded, and for a base, whose Store is never opened), `reload_needed` (loaded and `in_effect` differs from `value`: a change waits for the next load), `applies` (as text), `max_interval_ms` (`3600000`), `locked` (a base: only `every-commit`), `help` (a base's reason, else `null`) |
| `mcp` | `enabled`, `endpoint_built`, `serving`, `revision` of the MCP settings and `names`: the MCP rows of the database and its aliases (the fields of the MCP state's `databases`); or `{"error"}` |
| `grants` | the grants that reach it: `{"subject", "database", "level", "via": "database" \| "alias" \| "all"}` (on its name, on an alias naming it: only through that alias, on `*`) |
| `admins` | the users with the admin role: they reach every database |
| `backups` | `count`, `bytes`, `latest` (the newest backup row, or `null`) |
| `store`, `store_error` | the Store's creation parameters (fixed for its life) and position, read with the engine's `Store::inspect` (works while it is loaded): `store_id`, `graph_id`, `damage_policy` (`maintenance` \| `continue`), `chunk_bytes`, `created_at` (RFC 3339 UTC), `format_version`, `backend` (`directory`), `commit_seq`, `last_commit_at`, `layer_base` (a layer Store's base identity), `snapshots`, `wal_bytes`, `clean`, `models` (the repositories of the embedding models its catalog holds; a layer: none), `default_model` (the default one's repository, or `null`); read-only. `store_error` instead when the Store cannot be read |
| `server_defaults` | round 4: what a NEW database starts with, shown beside the database's own values: `auto_load`, `read_only`, `durability`, `chunk_bytes`, `damage_policy` (`server.toml [defaults]`), `mcp_expose_new` (`mcp.toml`); or `{"error"}` |
| `recovery` | round 3: `maintenance` (bool), `damage` (the damage report of a database in maintenance, else `null`), `needs_model` (the missing model's repository of a `needs-model` database, else `null`), `last_verify` (`null` = never verified, or the last verify: `version`, `at`, `verdict`, `how`, `problem_count`, `problems` (the first 100, as in a verify result), `models_missing`, `error` (verdict `failed`), `headline` (in words)), `help` (in maintenance: repair or restore), `unclean_shutdown` (`null`, or `{"detected_at", "previous_pid", "check"}` when the last unclean shutdown's check covered this database: `check` is its entry of `unclean_shutdown.databases`, see Server) |

`PUT /api/v1/admin/databases/<name>/settings` changes what can change at runtime, all given fields
in ONE atomic write of `database.toml`, based on the `revision` (else `If-Match`; stale: `409`
with the current one, nothing changed):

| Field | Rule | Takes effect |
|---|---|---|
| `description` | one line, at most 1000 characters (no line breaks, tabs or control characters); `""` clears it | at once |
| `read_only` | `bool`; a base refuses `false` (`409`, help: make a layer over it) | at once: a loaded database is flipped (a running request finishes under the old mode) |
| `auto_load` | `bool` | at the next server start |
| `durability` | `"every-commit"`, `"os"` or `"interval-<ms>"` (`<ms>` a whole number from 1 to 3600000); a base refuses any other mode than `"every-commit"` (`409`, help: set it on a layer over it); `"every-commit"` removes the key from the file | at the database's NEXT LOAD (unload + load, or a restart): the engine opens a Store with it and has no switch of an open Store, so a loaded database keeps the mode it was opened with until then (`durability.reloadNeeded` in the answer) |
| `limits` | `{key: n \| null}`, keys of `[limits.query]` (`timeout_ms`, `max_operations`, `max_string_size`, `max_array_size`, `max_map_size`, `max_traversers`, `max_materialized_bytes`, `max_value_depth`): a whole number `0..=9223372036854775807` sets the override (`0` = no limit; for `max_value_depth` the default 128), `null` clears it (the server's default applies again) | at once: a loaded database's runs that start afterwards use it (a run already going keeps its limits); a database that is not loaded uses it from its next load (`limits.reloadNeeded`: a hand edit of a file not applied yet) |

At least one field; a change takes the real database name (an alias is `404` with a help naming
the database's route). Refusals before anything is written: `400` for an empty change, an
unknown key (`memory_limit` names `server.toml`), a negative, fractional or non-number value,
a durability that is not a mode (the error names the modes), a bad description or an unknown
body field; `404`; `409` (stale revision, a base's read-only or durability, a failed
database). The answer is the settings (with the new `revision`) plus `"changed"`: the fields
in body order (`description`, `read_only`, `auto_load`, `durability`, `limits.<key>`). Each
field is audited: `database '<n>' description set to "..."` (or `cleared`), `read-only
on|off`, `auto-load on|off`, `durability <mode> (applies at its next load)`, `query limit
<key> = <n> (applies to its new runs)` or `query limit <key> cleared (the server's default
applies to its new runs)`.

### Aliases

`PUT aliases/<alias> {"target"}` creates an alias or points it at another database (a flip):
`/db/<alias>/...` and MCP sessions that selected the alias follow at once, and so do the grants
on the alias. `DELETE` removes it and the grants on it (`{"alias", "removed": true,
"grants_removed"}`). An alias names a database, never another alias.

A NEW alias never inherits grants left on its name ([Grants left on a name](#grants-left-on-a-name));
a flip keeps the alias's grants.

`POST aliases/<alias>/rename {"name"}` gives the alias a new name and keeps its database, in one
atomic rewrite of `aliases.toml`. The answer: `alias` (the new name), `renamed_from` (the old
name), `target`, `mcp_sessions_moved` (the open MCP sessions on `/mcp` that had selected the old
name: they move to the new one, and the next answer of each carries one note, see
MCP), `grants_moved` (the grants on the old name, now on the new one in `access.toml`).
Refused: an old name that is no alias (`404`; a database name is `409` with
the help: databases have no rename, point an alias at it), an invalid new name (`400`), a new
name a database, another alias or the alias itself holds (`409`, help naming the listing), a
broken `aliases.toml` (`409`). After a rename `/db/<old name>/...` (also `/db/<old>/mcp`) is
`404`; open playground pages under the old name stop working.

### Backup

`POST .../<name>/backup` writes a verified ZIP backup of the database's latest state into
`backups/<name>/<UTC time>.zip` (the time with dashes instead of colons, such as
`2026-11-22T10-00-00Z`; `-2`, `-3`, ... when that exists). Every entry is read back and checked;
damage fails the backup and nothing is kept. It works on a loaded database (its open Store; an
unload waits for it) and on an unloaded one. The archive is written in `tmp/` and renamed into
place; a sidecar `<backup>.toml` beside it records the database's `kind`, `role`, `base`,
`description` and, for a layer, its base's identity. A layer's backup holds only the layer: it
restores only over the same base.

Scheduled backup jobs of a database (its playground's Jobs panel, `/db/<name>/api/v1/jobs/...`)
are not part of the admin API: they write only below `server.toml [jobs] backup_root`, a
job's path relative to it; an absolute path or one leaving the root is refused when the job is
defined ([Backup jobs](../guide/backups.md#backup-jobs)).

A backup object:

| Field | Type | When | Meaning |
|---|---|---|---|
| `database` | string | always | the database backed up |
| `backup` | string | always | its name (the UTC time with dashes): what `restore` takes |
| `file` | string | always | `backups/<database>/<backup>.zip`, relative to the server directory |
| `bytes` | number | always | the archive's size |
| `created` | string | sidecar | UTC, RFC 3339 |
| `kind`, `role` | string | sidecar | the database's kind and role when it was taken |
| `base` | string | layers | the base database's name when it was taken |
| `layer_base` | string | layers | the base's identity (`graph <lineage id> at commit <n> (commit time <micros>)`) |

### Restore

`POST .../<name>/restore {"backup": "<backup>", "name"?: "<new>"}` restores the backup
`<backup>` (or `<backup>.zip`) of `<name>`:

- without `name` (or `name` = `<name>`): over the database `<name>` itself, which must be
  UNLOADED (`409`, help `POST .../unload`). The new Store is built in `tmp/`; the old directory
  moves to `trash/<name>-<UTC time>/` (`"trash"` in the answer), then the build is renamed into
  its place. The database keeps its `auto_load`, `read_only` and `description`. When `<name>`
  no longer exists (deleted), the backup becomes a new database of that name. A base that
  layers name is not replaced (`409`: restore it into a new name).
- with another `name`: a new database (`409` when the name is taken), `auto_load` off, built in
  `tmp/` like a create.

A restore never brings grants back: a deleted database's grants were removed with it, and a
restore into a new name starts without any (grant access again). A restore over the existing
database keeps its grants.

A layer's backup is checked against its base: the base database the sidecar names (without a
sidecar: any base database) must be a `role = "base"` database whose identity is the one the
layer was built over; otherwise `409` naming that identity (and the base databases that have
it, if any). Unknown backup: `404` with help `GET .../<name>/backups`. The restored database is
`unloaded`.

### Server backup

`GET /api/v1/admin/server-backup` answers ONE ZIP archive of the whole server (the format and the
restore: [Back up the whole server](../guide/backups.md#back-up-the-whole-server)): `server.toml`, `aliases.toml`, `access.toml`,
`mcp.toml`, every database's `database.toml` (its settings, not its data), `models.json` (the
shared models: repository, identity, licence, blob hash and size, the databases using them) and
`manifest.json` (the format and its version, the server version, the time, the source
directory's name, every entry's length and SHA-256, the databases and what was left out and
why). `?with_databases=1` adds a fresh verified backup of every database
(`databases/<name>/backup.zip` + `backup.toml`, the same backup as `POST .../backup`, taken
from the open Store of a loaded database) and every shared model blob (`models/blobs/...`): a
full backup. A database whose backup fails (damaged, failed) is left out and named in the
manifest; the download still succeeds.

The server copies the configuration files under their writers' locks (the registry's, the
access file's, the MCP settings'), so the archive is one consistent state, and builds the
archive in `tmp/` before the answer starts (a full backup of large databases takes a while).
Headers: `Content-Type: application/octet-stream`, `Content-Disposition: attachment;
filename="<dir name>-server-backup-<UTC time>.zip"`, `X-Graphersal-Server-Backup: config |
with-databases`, `X-Graphersal-Databases` (how many databases' data it holds),
`X-Graphersal-Skipped` (the databases a full backup left out, comma-separated). Another query
parameter or value: `400`.

The archive holds the users' token HASHES (never a token) and every grant: it is a secret
([Server backups are secrets](../guide/security.md#server-backups-are-secrets)). Only the operator token and admin users get it;
`everyone` of a server without access control is refused (`403`), as for the shutdown. Every
download is audited (`server backup (configuration only, <bytes> bytes) downloaded`, with the
actor). The console's `graphersal-server backup` uses this route when a server runs.

### Export

`GET .../<name>/export` answers a packed snapshot (`.gsnap`) of the database's latest state as a
download: `Content-Type: application/octet-stream`, `Content-Length`,
`Content-Disposition: attachment; filename="<name>.gsnap"` (`<name>.layer.gsnap` for a layer
snapshot), `X-Graphersal-Snapshot: full | layer`, `X-Graphersal-Models: included | excluded`.
The query:

- `models` (default `true`): carry the embedding models' blobs. `false`: the model definitions
  stay in the snapshot's catalog, the blobs are left out (an importer resolves them by name).
- `materialize` (default `false`, layers only): `false` writes a LAYER snapshot (only the
  layer's changes; it loads only over the same base and never carries models); `true` writes a
  standalone full snapshot of everything the layer shows (portable; with the base's models
  unless `models=false`).

Other parameters or values: `400`. It works on a loaded database (its open graph at its last
commit; writes wait while it is encoded) and on an unloaded one (read from its files). The file
is written into `tmp/` first and streamed from there (removed after the answer), so an error
is still a JSON answer.

### Import

A new database from another one, in three forms:

- **Upload** (the web UI's Import tab): `POST /api/v1/admin/import?name=<name>` with the file as the raw
  request body (`Content-Type: application/octet-stream`; not multipart) and a
  `Content-Length`. Query parameters (URL-encoded): `name` (required), `base` (a layer's base
  database), `format` (`snapshot`, `store`, `graphson`, `graphml`; default: detected),
  `description`, `role` (`normal`, the default, or `base`; anything else `400` before the body
  is read), `mcp` and `rebase_jobs` (`true`/`false`, see below); any other parameter `400`. The body is streamed into `tmp/upload-*.bin`, never
  held in memory, imported, then removed. Its size limit is `server.toml`'s
  `[limits] upload_bytes` (default 4 GiB), announced as `upload_bytes` by the root
  `GET /api/info`: check the file's size against it before sending. A body over the limit is
  `413` with `Connection: close`: a declared `Content-Length` over the limit is answered at once,
  WITHOUT reading the body (code `0006`, with help; a client sending `Expect: 100-continue` gets the
  `413` instead of its `100`); a body without a declared length (chunked) is answered `413` as
  soon as it grows over the limit (code `0006`, naming `upload_bytes`). Either way the server
  then closes the connection cleanly: the client reads the whole answer, then EOF. An invalid or
  taken name is answered before the body is read (the connection is then closed too). Upload with
  `XMLHttpRequest` for a progress bar (`xhr.upload.onprogress`; `fetch` has none); the import
  itself runs within the request (the answer comes when the database is written).
- **Path** (the console while a server runs): `POST /api/v1/admin/import` with
  `Content-Type: application/json` and `{"path": "/absolute/path", "name", "base"?, "format"?,
  "description"?, "role"?, "mcp"?, "rebase_jobs"?}`: the server reads the file or directory on its own machine. A relative path
  is `400`, a missing one `404`.
- **Inbox** (the web UI's Import tab, the console's `import DIR --inbox FILE`): the same JSON
  form with `{"inbox": "<entry name>"}` instead of `"path"` (exactly one of the two, else
  `400`): one entry of the server directory's import inbox `imports/`. A name that is not one
  plain entry (a separator `/`, `\` or `:`, a leading `.`, `..` included) is `400`, a missing
  entry `404` (help: `GET /api/v1/admin/imports lists the import inbox`), a symbolic link leading
  outside `imports/` `409`. The file stays in the inbox.

`GET /api/v1/admin/imports` lists the inbox (an older server directory gets `imports/` here):

| Field | Type | Meaning |
|---|---|---|
| `dir` | string | the inbox's absolute path on the server's machine |
| `imports[].name` | string | the entry's name (what `"inbox"` takes), sorted |
| `imports[].kind` | string or null | `snapshot`, `store`, `graphson`, `graphml` guessed from the name (`.gsnap`; `.gstore` or a directory holding a Store; `.json`/`.jsonl`/`.graphson`; `.xml`/`.graphml`), else `null`; the import still detects the content |
| `imports[].directory` | bool | a directory (a Store directory) |
| `imports[].bytes` | number | its size (a directory: every file below it) |
| `imports[].modified` | string or null | last modification, RFC 3339 UTC |

Entries starting with `.` and symbolic links leading outside `imports/` are not listed.

Sources, detected from the content (a file name never decides a snapshot):

| Source | Result |
|---|---|
| packed snapshot `.gsnap`, full | a plain database; its embedding models come along when it carries them; when it names a model without carrying it, the model is taken from the server's shared `models/` when that holds it (hard-linked like any shared blob, listed in `models_resolved`), else the database is created in the state `needs-model` (`model` names it; kept across restarts, cleared by `POST /api/v1/admin/models` or the first successful load) |
| packed snapshot, layer (`.layer.gsnap`) | a layer database over the `role = "base"` database with the snapshot's base identity: `base` names it, else the only base database with it; none (or the named one does not match): `409` naming the identity |
| Store directory or single-file `.gstore` | copied file by file into a directory Store (verified; its creation parameters come along); a layer Store is matched with its base like a layer snapshot. A model blob the Store lacks is filled into the copy from the server's shared `models/` (checked by its SHA-256, then hard-linked to `models/`; its model listed in `models_resolved`, a note says it was filled). A blob `models/` lacks too is left out of the copy, and the database is created in the state `needs-model` like a snapshot naming a model it does not carry (`model` and `models_missing` name it; `POST /api/v1/admin/models` with the model resolves it; a load before that answers `needs-model` again). A blob `models/` holds damaged (its bytes do not match its name) is `500`, the error naming the file `models/blobs/<2 hex>/<hash>`, with help; a damaged blob in the source Store itself fails the copy's verification (`500`) |
| GraphSON (`.json`, `.jsonl`, `.graphson`) or GraphML (`.xml`, `.graphml`) | a plain database holding the file's graph (the Store gets `server.toml`'s `[defaults]`); data GraphSON cannot hold is skipped and noted |

Without an extension (an upload) a file that is neither a snapshot nor a Store is GraphSON when
its first character is `{` or `[`, GraphML when it is `<`; anything else is `415`. `base` for a
source that is not a layer is `400`; a file that does not read as its format `400`.

`role=base` makes the new database a base (`role: base`, `readOnly: true`, frozen forever, see
Promote) holding the source's data. Only a plain source becomes a base: a full snapshot, a
plain Store, GraphSON or GraphML. A layer source (layer snapshot or layer Store) is `400`; a
source naming an embedding model that neither it nor `models/` carries is `409` (a base cannot
get a model later; help: add the model to `models/` and import again, or import it as an
ordinary database, add the model, then promote it). A model `models/` holds is taken from
there before the base is frozen.

The answer is the new entry (state `unloaded`, or `needs-model`) with `"import"`:

| Field | Type | When | Meaning |
|---|---|---|---|
| `format` | string | always | `snapshot`, `store`, `graphson`, `graphml` |
| `layer_base` | string | layers | the base identity the layer was built over |
| `models_missing` | [string] | always | the models (repositories) named but not carried, and `models/` lacks them (the database is `needs-model`) |
| `models_resolved` | [string] | always | the models taken from `models/` at the import: named but not carried (a snapshot), or whose blob a Store lacked (filled into the copy) |
| `skipped` | number | always | values, entries or elements the import skipped (GraphSON) |
| `notes` | [string] | always | what was skipped or converted, missing models, the jobs below in words |
| `jobs_outside` | [object] | always | the stored jobs writing outside the backup root (`server.toml [jobs] backup_root`): `job`, `path` (as stored), `reason`, `rebased_to` (the path under the root it was rewritten to, or `null`), `will_run` (`false`: dropped at the database's first load, never run) |

**Stored jobs.** A Store or snapshot made elsewhere may carry scheduled jobs writing outside this
server's backup root (an absolute path of another machine, typically). The server never runs
them: every load drops them before the database serves. The import lists them in `jobs_outside`.
With `rebase_jobs` (`true`) each such BACKUP job is rewritten in the new Store before the database
appears: its path (and its file effect) becomes `<backup root>/<name>/<job>` (the job name with
characters other than `A-Z a-z 0-9 . _ -` as `_`), its other fields stay, and it runs there
(`willRun: true`). A job of another action writing outside the root is not rewritten. The jobs
are read only when the Store's catalog holds any (one more load of the graph); a Store that
cannot be opened at the import (`needs-model`) is not checked (a note says so; its first load
drops what writes outside). A base checks none (a base runs no jobs); GraphSON and GraphML carry
none. See [Jobs from an imported store](../guide/backups.md#jobs-from-an-imported-store).

The database is built in `tmp/` and renamed into `databases/` in one step: a failed import
leaves nothing behind.

### Models

The server keeps ONE copy of every embedding model blob in `models/blobs/<2 hex>/<sha256>`
and puts a hard link of it into each database's `store/blobs/` (Store blobs are
content-addressed and immutable: for the engine it is an ordinary blob file; a database's
prune or delete removes only its link; an export embeds the bytes). Every create, clone,
import and restore shares the new database's model blobs this way before the database
appears, and the server does it at start for every idle database. Where the file system
refuses hard links (another file system, FAT/exFAT, most SMB shares, FUSE mounts) the blob is
copied instead, with a warning in the log, in an import's `notes`, in the model row and the
database row (`link_warning`). `models/models.toml` is a derived index (rebuilt at every
listing and model change; edits are lost). Back up a server directory with `rsync -H` to keep
the links (`cp -r` or a zip duplicates them: bigger, still correct).

A model (one blob):

| Field | Type | When | Meaning |
|---|---|---|---|
| `repo` | string or null | always | the repository (`owner/name`) from the model's own manifest; `null` for a blob that is not a model archive |
| `identity` | string or null | always | `model2vec/<repo>@<12 hex>` |
| `license` | string or null | always | the licence (SPDX id) |
| `blob` | string | always | the blob's SHA-256 (hex) |
| `bytes` | number | always | its size |
| `users` | [string] | always | the databases whose Store holds it |
| `waiting` | [string] | always | the `needs-model` databases waiting for its repository |
| `copied` | bool | always | some user holds a copy, not a link |
| `copied_in` | [string] | always | those users |
| `link_warning` | string | when copied | the warning text |
| `links` | number | unix | the hard links of the file in `models/blobs/` (`1`: no database links it) |

`POST /api/v1/admin/models` adds models: `{"path": "/absolute/path"}` names a Model2Vec model
directory (`repo` and `license` for a directory that does not name them), a tar archive of
one (uncompressed or gzip-compressed), or a `.gsnap` carrying model blobs, read on the server's machine (a relative path `400`, a missing one `404`, one
that holds no model `400`); `{"repo"}` alone names a model `models/` already holds (`404` with
help when it does not). Then every plain `needs-model` database whose repository `models/` now
holds gets it (the blob its catalog references restored from `models/`, or, when its catalog
has no definition of the model, the model imported from the blob's files) and becomes
`unloaded` (`resolved`); the others stay (`still_missing`). A base is never resolved (it is
frozen; only a hand-edited `database.toml` could mark one). An import of a snapshot that names
a model it does not carry takes it from `models/` right away when `models/` holds it (see
Import), so only a model `models/` lacks leaves a database `needs-model`.

The **upload form** sends the file itself as the body (`Content-Type:
application/octet-stream`, anything but JSON) with the query parameters `repo`, `license` (as
in the JSON form) and `format` (`gsnap` or `tar`, which also names a gzip-compressed tar;
default: detected from the content; a file of another format than the one named is `400`); any other parameter `400`. The body is
streamed into `tmp/` exactly like an import upload (same `[limits] upload_bytes`, same `413`
behaviour, an empty body `400`), added as a path, and removed. A file that is neither a packed
snapshot nor a tar archive is `400`. A tar archive is POSIX ustar (`tar -cf
model.tar -C potion-base-8M .`, or `tar -cf model.tar potion-base-8M`), uncompressed or
gzip-compressed (`tar -czf model.tar.gz ...`; told apart by the gzip magic bytes, not the file
name; zstd and other compressions are not taken): the model directory is the archive's root or
its only top-level directory. A gzip file is decompressed into `tmp/` first, at most
`[limits] upload_bytes` bytes (a decompression bomb is refused with `400` once it passes them;
a corrupt or truncated gzip file, or one that does not hold a tar archive, is `400` too, all
as `not a usable model archive: ...`). It is unpacked into `tmp/` first and
refused as a whole (`400`, `not a usable model archive: ...`) for an absolute path, a `..`
component, a backslash or a colon in a name, a symbolic or hard link, a device or FIFO, a GNU
long name, more than 1000 entries, nesting deeper than 16 directories, a file in it twice, an
entry past the end or a broken header checksum; pax headers and macOS resource forks (`._*`)
are skipped. The bytes written are bounded by the (uncompressed) archive itself. The console's
`models add FILE.tar` (or `FILE.tar.gz`) takes the same archives.

`DELETE /api/v1/admin/models/<repo>` (the repository's slash is part of the path) removes every
blob of the repository from `models/` (a blob hash removes that blob); refused (`409`, the
message names them, with help) while any database holds one of its blobs, waits for it, or
names it in its Store's catalog.

### Model download

`POST /api/v1/admin/models/download` with `{"repo": "owner/name", "model_revision"?: "main"}`
downloads a Model2Vec model from Hugging Face on the server itself (the engine's download: the
three model files, the card, the licence files and the repository's metadata; each hash the
hub states checked; the model loaded once as a check), imports it into a scratch Store in
`tmp/` and adds its blob to the shared `models/` like any added model; then every plain
`needs-model` database waiting for the repository gets it (`added.resolved`). One download
runs at a time (a second one `409`, naming the running one). A repository or revision that is
not one is `400` before anything runs. The answer is `202` with the download's first state;
the console offline (no server: it holds the lock) runs it to its end and answers `200`.

Where from: `https://huggingface.co`, or the endpoint in the server process's environment
variable `GRAPHERSAL_HF_ENDPOINT` (a mirror); a gated or private repository needs the token in
`HF_TOKEN` (sent to that endpoint's host only). A request cannot name the endpoint (a body with
any other field is `400`): the server would fetch any URL for its client.

`GET /api/v1/admin/models/download` answers the running or last download since the server
started (`null`: none); `POST /api/v1/admin/models/download/cancel` asks it to stop at its next
chunk (`cancelled: true`; nothing is kept; `false` when none runs; offline `409`). A download:

| Field | Type | Meaning |
|---|---|---|
| `id` | number | unique within this server run |
| `repo`, `revision` | string | what is downloaded |
| `state` | string | `running`, `done`, `failed`, `cancelled` |
| `phase` | string | `download` (fetching and checking), `install` (adding to `models/`) |
| `actor` | string | who started it (`operator`, `user:<name>`) |
| `started_at`, `finished_at` | string, string or null | RFC 3339 UTC with milliseconds (`Z`) |
| `file` | object or null | the file being fetched: `name`, `bytes`, `total` (the size the hub states, or null) |
| `files_done` | [object] | the files fetched completely: `name`, `bytes` |
| `received_bytes` | number | every file together |
| `cancel_requested` | bool | a cancel was asked for |
| `report` | object or null | once downloaded: `identity`, `commit`, `dimension`, `license` (SPDX id or `unknown`), `license_file`, `gated`, `base_models` (`[{"repo", "license"}]`), `warnings` (an unknown or non-commercial licence, custom terms, a gated repository), `files` |
| `added` | object or null | when `done`: as the answer of `POST models` (`added`, `resolved`, `still_missing`, `notes`) |
| `error`, `error_kind` | string or null | when `failed`/`cancelled`: the text, and `invalid-request`, `refused` (401/403: private or gated, a token needed), `not-found`, `transfer`, `integrity`, `not-a-model`, `io`, `cancelled`, `install` |
| `notes` | [string] | e.g. the repository's metadata could not be read (licence unknown) |

Audited: `model download of R (REV) started`, `model R (REV) downloaded into models/: <identity>,
licence L`, `model download of R (REV) failed: <reason>`. The state lives in memory: a restart
forgets the last download (a download running at the stop is cancelled).

### Runs

The run administration: every query that waits or runs on a loaded database, whatever its
client (a browser page under `/db/<name>/`, an MCP agent on `/mcp` or `/db/<name>/mcp`, a
script calling `/db/<name>/api/v1/execute`), and stopping one of them. It is part of the admin
surface and has its access rules (none in this version: the loopback listen and the
`Host`/`Origin` checks); the query texts are other clients' data, so they are offered only here:
the databases' own mounts keep the playground engine's `/db/<name>/api/v1/admin/runs` (and `/db/<name>/api/admin/runs`) off (`404`),
and a page under `/db/<name>/` shows no Runs button. The server's web UI has a **Runs** tab (and
a "Runs…" button on each loaded database's row).

`GET /api/v1/admin/runs` lists the runs of every loaded database (by database name, then oldest
first); `GET /api/v1/admin/databases/<name>/runs` those of one database (`loaded: false` and no
runs when it is not loaded; `404` for an unknown name, `409` offline). A run:

| Field | Type | Meaning |
|---|---|---|
| `database` | string | the database it runs on |
| `id` | number | its id, unique within the database (not across databases) |
| `client` | string | the client's key: `page:<id>` (a page's `X-Graphersal-Client`), `anon:<n>` (a request without that header), `mcp:<session>` or `mcp`, ...; with an identity (every request but anonymous's) prefixed `<length>:<identity>/`, e.g. `10:user:alice/page:tab1` |
| `run_id` | string or null | the client's own id of the run (a request's `run_id`, an MCP request id) |
| `kind` | string | `query`, `layout`, `tool` (an MCP tool call), `other` |
| `state` | string | `queued` (its job waits for the database's session) or `running` |
| `cancelled` | bool | stopped: it ends at its next check (or when it starts) |
| `started_at` | string | when it was registered (RFC 3339 UTC with milliseconds) |
| `duration_ms` | number | the time since then, waiting included |
| `text` | string or null | the first `text_head_chars` (200) characters of its query text |

`POST /api/v1/admin/databases/<name>/runs/cancel` with `{"id": <n>}` stops that run of the
database, whatever its client: a waiting run stops when it starts, a running one at its next
check, and its changes roll back (its client gets an error answer). `cancelled: false` when the
database has no such run now (it ended, the id belongs to another database, or the database is
not loaded). A non-numeric `id` or another field is `400`. A client stopping its own run keeps
using its database's `POST /db/<name>/api/v1/cancel`.

### Users and grants

The users and grants of `access.toml` (format: [The Server Directory](server_directory.md)). A user:

| Field | Type | Meaning |
|---|---|---|
| `name` | string | its name (the database name rule; `anonymous` and `operator` are reserved) |
| `roles` | [string] | its roles; `admin` = every database (write) and the admin API |
| `admin` | bool | it has the `admin` role |
| `has_token` | bool | it can authenticate (`false` after a revoke) |
| `token_last4` | string or null | the last four characters of its token (to tell tokens apart: the server keeps only a SHA-256 of the token) |
| `grants` | [{`database`, `level`, `kind`, `target`}] | its own `user:<name>` grants (`kind`, `target` as for a grant below) |

A grant: `subject` (`user:<name>`, `anonymous` = everyone, also a request without
credentials, `role:<r>`, `group:<g>`), `database` (a database's real name, an alias, or `*` =
every database), `level` (`read` or `write`), and in every answer what `database` names now:
`kind` (`database`: a real database; `alias`: an alias, then `target` is the database it points
at now; `all`: `*`; `missing`: no database or alias of that name, e.g. one left by 0.2.0 on a deleted database's name; see [Grants left on a name](#grants-left-on-a-name)) and
`target` (`null` unless an alias). A principal reaches a database at the highest level of any of
its grants, capped by the database's mode (read-only or a base: `read`). A grant on an alias
reaches the alias's current database only through the alias's name; the real name stays hidden
without a grant of its own ([Grants on aliases](../guide/access.md#grants-on-aliases)).

- `POST users` makes the user with a new token (256 random bits as 64 hex digits). The token is
  in this answer only (`token`), never again: copy it. `admin: true` gives the `admin` role.
- `POST users/<name>/token` replaces the token (the old one stops working at once);
  `DELETE users/<name>/token` takes it away without a new one. Either change, and `DELETE
  users/<name>`, ends the user's browser sessions and MCP sessions at once
  (`mcp_sessions_ended`: how many MCP sessions ended). Removing a user removes its grants.
- `PUT users/<name>/admin {"admin": bool}` gives or takes the `admin` role and keeps the
  other roles; `PUT users/<name>/roles {"roles"}` sets them all.
- `POST grants`: `subject` may also be a bare user name (`bob` = `user:bob`); a user subject
  must name a user (`404`), `database` an existing database or alias (`404`). A second grant of the same
  subject and database replaces the level. `DELETE grants/<subject>/<database>` removes it
  (`revoked: false`: there was none); path segments may be percent-encoded (`user%3Abob`).
- The last admin (the `admin` role and a token) is never removed, demoted or left without a
  token: `409` with help (make another admin first; a lost token is replaced with `POST
  users/<name>/token`).
- Every change is recorded in the audit log with the actor (`user:<name>` or `operator`).

The console's `user` commands are these routes (offline the console edits `access.toml` itself,
as the operator); the web UI's Users tab uses them too.

### MCP

The runtime switches of the MCP endpoints (`mcp.toml`, [MCP](../guide/mcp.md#switches-at-runtime-the-mcp-tab-mcptoml))
and their usage statistics; the web UI's MCP tab and `graphersal-server mcp ...` use these
routes. A change takes effect at once (no restart) and may be based on the state's `revision`
(stale: `409` with the current one). The MCP state:

| Field | Meaning |
|---|---|
| `enabled` | the runtime switch (`mcp.toml` `enabled`; `init` writes `false`); `false`: `/mcp` and `/db/<name>/mcp` answer `503`, open sessions are kept |
| `expose_new` | whether a new database or alias is offered to MCP when its creator does not say (`mcp.toml` `expose_new`, default `false`) |
| `endpoint_built` | `server.toml [mcp] enabled`: `false` = the server built no MCP endpoint (restart with it on); offline what `server.toml` says |
| `serving` | `enabled` and `endpoint_built` |
| `online` | a running server answered (offline the console read `mcp.toml`; `usage` is `null`) |
| `endpoint`, `max_sessions` | `/mcp`; `server.toml [mcp] max_sessions` |
| `revision` | of the settings |
| `databases` | every database and alias, and every name with settings that names nothing now: `name`, `kind` (`database` \| `alias` \| `missing`), `target` (an alias's database), `exposed` and `read_only` (the name's own settings), `effective_exposed` (the name and its database exposed), `effective_read_only` (read-only for MCP by the name, its database, or the database's own mode: its read-only flag, a base), `read_only_reason` (`null`, or why it is read-only for MCP whatever its own setting: `base` (a base is always read-only), `flag` (the database's read-only flag), `database` (an alias whose database is read-only for MCP)), `sessions` (open MCP sessions working on it), `calls`, `errors` (tool calls since the start) |
| `usage` | since the server started, in memory: `started_at`, `sessions {open, by_user: [{user, sessions}], by_database: [{database, sessions}], without_database}`, `calls {total, errors, refused}` (`refused`: requests refused while MCP was off or the database hidden), `tools: [{tool, calls, errors}]`, `users: [{user, calls, errors}]`, `databases: [{database, calls, errors}]` (most calls first), `recent_errors: [{at, tool, user, database, message}]` (the last `recent_errors_max` = 50, newest first); `null` offline |

**New names** (create, clone, import, a restore into a new name, repair, a new alias): hidden
from MCP unless the request says `"mcp": true` (an upload import `mcp=true`) or `expose_new` is
on; `"mcp": false` hides it whatever `expose_new` says. The answer's `mcp_exposed` is the new
name's own setting. A restore over an existing database and an alias flip keep the name's
setting. `PUT /api/v1/admin/mcp {"expose_new": bool}` is audited as `MCP exposure of new databases
and aliases on|off`; with `enabled` in the same body both change, `expose_new` first.

`PUT /api/v1/admin/mcp/databases/<name>` takes a database's or alias's name (a name with settings
that names nothing now too, to reset it); a missing value is kept; neither given is `400`, an
unknown name `404`. The changes are audited (`MCP on|off`, `MCP for '<name>': exposed ...,
read-only ...`). Users are named without the `user:` prefix; `anonymous` for requests without
a token, `operator` for the console's token.

The MCP state also carries `default_profile` (whether a server default profile is set), and each
`databases` row `profile`: where the name's MCP profile comes from (`own`, `database`,
`default`, `builtin`; below).

### MCP profiles

What agents see on the MCP endpoints ([Profiles](../guide/mcp.md#profiles)), kept in
`mcp.toml` (the same `revision` as the switches). A profile is the JSON of graphersal's
`--mcp-config` file with the instructions inline.

| Method | Path | Body | Answer |
|---|---|---|---|
| GET | `mcp/builtin` (UI-internal: `/api/ui/admin/mcp/builtin`) | | `200` the built-in texts: `instructions`, `directory_instructions` (what `/mcp` puts before them), `tools` (`[{name, title, description, readDescription (null: not offered to a reader), writes, default}]`), `resources` (`[{name, title, description, uri}]`), `server_name`, `server_title`, `version`, `answer_limit_chars`, `min_answer_chars`, `max_instructions_chars` |
| GET | `mcp/profile` | | `200` the profile view of the server default (+ `ETag`) |
| PUT | `mcp/profile` | `{"profile": {...}}` | `200` the profile view + `"changed": true` |
| DELETE | `mcp/profile` | (`If-Match`) | `200` the profile view + `"changed": true` |
| GET, PUT, DELETE | `mcp/databases/<name>/profile` | as above | the profile view of a database or alias |
| POST | `mcp/preview` (UI-internal: `/api/ui/admin/mcp/preview`) | `{"profile"?: {...} \| null, "name"?, "endpoint"?: "database" \| "server", "level"?: "read" \| "write"}` | `200` what an agent sees |

The profile view:

| Field | Meaning |
|---|---|
| `name`, `kind` | the name (`null` for the server default); `default`, `database`, `alias` or `missing` (only settings left on it) |
| `target` | an alias's database |
| `profile` | the name's own profile, or `null` |
| `source`, `effective` | where the profile that applies comes from (`own`, `database`: an alias served its database's, `default`, `builtin`) and that profile (`null`: the built-in one) |
| `endpoint` | `/mcp` or `/db/<name>/mcp` |
| `read_only` | MCP serves the name read-only whatever the grant (a base, the read-only flag, MCP read-only) |
| `loaded`, `saved_queries` | whether the database is loaded; its saved queries `[{name, folder, description, writes}]` (else `null`) |
| `warnings` | writing tools the profile names that readers never get; `saved_query_tools` in the server default (no tools of their own on `/mcp`) |
| `revision` | of `mcp.toml` |

A profile graphersal-mcp refuses is `400` (code `1505`, `detail` `the MCP profile is not
valid: <its message, the key named>`, with help); an instructions `file` too (put the text in
`instructions.text`). An unknown name is `404`, a stale `If-Match` `412`. A change applies at the
next request of every endpoint and is audited (`MCP profile of '<name>' set|cleared`, `server
default MCP profile set|cleared`).

The preview saves nothing: graphersal-mcp's own `initialize`, `tools/list` and `resources/list`
for `profile` (absent: the name's effective profile; `null`: the built-in one) on the database's
context when it is loaded (else an empty graph: its saved queries are not listed), as a caller
at `level` (default `write`; a read-only database is read for everyone), or on `/mcp`
(`endpoint` `server`, the default without `name`). Answer: `instructions`, `serverInfo`, `tools`
(the `tools/list` entries), `resources`, `endpoint`, `name`, `level`, `read_only`, `loaded`,
`source`, `notes`, `warnings`, `directory_block`. With a `name`, `directory_block` is the text
"Instructions for this database" that `/mcp` gives a caller at `level` for that name after
`use_graph` ([On /mcp](../guide/mcp.md#on-mcp)), with the previewed profile in place of the
name's own (`endpoint` `database`) or of the server default (`endpoint` `server`: the name's own
profile, when it has one, stays); without a `name` it is `null`.

### Server

`GET /api/v1/admin/server` describes the running server itself (`graphersal-server status`):
version, the build's global allocator `allocator` (`system`, `mimalloc` or `jemalloc`) and C
library `libc` (`musl`, `glibc`, `macos`, `windows` or `other`; [Allocator
variants](../guide/docker.md#allocator-variants)), process id, the bound address and its URL, the server directory, the start time
`started_at` (RFC 3339 UTC) and the uptime `uptime_ms` (milliseconds), the number of databases with the names of the
loaded and loading ones, the number of aliases, the reader threads every loaded database gets
(`readers`: `server.toml [limits] readers` resolved, or `serve --readers`; `0`: none), the
query texts each thread keeps compiled per cache as the engine applies it now
(`query_cache_capacity`: `server.toml [limits] query_cache_capacity`, else the engine's default
`256`; `0`: the caches are off; a settings change applies at once), and the
memory summary `memory` (the web UI's
Databases tab shows it above the table; `status` prints it). A figure the server cannot know is
`null`, never `0`:

| Field | Meaning |
|---|---|
| `process_bytes` | the server process's resident memory (RSS): Linux `/proc/self/statm`, macOS `proc_pidinfo`, Windows `GetProcessMemoryInfo` (working set); `null` on other platforms |
| `live_bytes` | the engine's tracked live heap: `null` in this build, which installs no tracking allocator |
| `databases_bytes` | the loaded databases' graphs, each once: plain databases, the layers' own changes, and each base in the pool once (however many layers share it) |
| `models_bytes`, `models` | the embedding models loaded in the process, not part of `databases_bytes`: the engine loads a model blob once and shares that load between every database using it, so each is counted once; `models` names each by its identity with its `bytes` and `exact` (`true`: counted at the load, `false`: the engine's estimate); `0` and `[]` when no model is loaded (a model loads at the first query that embeds with it, or with the database when its schema needs it) |
| `machine_total_bytes`, `machine_available_bytes` | the machine's physical memory and what it can give without swapping: Linux `/proc/meminfo` (`MemTotal`, `MemAvailable`), macOS `hw.memsize` and the VM statistics (free + inactive + purgeable pages, an approximation), Windows `GlobalMemoryStatusEx`; inside a container these are the host's |
| `limit_bytes` | the engine's process memory ceiling in effect (`graphersal::exec::memory_room()`): a query, import or write that would take the process over it is refused; `null`: no ceiling |
| `limit_source` | where the ceiling comes from: `configured` (a number in `server.toml`), `cgroup` (a container's limit minus the headroom), `physical` (80 % of the machine's memory), `none` (`memory_limit = "none"`), `unknown` |
| `configured_limit` | `server.toml [limits] memory_limit` as written: a number of bytes, `"auto"`, `"none"`, or `null` when not set (the engine default, `auto`) |
| `headroom_bytes` | `[limits] memory_headroom` (what `auto` keeps free below a cgroup limit), `null` when not set (a tenth of the cgroup limit, at least 64 MiB) |
| `available_bytes` | the engine's room below the ceiling (the whole ceiling without a tracking allocator), `null` without one |
| `free_bytes`, `free_basis` | "free under the limit": `limit_bytes` minus the process's memory (`process_bytes`, else `databases_bytes` + `models_bytes`) with `free_basis: "limit"` when a ceiling is in effect, but never more than the machine's available memory (`machine_available_bytes`): when that is smaller, it is the answer with `free_basis: "machine-below-limit"`; without a ceiling the machine's available memory, `free_basis: "machine"` |

`databases.loaded` names every database that is served (also those in `maintenance`, which
`databases.maintenance` names again). `unclean_shutdown` is the last unclean shutdown
(`recovery.json`; `null` when there was none): `detected_at` (when this server found it),
`previous_pid`, `previous_started_at`, `run_file_left`, `databases_known` (`false`: the server
that crashed left no `server.open`, so the `auto_load` databases were checked), `done` (every
check ended) and `databases`, one check per database it had open:

| Field | Meaning |
|---|---|
| `name` | the database |
| `outcome` | `pending`, `checking` (its Store is opening), `verifying` (loaded and SERVED; its incremental verify runs in the background; `recovery` is already filled in), `ok`, `damaged` (served read-only in `maintenance`, or under the damage policy `continue` still writable with the problems), `failed` (it could not be loaded; its files were verified), `needs-model`, `missing` (deleted meanwhile), `cancelled` (the server stopped, or the database was unloaded, before its verify ended: the verify was cancelled, `message` says which; the database stays in `server.open` and is checked again at the next start; verify it by hand to check it now) |
| `state` | its state after the check |
| `recovery` | what the open of its Store did (the engine's open report): `clean_close` (`false` after a kill), `commits_replayed` (WAL commits replayed onto the snapshot), `snapshot_commit_seq`, `commit_seq` (the position after the replay: the last commit acknowledged before the kill, or a commit in flight), `torn_tail` (an interrupted last WAL write that was cut off, in words, or `null`), `intent_completed`, `tmp_removed`, `graph_file_repaired`, `marks_rebuilt`, `refused_cut`, `warnings`, `maintenance` (opened in maintenance mode); `null` for a base (no Store opened) or a database that did not load |
| `verify` | a verify result's facts (see Verify, repair and swap); this check's verify is incremental: `incremental` is `true` when it skipped files an earlier verify read (`files_skipped`) |
| `damage` | the damage report (a database in maintenance) |
| `message` | why it failed, or a note |
| `checked_at` | when it was checked |

`POST /api/v1/admin/shutdown` stops the server (`graphersal-server stop`): it answers `202
{"stopping": true, "pid"}` and the server then stops exactly as on Ctrl+C or SIGTERM (running
requests get 5 s, every database is unloaded, `server.run` removed, the lock released). Only
the operator (the token of `server.run`) or a user with the admin role may; the principal
`everyone` of a server with access control off gets `403` (stopping needs real credentials
even then; so do `POST users` and `POST users/<name>/token`, which would hand `everyone` such
credentials: [What access control off protects](../guide/security.md#what-access-control-off-protects)); a server embedded by a library caller without a stop hook answers `409`. The
request is audited (`server shutdown requested`).

### Server settings

`GET /api/v1/admin/config` answers every key of `server.toml` (the web UI's Settings tab "Server"
and "Server defaults", `graphersal-server config get`):

| Field | Meaning |
|---|---|
| `path`, `revision` | the file and the revision of its text (also the `ETag`) |
| `running` | `true` when a running server answered (offline, the console reads the file) |
| `restart_pending` | the keys whose change waits for a restart: the `now` and `restart` keys whose value in the file differs from what the running server applies (a hand edit shows here too) |
| `keys` | one row per key in file order: `key` (dotted: `listen`, `limits.upload_bytes`, `limits.query.timeout_ms`, ...), `section`, `value` (the file's; `null` = not set), `default`, `set` (the file names it), `kind` (`bool` \| `count` \| `text` \| `memory` \| `readers` \| `hosts`; `readers`: `"auto"` or a whole number), `choices` (a text key's values, else `null`), `applies` (`now` \| `load` \| `create` \| `restart`), `applies_text`, `running` (what the running server applies, for `now` and `restart` keys; `listen`: the address it listens on), `running_source` (`listen` only: `command line` when the server was started with `--listen` on another address than the file's, `picked port` when the file's port 0 became a real port, else `null`; not a restart pending), `pending`, `help` |
| `query_limit_keys` | the keys of `[limits.query]` |
| `mcp_expose_new` | `mcp.toml`'s `expose_new` (the MCP default of new names; changed with `PUT mcp {"expose_new"}`), `null` when `mcp.toml` cannot be read |

`PUT /api/v1/admin/config {"set": {key: value | null}}` sets each key (JSON of its
kind: `true`/`false`, a whole number, a text, `memory_limit` a number or `"auto"`/`"none"`,
`allowed_hosts` a list of names) or resets it to its default with `null`, in ONE atomic write
based on the revision (else `If-Match`; stale: `409`, nothing changed). The new file is checked
by the parser the server starts with (`400` with its words naming the key; also an unknown key
or an empty `set`). The file keeps its comments (only the changed lines are rewritten; when its
layout does not allow that it is rewritten from its keys: `"rewritten": true`). Each changed
key is audited (`server.toml: KEY = VALUE`). The answer is the settings plus `changed` (the
keys whose value changed), `applied` (the keys the running server applied at once: the upload
limit, the memory ceiling and headroom, the session lifetimes, the public scheme) and
`rewritten`. When each key applies: [Configuration Reference](configuration.md).

### Verify, repair and swap

Round 3: what to do with a damaged Store ([Troubleshooting](../troubleshooting.md#a-server-was-killed-by-force)). All three are synchronous (the console waits up to 10
minutes for an answer).

`POST /api/v1/admin/databases/<name>/verify` scrubs the database's Store with a FULL verify
(the engine's `Store::verify_with` with the default options: every file read whole, every
checksum of `GRAPH`, every snapshot fully decoded, every WAL record, commit continuity,
lineage, models and blobs); an open database's verify records what it read, so the next
incremental verify (the check after an unclean shutdown) can skip it. A loaded plain or layer database: its open Store
(found damage under the damage policy `maintenance` freezes it: the state becomes
`maintenance`); anything else (unloaded, failed, needs-model, a base, the console on a stopped
server): its files without opening it (a layer's without its base). A verify result:
`database`, `state` (afterwards), `ok` (no problem at all), `verdict`, `how` (`open store` \|
`files`), `problems` (`[{"path", "offset", "reason", "kind", ...}]`, paths relative to the
Store), `models_missing`, `notes`, `snapshots_checked`, `segments_checked`, `records_checked`,
`first_commit`, `last_commit`, `models_checked`, `blobs_checked`, `incremental` (`false` for
this full verify; `true` in a check after an unclean shutdown that skipped files),
`files_checked` (the snapshot, WAL, attic and blob files read whole), `files_skipped` (the
unchanged files an incremental verify did not read again; `0` here), `damage` (in maintenance)
and, when it is not ok, `help`. Audited (`database 'x' checked: ok|needs-model|damaged (...)`).
`POST /api/v1/admin/verify` verifies every database (`"ok"`: all of them are; a verify that failed
is `{"database", "ok": false, "error"}`). The web UI's Verify all calls the per-database route
for one database after the other instead (its button shows `x/y`, Cancel stops before the next
one).

**Missing embedding models.** A missing blob that belongs to an embedding model is reported as
that model: `kind` `model`, `model` (the repository, `owner/name`), `blob` (its SHA-256),
`shared` (`true` when the server's shared `models/` hold the model, so it only has to be added to
the database again) and `remedy` (download or import the model: Models tab or `graphersal-server
models add SOURCE`; `models add NAME` when `models/` holds it). The server finds the model by the
blob's hash in the loaded database's catalog or in `models/`, else by elimination among the
models the verify reports missing (several missing blobs and as many missing models: each names
the `candidates`). Any other problem, also a missing blob that is no model, has `kind` `damage`.
The `verdict`:

| `verdict` | Meaning | `help` |
|---|---|---|
| `ok` | no problem | none |
| `needs-model` | the only problems are missing model blobs: the graph data is intact, this is not damage | add the model(s) |
| `damaged` | damage (also in maintenance) | repair into a new database, or restore a backup |

A plain, not loaded database whose verdict is `needs-model` gets the state `needs-model` (its
`database.toml` `needs_model` marker is set, as an import does), so adding the model on the
Models tab or with `models add` gives it the blob back and makes it `unloaded`; a `needs-model`
database that verifies `ok` is `unloaded` again. A loaded database, a layer and a base keep their
state.

**The last verify.** Every verify (this route, Verify all, `db verify`, the check after an
unclean shutdown; also a verify that failed, verdict `failed`) is kept as the database's last
verify in `databases/<name>/verify.json`: the listing rows' `last_verify` and the database
settings' `recovery.lastVerify` (with its first 100 problems) show it, also after a restart. A
new database has none (never verified); a swap's directory brings its own.

`POST /api/v1/admin/databases/<name>/repair` builds a repaired copy of the plain database `<name>`
as a NEW database: the engine's repair (`Store::repair_to` of the open Store, else
`Store::repair_dir`) into a build in `tmp/`, never in place (the damaged database is not
written); damaged snapshot chunks are rebuilt from donors (an older snapshot plus the WAL),
damaged WAL records a later snapshot covers are skipped, otherwise the replay goes on after the
gap and elements whose state differs are reported as diverged; the copy is verified before it is
registered. The body names the new database (`{"name"}`; default `<name>-repaired`, then
`-repaired-2`, ...); it gets the damaged one's description and read-only flag, auto-load off.
The answer is the new entry plus `repaired_from`, `repair` (`commit_seq`, `lossless` (no data of
the readable state lost, nothing diverged), `damage` (the scan's report in words),
`damage_items`, `repaired` (what was rebuilt, one line per range), `lost_commits`
(`[{"first", "last" | null}]`), `lost_ranges`, `lost_elements`, `diverged` (at most 100
`{"element", "commit_seq", "reason"}`), `diverged_count`, `marks_not_carried`, `models_not_carried`,
`blobs_not_carried`, `not_carried` (what a repair never carries: the history before its position,
the marks, the store id, so its backups start anew)) and `next` (`swap`: the request below;
`keep`: keeping both needs nothing; `restore`: the backups instead). `409` for a layer or base
database (help: restore a backup), the new-name refusals of a create otherwise. Audited
(`database 'x' repaired into 'y' (lossless|DATA LOST ...)`).

`POST /api/v1/admin/databases/<name>/swap {"with", "confirm": true}` lets the database `with` take
the name `<name>`: both are unloaded first, `databases/<name>/` moves to
`trash/<name>-<UTC time>/`, `databases/<with>/` is renamed to `databases/<name>/` and gets the
old `database.toml` back (description, flags, limits); `<name>`'s grants, aliases and MCP
settings stay with the name, `with`'s name goes away with its grants and MCP settings. `<name>`
is loaded again when it was loaded (`reloaded`). Without `"confirm": true` it is `400`; `409`
for a layer, base or failed database, while an alias names `with`, or while one of them cannot
be unloaded. Audited (`database 'y' took the name 'x'; the old 'x' moved to ...`).

`GET /api/v1/admin/recovery` answers `{"unclean_shutdown"}`: the last unclean shutdown (see Server;
offline, from `recovery.json`).

### Help on refusals

Besides the cases above, a taken name (create, clone, restore, import, alias, alias rename) answers help naming the
listing; `PUT .../read-only {"read_only": false}` on a base names the layer to create instead;
deleting a base that layers name names each layer's `DELETE`; a refused promotion names the
unload, the materialized export or the model to add (see Promote); unloading a base that loaded
layers use names each layer's `unload`.

## Console

```
graphersal-server db list | create NAME [...] | delete NAME | clone SOURCE NAME --dir DIR [--json]
graphersal-server db load NAME [--no-wait] | unload NAME | promote NAME | reset-layer NAME --yes --dir DIR [--json]
graphersal-server db read-only NAME on|off | auto-load NAME on|off --dir DIR [--json]
graphersal-server db info NAME | set NAME description TEXT --dir DIR [--json]
graphersal-server db set NAME limit KEY VALUE | set NAME limit KEY --clear --dir DIR [--json]
graphersal-server db alias set ALIAS DATABASE | alias remove ALIAS | alias rename OLD NEW --dir DIR [--json]
graphersal-server db backup NAME | backups NAME | restore NAME BACKUP [--name NEW] --dir DIR [--json]
graphersal-server db verify NAME | verify --all | repair NAME [--name NEW] | swap NAME WITH --yes --dir DIR [--json]
graphersal-server db export NAME --out FILE [--no-models] [--materialize] --dir DIR [--json]
graphersal-server import DIR SOURCE --name NAME [--base BASE] [--format F] [--description TEXT] [--role normal|base] [--rebase-jobs] [--json]
graphersal-server import DIR --inbox FILE --name NAME [--base BASE] [--format F] [--description TEXT] [--role normal|base] [--rebase-jobs] [--json]
graphersal-server import DIR --list [--json]
graphersal-server models list | add SOURCE [--repo R] [--license L] | remove REPO --dir DIR [--json]
graphersal-server models default NAME MODEL | default NAME --none --dir DIR [--json]
graphersal-server user list | add NAME [--admin] | token NAME [--revoke] | remove NAME --dir DIR [--json]
graphersal-server user admin NAME on|off | grant SUBJECT DATABASE read|write | revoke SUBJECT DATABASE --dir DIR [--json]
graphersal-server mcp status | on | off | db NAME on|off | db NAME read-only on|off --dir DIR [--json]
graphersal-server mcp profile show [NAME] | profile set FILE [NAME] | profile clear [NAME] | profile preview [NAME] [--read] --dir DIR [--json]
graphersal-server backup --dir DIR [--out FILE] [--with-databases] [--json]
graphersal-server restore FILE --dir NEWDIR [--force-version] [--json]
```

With a server running on `DIR` (its `server.lock` is held) the console sends these requests to
the address in `DIR/server.run` and notes so on stderr; otherwise it takes the lock itself and
answers them on the directory (then `load`/`unload` are refused: nothing would serve the
database). `--json` prints the answer above; errors go to stderr with `help:`; exit code `1`.

`db info NAME` is `GET /api/ui/admin/databases/NAME/settings` (sections: the database, its state and sizes,
the query limits table with the database's own values, the server's defaults, what the next load
uses and, while it is loaded, what it runs under now; MCP, grants, backups and the Store's
creation parameters). `db set NAME description TEXT` and `db set NAME limit KEY VALUE|--clear`
are `PUT databases/NAME/settings` (`{"description"}`, `{"limits": {KEY: VALUE|null}}`); VALUE is
checked before anything is sent (a whole number, `_` allowed between digits; else a usage error,
exit code `2`); a loaded database's text names the unload and load that apply a limit now.
Offline both work on the directory (`database.toml` written atomically under the server lock).

`db verify NAME` is `POST databases/NAME/verify`, `db verify --all` `POST verify` (a table of
every database, then the damaged ones in full; a database lacking only a model blob says `needs
model`, names the model and prints the `models add` command that fixes it, not a repair); exit
code `1` when damage or a missing model is found. `db repair
NAME [--name NEW]` is `POST databases/NAME/repair` (the text lists what was rebuilt, lost,
diverged and never carried, and the next commands); `db swap NAME WITH --yes` is `POST
databases/NAME/swap {"with": WITH, "confirm": true}` (without `--yes` a usage error, exit code
`2`). Offline all three work on the directory (verify reads the files, repair and swap write
under the server lock).

`backup` writes the server backup to `FILE` (default `./<dir name>-server-backup-<UTC
time>.zip`; through `FILE.part`, mode `0600`, renamed when complete): offline the admin core
writes it under the server lock, through a running server the console downloads `GET
server-backup` (also with `--token`). Its `--json` answer is `{"file", "bytes",
"with_databases", "databases", "skipped": [{"name", "reason"}...]}`. `restore` never goes
through a server: it builds a new directory ([Back up the whole server](../guide/backups.md#back-up-the-whole-server)); its `--json`
answer is `{"dir", "source_dir", "server_version", "created_at", "with_databases", "files",
"databases", "skipped": [{"name", "reason"}...], "model_blobs", "notes"}`.

`db export` writes `FILE` (through `FILE.part`, renamed when complete): offline the admin core
writes it, through a server the console streams the download. Its `--json` answer is
`{"database", "file", "bytes", "snapshot": "full" | "layer", "models": "included" | "excluded"}`.

`import` takes the server directory first (as the design's command line does). Offline the
admin core imports `SOURCE` itself; through a running server the console sends the path form
with `SOURCE` made absolute (the server reads it; no upload). Its answer is the import answer
above; the text names the format, the kind and the state, lists the notes and, under `jobs:`,
each stored job writing outside the backup root with whether it runs; `--rebase-jobs` sends
`"rebase_jobs": true` (when a job will not run, the text prints the `db delete` and `import
... --rebase-jobs` commands that keep it). `models default NAME MODEL|--none` is `PUT
databases/NAME/default-model` (`{"model": MODEL|null}`); `models attach NAME REPO [--default]`
is `POST databases/NAME/models` (`{"repo": REPO, "default": bool}`); `db create ... --model REPO
--default-model REPO` adds `models`/`default_model` to the create body.
`import DIR --inbox FILE` sends the inbox form (`{"inbox": FILE}`), `import DIR --list` is
`GET /api/v1/admin/imports` (a table of name, size, kind, modified).

`models add SOURCE` (a model directory, a `.tar` or `.tar.gz` of one or a `.gsnap`) sends the path form
with `SOURCE` made absolute when it exists, else
`SOURCE` as a repository (`{"repo"}`). `models list` prints one line per model blob (repository,
bytes, short hash, the databases using it, a link warning) and the `needs-model` databases
whose model is missing.
