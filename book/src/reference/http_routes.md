# HTTP Routes

Every path the server answers, by its first segments. Programs: see [HTTP Clients and
OpenAPI](../guide/http_clients.md); every admin route is in the [Admin API](admin_api.md).


| Path | What |
|---|---|
| `GET /healthz`, `GET /readyz` | liveness `200`; readiness `200` or `503` while starting or stopping; answered at once, also on a connection over the cap. A server waiting for its initialization in the browser answers both `200` with `"initialized": false` |
| `GET /api/info` (also `GET /api/v1/info`) | the version-neutral discovery endpoint (not deprecated): the server's identity (`server: "graphersal-server"`, `api: "graphersal-database/1"`, `dev: false`), its UI profile `ui_profile` and the request's `principal`; for a logged-in principal also `upload_bytes`, the MCP endpoint and the version (anonymous gets only what the login page needs, plus `login: "/"`); everyone gets `openapi`, `openapi_files` (`{server, ui}`), `database_openapi` and `database_openapi_files` (`{data, admin, ui}`: the path templates of a database's three), the paths of the API descriptions, and `api_paths` (`{"v1": "/api/v1", "ui": "/api/ui"}`) |
| `GET /` | the server's web UI (the playground showing the `server` UI profile: the login page, "My databases" or the admin tabs, by who asks) |
| `GET /api/ui/init`, `POST /api/ui/init` | the initialization in the browser (`serve --init-in-browser`, UI-internal): its state, and the one `POST` that initializes the server and answers the first admin's token once; later `409` ([Admin API](admin_api.md#initialization-in-the-browser)) |
| `POST /api/ui/login`, `POST /api/ui/logout` | the browser login with a user token (a `gs_session` cookie) and its logout (UI-internal: programs send a Bearer token instead); the login body is at most 4 KiB (`413`) and must arrive within 10 s |
| `GET /api/v1/databases` | the databases and aliases the caller may reach, with its level, the playground path and the OpenAPI path of each ("My databases") |
| `GET /openapi.json` (also `/api/v1/openapi.json`), `GET /openapi-ui.json` (also `/api/ui/openapi.json`), `GET /db/<name>/openapi.json` (also `/db/<name>/api/v1/openapi.json`), `GET /db/<name>/openapi-admin.json` (also `/db/<name>/api/v1/openapi-admin.json`), `GET /db/<name>/openapi-ui.json` (also `/db/<name>/api/ui/openapi.json`) | the OpenAPI 3.1 descriptions to generate HTTP clients from: the server's public routes and the web UI's internal ones (both public), and a database's HTTP API in the engine's three files, data access, management and the playground's (behind its grant, also while not loaded; Bearer token or session cookie as security schemes): [HTTP Clients and OpenAPI](../guide/http_clients.md) |
| `GET /server-ui/<file>` | the `server` UI profile's files (its modules and style sheet) |
| `/db/<name>/...` | the playground and its HTTP API (`POST /db/<name>/api/v1/gql {"query", "params"?}`, `POST /db/<name>/api/v1/gremlin`, ...; the playground's own endpoints under `/db/<name>/api/ui/`, e.g. `POST /db/<name>/api/ui/execute {"script"}`; the former unversioned `/db/<name>/api/...` paths answer the engine's `404`, code `0009`) on the database or alias `<name>`, resolved per request, at the caller's level ([Users, Tokens and Grants](../guide/access.md#401-404-and-303): without a grant `401` for anonymous, `303` to the login page for its pages, `404` for a user); `409` with help when it is not loaded (never loaded implicitly), `404` when unknown |
| `/api/v1/admin/...` | the admin API: [Admin API](admin_api.md) (also `GET /api/v1/admin/server`, the server itself, and `POST /api/v1/admin/shutdown`, which `stop` uses); also the run administration (`GET /api/v1/admin/runs`, `GET /api/v1/admin/databases/<name>/runs`, `POST /api/v1/admin/databases/<name>/runs/cancel {"id"}`: every client's queued and running queries, stop one); three admin routes only the web UI uses are below `/api/ui/admin/` (`GET .../databases/<name>/settings`, `GET .../mcp/builtin`, `POST .../mcp/preview`) |
| `/api/...` (unversioned) | `GET /api/info` only, the version-neutral discovery endpoint. The unversioned paths of 0.3 and before (`/api/admin/...`, `/api/databases`, `/api/login`, `/api/logout`) were removed in 0.5.0 ([Paths and versions](admin_api.md#paths-and-versions)); a route asked under a wrong prefix (a public one under `/api/ui/` or unversioned, a UI one under `/api/v1/` or unversioned) is `404` (code `0009`, `details.served_at`) naming its path; any other `/api/...` path `404` |
| `/mcp`, `/db/<name>/mcp` | the MCP endpoints: [MCP](../guide/mcp.md); `/mcp` answers anonymous `401` unless anonymous holds a grant; an anonymous body is at most 1 MiB |


`serve` speaks HTTP/1.1 and h2c (HTTP/2 over plain TCP with prior knowledge, e.g. `curl
--http2-prior-knowledge`) on the same port. No timeout covers a whole authenticated request: an
upload streams as long as it keeps sending (each read of a body waits at most 120 s for the next
piece). A request that may run without credentials (the login; with access control on, one
naming no `Authorization` and no session cookie) has 10 s for its whole body ([Security
Model](../guide/security.md#limits-for-clients-without-credentials)). Every answer carries
`Cache-Control: no-store`, `X-Frame-Options: DENY` and a `Content-Security-Policy` refusing
framing. The
connection limits are `server.toml`'s `[limits]` ([Configuration
Reference](configuration.md#servertoml)).

Every `GET /api/info`, the root's and each database's, carries `"api": "graphersal-database/1"`
(graphersal-serve's `API`), the host-neutral marker of a Graphersal host: the playground takes an
answer as its engine's by this marker alone. The root's `server: "graphersal-server"` names the
host (a database's answers `server: {"name": "graphersal-server", "version": <this server's
version>}`; the Graphersal CLI's dev server names itself `graphersal-dev`), and `dev: false`
keeps the playground's DEV badge off. The root answer adds `ui_profile`, the profile the page at
`/` shows. A database's `/api/info` adds `database` (its real name) and `home: "/"` (the link
back to the server's UI).
