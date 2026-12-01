# The last release's public OpenAPI description

`server.json` is the public description of the server's HTTP API (`openapi/server.json`) as the
last release shipped it: the baseline of the compatibility check (`src/openapi_compat.rs`,
`cargo test openapi_compat`, report in `target/openapi-compat-report.md`).

Today it is **0.3.3**: `git show v0.3.3:crates/graphersal-server/openapi/server.json` with two
changes and every other byte as released:

- `info.version` is `0.3.3` (the file in `openapi/` holds `0.0.0`; the server stamps its version
  when it serves it);
- the five operations that 0.4.0 moved to the internal UI file (`openapi/server-ui.json`, no
  compatibility promise) are left out, so the baseline holds only what is public from 0.4.0 on:
  `POST /api/login`, `POST /api/logout`, `GET /api/admin/databases/{name}/settings`,
  `GET /api/admin/mcp/builtin`, `POST /api/admin/mcp/preview`. Their old paths still answer, as
  deprecated aliases listed in `openapi/server-ui.json`.

Refresh it at a release (after the report was reviewed; `book/src/compatibility.md` "At a
release"), from the repository root:

```bash
GRAPHERSAL_SERVER_UPDATE_OPENAPI_SNAPSHOT=1 cargo test openapi_compat
```

It copies `openapi/server.json` here with `info.version` set to the crate's version. Review its
diff like code. Never edit this file by hand otherwise.
