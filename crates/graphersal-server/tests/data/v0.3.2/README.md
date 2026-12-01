# Golden fixtures: a server directory of graphersal-server 0.3.2 and its server backup

`srv/` is a server directory written by graphersal-server **0.3.2** (server directory format 1:
its `server.toml` has no `format` key). `tests/dir_format_tests.rs` copies it into a temporary
directory (recreating the empty directories listed in `empty-dirs.txt`, which git cannot keep,
and making the modes owner-only) and opens it with the current binary: it must open as format 1
without an upgrade, with every database listed and loadable.

`server-backup.zip` is the server backup **without databases** that 0.3.2 writes of `srv/`
(`graphersal-server backup --dir <copy of srv> --out server-backup.zip`, about 12 KB): its
configuration files are `srv/`'s, byte for byte. `tests/dir_format_tests.rs` restores it with the
current binary (the result must have the fixture's configuration and open), and
`src/dir_format_fixture_tests.rs` runs the migrations through both paths.

Every future directory format migration gets a test through BOTH fixtures: the upgrade of a copy
of `srv/` and the restore of `server-backup.zip`, with the same migrated files.

The tests are static: they only copy these files. Nothing downloads or runs another binary.

## How it was made

`make.sh` was run by hand with a graphersal-server 0.3.2 binary built from the release tag
`v0.3.2` of this repository (`git worktree add --detach <scratch>/v032 v0.3.2`, then `cargo build
--locked -p graphersal-server` there; macOS arm64, debug profile):

```bash
crates/graphersal-server/tests/data/v0.3.2/make.sh <scratch>/v032/target/debug/graphersal-server
```

It runs `init`, then through the console offline: a server-wide `[limits.query] timeout_ms` and
`[defaults] durability`, MCP on with `expose_new`, a plain database `plain` (auto-load, a
`max_operations` limit, durability `interval-100`), a base `frozen` (created, then promoted), a
layer `over` on it, the alias `current` -> `plain`, a user `alice` with a read grant on
`current` and a write grant on `over`, `plain` read-only to MCP and `frozen` hidden from it.
Then it removes what is not meaningful at rest (`server.lock`, `server.run`, logs, sessions,
`tmp/`, `trash/`, the Stores' `LOCK` files). The token hashes in `access.toml` are of random
tokens nobody kept. Last it writes `server-backup.zip` from a copy of the written directory
(with the empty directories, owner-only modes). Regenerate them only on purpose: the tests pin
their contents. `make.sh <binary> --archive` writes only `server-backup.zip`, from the `srv/`
already there (how the archive was added beside the existing directory).
