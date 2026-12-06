# Compatibility Policy

What a graphersal-server release promises to the clients, scripts and server directories built
on the previous one, surface by surface: the HTTP API, each database's API, the server
directory, the configuration files, the console and the MCP endpoints. Nothing is promised
beyond what this page says; where a surface has no deprecation mechanism, the page says what
applies instead. The project is young and changes quickly: the rules below say how it changes,
not that it changes slowly.

## The general rule

- **Version numbers.** graphersal-server has its own version number and follows
  [Semantic Versioning](https://semver.org). Before 1.0, a **minor release** (0.4 to 0.5) may
  break a surface; a **patch release** (0.4.0 to 0.4.1) does not, except for the surfaces
  marked internal or EXPERIMENTAL below. Every break is listed in the minor release's notes
  with what to do ([Release Notes](release_notes/index.md) are the record; there is no
  separate changelog).
- **Additive changes are free**: a new endpoint, answer field, optional request field, command,
  option or configuration key can come in any release, a patch release included. A client must
  therefore ignore what it does not know (an unknown field of an answer).
- **Changes go deprecate-then-remove** where the surface has a deprecation mechanism (today the
  public HTTP API): the element is first marked deprecated, with its replacement, and keeps
  working.
- **The deprecation window is at least two minor releases**: an element deprecated in 0.N is
  still present in 0.N+1 and may be removed from 0.N+2 on. It may stay longer; it is never
  removed in a patch release.
- **No guarantee** for what is internal or EXPERIMENTAL: the HTTP routes only the server's own
  web UI uses (`/api/ui/...`), the web UI itself, the Rust library API of the
  `graphersal-server` crate (EXPERIMENTAL in its docs: the crate is published for its binary),
  and the MCP tool set (below). They may change in any release, a patch release included.

## Surface by surface

### The server's HTTP API

The server's own HTTP API (the probes, `GET /api/info`, `GET /api/v1/databases` and the admin
API) is versioned in its path:

- **Public**, under `/api/v1/...`, described by `GET /openapi.json`
  (`crates/graphersal-server/openapi/server.json`; not EXPERIMENTAL). Additions come in any
  release; a removal or another breaking change goes deprecate-then-remove with the window
  above. An incompatible redesign would come as a new path version (`/api/v2/`) beside `v1`.
  `GET /api/info` stays unversioned (it is also at `/api/v1/info`): it is the discovery
  endpoint and is not deprecated.
- **Internal**, under `/api/ui/...`, described by `GET /openapi-ui.json` (every operation
  `x-internal: true`): the browser login and logout, the settings screen's view and the MCP
  profile editor's helpers. No guarantee: they may change in any release. A program logs in
  with a Bearer token and never needs them. An internal route may become public later (an
  addition); a public one never becomes internal without the deprecation window.
- **Deprecation**: a deprecated operation is marked in its OpenAPI file (`deprecated: true`,
  `x-deprecated-since`, `x-replacement`), and every answer of it carries the headers
  `Deprecation` (RFC 9745: the release date of the version in `x-deprecated-since`) and `Link`
  with the successor (`rel="successor-version"`) and the description that lists the
  deprecation (`rel="deprecation"`). The unversioned paths of 0.3 (`/api/admin/...`,
  `/api/databases`, `/api/login`, `/api/logout`) were deprecated in 0.4.0 and removed in 0.5.0
  (they answer `404`, code `0009`, naming the versioned path). The details: [Paths and
  versions](reference/admin_api.md#paths-and-versions).
- Clients must ignore unknown fields of an answer.

A compatibility check compares the public description with the snapshot of the last release
on every test run and lists breaks, retirements and new deprecations for the release review
([At a release](#at-a-release)). The check of the static client description `client.json`
([HTTP Clients and OpenAPI](guide/http_clients.md#clientjson-for-generated-clients)) is stricter:
it **fails** `cargo test` on any break against the snapshot `openapi-released/client.json` (an
operation, response field, request field or enum value removed or changed, a new required
parameter or field, a changed type; an error code removed or with a changed status, retryable
flag or title). A deliberate break is listed with its reason in
`crates/graphersal-server/openapi/client-allowed-breaks.json` (exact text of the report line),
which is emptied at each release; until a release has shipped `client.json` (0.5.0 is the first),
the snapshot is the first generated file and the baseline.

### Each database's API (`/db/<name>/...`)

Each database's HTTP API below `/db/<name>/` (queries, schema, saved queries, the Store, ...)
is served by Graphersal's `graphersal-serve`; the server only routes to it and adds its access
layer ([HTTP Clients and OpenAPI](guide/http_clients.md)). Its compatibility is the engine's:
the [Graphersal Compatibility Policy](https://graphersal.dev/compatibility.html) (HTTP API
section) describes it.

Each graphersal-server release is built on ONE exact Graphersal version, named at the top of
its release notes, so a database's API is that version's. This release is built on
Graphersal 0.11.0, whose database API is versioned in its path like the server's own:

- the public endpoints live under `/db/<name>/api/v1/...` and are described by two files,
  `/db/<name>/openapi.json` (data access: queries, `POST /db/<name>/api/v1/gql`, reads, the
  change feed) and `/db/<name>/openapi-admin.json` (database management: schema writes,
  catalog, jobs, the Store), both public and covered by the engine's policy;
- the endpoints only the playground uses live under `/db/<name>/api/ui/...`, described by
  `/db/<name>/openapi-ui.json`: not a public API, no guarantee;
- the unversioned paths `/db/<name>/api/...` of Graphersal 0.10 are deprecated aliases
  (deprecated since Graphersal 0.11.0, with the engine's `Deprecation` and `Link` headers, the
  links under the mount), kept for at least two minor releases of the engine.

The server answers the three description files itself, with its access layer patched in
(servers, security, the `401`/`404`/`409` of the access layer, `x-graphersal-access`), at every
path the engine answers them at. The compatibility check of this repository covers only the
server's own `openapi/server.json`; the database files are the engine's and are checked by the
engine's release process.

**Moving the pin.** A change of the pinned version is listed in the release notes with what it
changes for clients. A server patch release may move the pin only to a patch release of the
same Graphersal minor line (0.11.0 to 0.11.1); a move to a new Graphersal minor version (0.11
to 0.12) comes only in a server minor release. (Before 0.4.0, patch releases also moved the pin
across engine minor versions: 0.3.2 and 0.3.3 did.)

### Server directory format

The server directory has one format version for the server's own files
([Format version](reference/server_directory.md#format-version)):

- a release opens the directories of the releases before it, as far back as its oldest
  supported format (today every format there is): an older directory is upgraded
  automatically by the first `serve` or console command, after a copy of every file it changes
  into `upgrades/`, so the upgrade can be undone by hand;
- a directory of a newer format is refused by every command, never treated as damage, and
  nothing in it is changed;
- a server backup of an older format restores through the same migrations;
- the format changes only in a minor release, never in a patch release, and the change is
  named in that release's notes. The Stores below `databases/<name>/store/`
  have the engine's own format versions, checked and upgraded by the engine.

### Configuration files

`server.toml`, `access.toml`, `mcp.toml`, `aliases.toml` and each `database.toml` belong to the
server directory format above. An unknown key is an error in every one of them (a typo stops
the server instead of being ignored: [Configuration
Reference](reference/configuration.md)), so a key is never renamed or dropped silently: a
change of a key's name or meaning is a format change, and the directory upgrade above rewrites
the files by an automatic migration; the release notes name it. New keys with a default come
in any release; a file that sets one is refused by an older release (an unknown key). There
is no deprecated-key mechanism (an old key is not read beside a new one).

### Console

The commands, options, output and exit codes of `graphersal-server` are documented in the
[Command Cheat Sheet](cheat_sheet.md) and [Console Commands](reference/console.md) (exit
codes: `0` ok, `1` failed, `2` an invalid invocation, `3` `status` of a stopped server, `141`
stdout closed early). They follow the general rule: a minor release may change them and lists
the change in its notes; a patch release only adds. There is no deprecated-alias mechanism for
commands or options. A script reads `--json` output, not the text meant for people; the JSON
follows the admin API's answers (new fields may appear).

### MCP endpoints

`/mcp` (every database the caller may see) and `/db/<name>/mcp` (one database) keep their
paths ([MCP](guide/mcp.md)). The client and the endpoint agree on the MCP protocol revision in
`initialize`, and a client learns the tools, their arguments and their descriptions from
`tools/list` in every session. The tools (also `list_graphs` and `use_graph` on `/mcp`) come
from Graphersal's `graphersal-mcp` of the pinned version: the tool set is internal, a tool or
argument may change in any release (a patch release that moves the pin to a Graphersal patch
release included), and the
release notes name the change. There is no deprecation
mechanism for a tool; an agent that reads `tools/list` adapts by itself. The MCP profile files
(`mcp profile set FILE`) are Graphersal's `--mcp-config` format and follow the pinned version.

### The Graphersal pin

The four Graphersal crates (`graphersal`, `graphersal-serve`, `graphersal-session`,
`graphersal-mcp`) are pinned to one exact version per release (`=0.11.1` today); the release
notes name it. A patch release moves the pin only within the same Graphersal minor line
([Each database's API](#each-databases-api-dbname)). Every build of a release, from the release archives or from crates.io, uses
exactly that version.

## At a release

The maintainer's steps for the HTTP API, before a release is tagged:

1. Run the compatibility check and review its report:

   ```bash
   cargo test openapi_compat
   ```

   It compares `crates/graphersal-server/openapi/server.json` with the snapshot of the last
   release in `crates/graphersal-server/openapi-released/server.json` and writes
   `target/openapi-compat-report.md` (also printed on stderr). It never fails; it warns. Its
   sections: breaking changes of non-deprecated elements (a removed path, method, 2xx answer,
   answer field, request field or enum value; a new required parameter or field; a changed
   type; an operation moved to the internal file), removals of deprecated elements (normal
   retirement), newly deprecated elements, and warnings for a deprecation without
   `x-deprecated-since` or `x-replacement`. Additions and the internal file are not reported.
2. Every remaining break goes into the release notes, and the release is a minor one. Every
   deprecation has `x-deprecated-since` and `x-replacement`, and a removed deprecated element
   is at least two minor releases old.
3. The snapshot is refreshed for the release (review its diff like code):

   ```bash
   GRAPHERSAL_SERVER_UPDATE_OPENAPI_SNAPSHOT=1 cargo test openapi_compat
   ```

   It copies `openapi/server.json` and `openapi/client.json` into `openapi-released/` with
   `info.version` set to the crate's version.
4. `client.json` is regenerated and its snapshot refreshed together with the other one (the
   command in step 3 copies `openapi/client.json` too). Before: `cargo test client_json` passes
   (the file is current: `GRAPHERSAL_SERVER_UPDATE_CLIENT_SPEC=1 cargo test
   client_json_is_generated_and_current` rewrites it; no break against the old snapshot: every
   allowed break in `client-allowed-breaks.json` is in the release notes, then empty that file).
5. **The engine's minor moves only in a server minor release.** A server patch release never
   changes the minor of the pinned Graphersal version: a test
   (`the_engine_minor_moves_only_in_a_server_minor`) compares this crate's `major.minor` with
   the snapshot's `info.version` and the engine's `major.minor` with the snapshot's
   `x-graphersal-engine-version`, and fails a patch release that moved the engine's minor.
