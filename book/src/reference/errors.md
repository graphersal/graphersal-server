# Error Codes

Every error the server itself answers is a problem document of
[RFC 9457](https://www.rfc-editor.org/rfc/rfc9457) with the media type
`application/problem+json`:

```json
{
  "type": "https://server.graphersal.dev/docs/reference/errors.html#7501",
  "title": "Database not found",
  "status": 404,
  "detail": "no database or alias 'acme' on this server",
  "code": 7501,
  "retryable": false,
  "help": "GET /api/v1/admin/databases lists the databases and aliases",
  "details": {"name": "acme"}
}
```

| Member | Meaning |
|---|---|
| `type` | This page with the code as its anchor. |
| `title` | Stable per code: it changes only in a minor release, with a note in the release notes. |
| `status` | The HTTP status. Every answer of a code has the same status. |
| `detail` | What happened this time, in one sentence. Do not parse it. |
| `code` | The number. Branch on it, not on the text. |
| `retryable` | Whether the same request can succeed later without a change. A retryable `503` also sends `Retry-After: 1`. |
| `help` | What to do, when the server knows. Free text that improves between releases. |
| `details` | Data of the code, listed in its row below (`revision`, `state`, `login`, `name`, `parameter`, `field`, `served_at`, `errors`). |

`instance` is not sent: the server answers these errors before a run exists. A `401` names the
login page in `details.login` only (0.5.0 removed the top-level `login` member).

The server's problem documents are the engine's: the same members, the same media type, the
same code table for shared numbers (graphersal-serve's `Problem` and `ProblemCode`). Answers of
a database's own API below `/db/<name>/` come from the Graphersal engine: they use the engine's
codes and `type` URIs on the engine's error page (for example a write under a read grant is
`403` with code `2010` `read_only_request`, a read-only database `409` with `7003`). Every code
of both tables, with its status, title and whether a retry helps, is listed in
`info.x-graphersal-error-codes` of [`client.json`](../guide/http_clients.md#clientjson-for-generated-clients). The probes `/healthz` and `/readyz` answer
`{"status"}`, never a problem document.

**Numbers.** Codes are grouped by range. The `x000` code of a group is its generic code
(`0001` for the general group). Codes below `x500` are shared with the Graphersal engine and
mean the same in both; the server's own codes lie in `x500`-`x999` and `9500`-`9999`. New codes
may be added in any release; a code never changes its meaning or its status.


## General and protocol (0001-0999)

| Code | Name | Status | Title | Retry | When |
|---|---|---|---|---|---|
| <a id="0001"></a>`0001` | `internal_error` | 500 | Internal error | no | An unexpected failure; also a status the table has no code for. |
| <a id="0002"></a>`0002` | `malformed_json` | 400 | Malformed JSON body | no | The body is not valid JSON (or not UTF-8). |
| <a id="0003"></a>`0003` | `unsupported_media_type` | 415 | Unsupported media type | no | The body's media type is not accepted (`Content-Type: application/json` expected). |
| <a id="0004"></a>`0004` | `unknown_field` | 400 | Unknown field | no | The body holds a key the endpoint does not know (`details.field`). |
| <a id="0005"></a>`0005` | `invalid_request_body` | 400 | Invalid request body | no | The body lacks a field, has one of the wrong type, or is not an object. |
| <a id="0006"></a>`0006` | `body_too_large` | 413 | Request body too large | no | The body is larger than the endpoint accepts (the JSON limit, the login's 4 KiB, the upload limit). |
| <a id="0007"></a>`0007` | `unknown_endpoint` | 404 | Unknown endpoint | no | No endpoint at this path (also the admin API for a caller without the admin role). |
| <a id="0008"></a>`0008` | `method_not_allowed` | 405 | Method not allowed | no | The endpoint does not answer this method. |
| <a id="0009"></a>`0009` | `endpoint_moved` | 404 | Endpoint served at another path | no | The endpoint is served under another prefix (`/api/v1/` or `/api/ui/`). |
| <a id="0010"></a>`0010` | `feature_off` | 404 | Feature switched off | no | The feature behind the endpoint is switched off (`server.toml [mcp] enabled = false`). |
| <a id="0011"></a>`0011` | `invalid_query_parameter` | 400 | Invalid query parameter | no | A URL query parameter is unknown, repeated or invalid (`details.parameter`). |
| <a id="0012"></a>`0012` | `not_found` | 404 | Not found | no | Nothing at this path (a file of the web UI). |

## Validation (1000-1999)

| Code | Name | Status | Title | Retry | When |
|---|---|---|---|---|---|
| <a id="1000"></a>`1000` | `invalid_request` | 400 | Invalid request | no | A request that cannot be served as asked (the generic validation code). |
| <a id="1040"></a>`1040` | `invalid_definition` | 400 | Invalid definition | no | A definition refused field by field (`details.errors: [{field, message, help?}]`): a backup job's absolute `path` of `POST /db/<name>/api/v1/jobs/define`. |
| <a id="1501"></a>`1501` | `invalid_name` | 400 | Invalid name | no | A database, alias or user name the naming rules refuse. |
| <a id="1502"></a>`1502` | `invalid_input` | 400 | Invalid input | no | A value of the request does not fit (a schema, a setting, a path, a model archive). |
| <a id="1504"></a>`1504` | `unsupported_source` | 415 | Unsupported import or model source | no | An import or model source of no format the server reads. |
| <a id="1505"></a>`1505` | `invalid_mcp_profile` | 400 | Invalid MCP profile | no | The MCP profile is not valid. |
| <a id="1506"></a>`1506` | `missing_host` | 400 | Request names no Host | no | The request names no `Host` (the API descriptions need it for their server URL). |

## Security (2000-2999)

| Code | Name | Status | Title | Retry | When |
|---|---|---|---|---|---|
| <a id="2000"></a>`2000` | `forbidden` | 403 | Forbidden | no | A request refused for a security reason (the generic security code). |
| <a id="2005"></a>`2005` | `host_rejected` | 403 | Host not allowed | no | The `Host` header names no host this server answers for. |
| <a id="2006"></a>`2006` | `origin_rejected` | 403 | Cross-origin request refused | no | The `Origin` header names another site. |
| <a id="2501"></a>`2501` | `not_authenticated` | 401 | Not authenticated | no | No credentials where they are needed (`details.login`: the login page). |
| <a id="2502"></a>`2502` | `token_invalid` | 401 | Token not valid | no | A bearer token (or a login's token) no user holds. |
| <a id="2503"></a>`2503` | `session_ended` | 401 | Session ended | no | The session cookie names no live session (it is cleared with the answer). |
| <a id="2504"></a>`2504` | `operator_required` | 403 | Needs the operator or an admin user's token | no | Needs the operator token or an admin user's token, also with access control off. |

## Persistence (4000-4999)

| Code | Name | Status | Title | Retry | When |
|---|---|---|---|---|---|
| <a id="4000"></a>`4000` | `persistence_failed` | 500 | Persistence failed | no | A persistence failure (the generic persistence code). |
| <a id="4501"></a>`4501` | `store_failed` | 500 | Store operation failed | no | A Store operation of an admin action failed. |
| <a id="4502"></a>`4502` | `file_system_error` | 500 | File system error | no | A file system operation failed. |
| <a id="4503"></a>`4503` | `backup_archive_invalid` | 400 | Server backup archive invalid | no | A server backup archive cannot be restored (damaged, changed, not a server backup). |
| <a id="4504"></a>`4504` | `model_damaged` | 500 | Shared model blob damaged | no | A shared model blob is damaged (its bytes do not match its name). |

## Data integrity (5000-5999)

| Code | Name | Status | Title | Retry | When |
|---|---|---|---|---|---|
| <a id="5009"></a>`5009` | `revision_mismatch` | 412 | Revision mismatch | no | `If-Match` names another revision than the current one (`details.revision`). |

## Resources and limits (6000-6999)

| Code | Name | Status | Title | Retry | When |
|---|---|---|---|---|---|
| <a id="6006"></a>`6006` | `busy` | 503 | Busy | yes | The job queue cannot take the request now (`Retry-After`). |
| <a id="6008"></a>`6008` | `too_many_connections` | 503 | Too many connections | yes | The server's connection limit is reached (`Retry-After`). |

## Database and server state (7000-7999)

| Code | Name | Status | Title | Retry | When |
|---|---|---|---|---|---|
| <a id="7000"></a>`7000` | `state_conflict` | 409 | State conflict | no | An operation the state of a database or of the server does not allow (the generic state code). |
| <a id="7002"></a>`7002` | `loading` | 503 | Loading | yes | The server or the database is still loading (`Retry-After`). |
| <a id="7003"></a>`7003` | `read_only` | 409 | Database is read-only | no | The database is read-only: its read-only flag, or a base (frozen for good). |
| <a id="7004"></a>`7004` | `stopping` | 503 | Stopping | yes | The server is stopping (`Retry-After`). |
| <a id="7501"></a>`7501` | `database_not_found` | 404 | Database not found | no | No database or alias of this name (or none the caller may reach). |
| <a id="7503"></a>`7503` | `database_not_loaded` | 409 | Database not loaded | no | The database is not loaded (`details.state`). |
| <a id="7504"></a>`7504` | `database_failed` | 409 | Database failed | no | The database failed (its configuration or its last load). |
| <a id="7505"></a>`7505` | `database_needs_model` | 409 | Database needs an embedding model | no | The database needs an embedding model the server does not hold. |
| <a id="7506"></a>`7506` | `name_in_use` | 409 | Name in use | no | The name is taken (databases and aliases share one namespace). |
| <a id="7507"></a>`7507` | `database_busy` | 409 | Database busy | no | The database is loaded, loading, unloading or being replaced: unload it, or wait. |
| <a id="7508"></a>`7508` | `mcp_switched_off` | 503 | MCP switched off | no | `mcp.toml` switches MCP off. |
| <a id="7509"></a>`7509` | `mcp_not_offered` | 404 | MCP not offered for this name | no | MCP does not offer this name (`mcp.toml`). |
| <a id="7510"></a>`7510` | `server_directory_locked` | 409 | Server directory locked | no | Another server runs on this server directory. |
| <a id="7511"></a>`7511` | `server_not_initialized` | 503 | Server not initialized | no | The server waits for its initialization in the browser (`serve --init-in-browser`): only the probes, the web UI and `/api/ui/init` answer until it is initialized. |
| <a id="7512"></a>`7512` | `already_initialized` | 409 | Server already initialized | no | The server is initialized already: `POST /api/ui/init` has nothing to do (another request, `init` or an earlier start made the first admin). |

## Administration (9000-9999)

| Code | Name | Status | Title | Retry | When |
|---|---|---|---|---|---|
| <a id="9501"></a>`9501` | `refused` | 409 | Refused by a server rule | no | A server rule refuses the operation (the generic administration code). |
| <a id="9502"></a>`9502` | `user_not_found` | 404 | User not found | no | No user of this name. |
| <a id="9503"></a>`9503` | `last_admin` | 409 | The last admin cannot be removed | no | The change would leave no admin. |
| <a id="9504"></a>`9504` | `backup_not_found` | 404 | Backup not found | no | No backup of this name. |
| <a id="9505"></a>`9505` | `source_not_found` | 404 | Import source not found | no | The import source does not exist. |
| <a id="9506"></a>`9506` | `model_not_found` | 404 | Model not found | no | The shared models hold no model of this name. |
| <a id="9507"></a>`9507` | `model_unavailable` | 409 | Model unavailable | no | A model blob a Store import needs is nowhere. |
| <a id="9508"></a>`9508` | `model_download_conflict` | 409 | Model download running or not possible | no | A model download is running already, or none runs (offline: none can). |
| <a id="9509"></a>`9509` | `not_stoppable` | 409 | Server cannot be stopped through its API | no | The server cannot be stopped through its API (no stop hook). |
