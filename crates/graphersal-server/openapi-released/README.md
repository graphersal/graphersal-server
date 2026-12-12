# The last release's public OpenAPI description

`server.json` is the public description of the server's HTTP API (`openapi/server.json`) as the
last release shipped it: the baseline of the compatibility check (`src/openapi_compat.rs`,
`cargo test openapi_compat`, report in `target/openapi-compat-report.md`).

Today it is **0.5.0**: `openapi/server.json` of the v0.5.0 release with `info.version` set to
`0.5.0` (the compatibility report against 0.4.1: 192 breaking, 66 retired, 0 newly deprecated:
the one-time in-place fix of `/api/v1` (snake_case names, `If-Match` revisions) and the removed
unversioned aliases, listed in the 0.5.0 release notes). `client.json` beside it is
`openapi/client.json` of the same release, the baseline of the FAILING check of
`client_spec_tests.rs` (`openapi/client-allowed-breaks.json` is emptied at each release). (The first snapshot, 0.3.3's, left out the five operations 0.4.0 moved to the internal
UI file `openapi/server-ui.json`, so that move was not reported as a break.)

Refresh it at a release (after the report was reviewed; `book/src/compatibility.md` "At a
release"), from the repository root:

```bash
GRAPHERSAL_SERVER_UPDATE_OPENAPI_SNAPSHOT=1 cargo test openapi_compat
```

It copies `openapi/server.json` and `openapi/client.json` here with `info.version` set to the
crate's version. Review its diff like code. Never edit this file by hand otherwise.
