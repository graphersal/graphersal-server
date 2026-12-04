# The last release's public OpenAPI description

`server.json` is the public description of the server's HTTP API (`openapi/server.json`) as the
last release shipped it: the baseline of the compatibility check (`src/openapi_compat.rs`,
`cargo test openapi_compat`, report in `target/openapi-compat-report.md`).

Today it is **0.4.1**: `openapi/server.json` of the v0.4.1 release with `info.version` set to
`0.4.1` (the compatibility report against 0.4.0: 0 breaking, 0 retired, 0 newly deprecated). (The first snapshot, 0.3.3's, left out the five operations 0.4.0 moved to the internal
UI file `openapi/server-ui.json`, so that move was not reported as a break.)

Refresh it at a release (after the report was reviewed; `book/src/compatibility.md` "At a
release"), from the repository root:

```bash
GRAPHERSAL_SERVER_UPDATE_OPENAPI_SNAPSHOT=1 cargo test openapi_compat
```

It copies `openapi/server.json` here with `info.version` set to the crate's version. Review its
diff like code. Never edit this file by hand otherwise.
