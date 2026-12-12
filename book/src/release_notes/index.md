# Release Notes

What each version changes. The release workflow uses the page of the tagged version
(`book/src/release_notes/<version>.md`) as the text of the GitHub release.

- [0.5.0](0.5.0.md): on Graphersal 0.12.0; the server's `/api/v1` and each database's API fixed
  in place once (snake_case names, RFC 3339 instants, `If-Match` revisions, RFC 9457 problem
  documents with numeric codes) and the unversioned `/api/...` aliases removed; `client.json`
  for generated clients, checked against each release; a disconnecting client cancels its query;
  the Windows binary uses mimalloc; the check after an unclean shutdown is a visible, incremental
  and cancellable background job; `serve --init-in-browser`; `[limits] query_cache_capacity`.
- [0.4.1](0.4.1.md): on Graphersal 0.11.1 (`POST /db/<name>/api/v1/gremlin`, cheaper client
  calls, faster top-k, degree counts and bulk changes); reads of a database run in parallel on
  reader threads (`[limits] readers`); the Linux release binaries and the default Docker image
  use the mimalloc allocator (about four times the concurrent reads of musl's `malloc`); a
  server with large loaded databases stops in seconds.
- [0.4.0](0.4.0.md): on Graphersal 0.11.0 (each database's API versioned under
  `/db/<name>/api/v1/`, `POST /db/<name>/api/v1/gql`, three description files per database);
  the server's HTTP API versioned in its path (`/api/v1/`, the web
  UI's routes under `/api/ui/`, the old `/api/...` paths as deprecated aliases, removed in 0.5.0); one migration
  path for a directory upgrade and a server backup restore; the compatibility policy and the
  check of the public HTTP API against the last release.
- [0.3.3](0.3.3.md): on Graphersal 0.10.2 (GQL and Gremlin shortest path search, fast
  fixed-length GQL paths, `element_id()` point lookups); give a database a model of the shared
  models (`models attach`, `db create --model`, "Add model…"); a format version for the server
  directory.
- [0.3.2](0.3.2.md): on Graphersal 0.10.1 (large filtered counts within the memory limit,
  `LIMIT` stops the scan, GQL plans reused); journal durability per database; the loaded
  embedding models in the memory summary; the online book and the project site.
- [0.3.1](0.3.1.md): each database's MCP instructions, tools and saved-query
  tools on the multi-database `/mcp` endpoint; a database's default embedding model from the
  server; imported backup jobs outside the backup root reported and rebased.
- [0.3.0](0.3.0.md): safe concurrent changes, the directory as the security
  boundary, `start`/`stop`/`status`, shorter names, grants on aliases, the MCP and Database
  settings tabs, recovery after a crash, server backups, OpenAPI, Hugging Face model
  downloads, release binaries with installers, crates.io and a Dockerfile; on Graphersal 0.9.0.
- [0.2.0](0.2.0.md): access control (users, tokens, grants), persistent sessions, query limits
  and the memory ceiling, the backup root, the import inbox.
- [0.1.0](0.1.0.md): the first version.
