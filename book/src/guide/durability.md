# Journal Durability

Every commit to a database is written to its Store's journal (the write-ahead log, `wal/` in
the Store) before the commit returns. The **durability** setting decides when the server asks
the operating system to put that journal on the disk (`fsync`). Syncing every commit is the
safest and the slowest; syncing less often makes many small commits faster and lets a crash of
the machine lose the last ones.

The setting is per database. A new database starts with `server.toml [defaults] durability`
(default `every-commit`).

## The modes

| Mode | When the journal is synced |
|---|---|
| `every-commit` (default) | after every commit, before the commit returns |
| `os` | never by the server: the operating system writes the journal to the disk when it decides |
| `interval-<ms>` | at a commit, when at least `<ms>` milliseconds passed since the last sync (`<ms>` from 1 to 3600000, one hour) |

In every mode the commit's journal record is handed to the operating system before the commit
returns (written to the journal file, no buffer of the server's own). What differs is only
whether the server waits for the disk.

## What a crash may lose

| Mode | Crash of the server process (killed, out of memory, a bug) | Crash of the machine (power loss, kernel panic, a VM stopped by force) |
|---|---|---|
| `every-commit` | nothing that returned | nothing that returned |
| `os` | nothing that returned | the commits the operating system had not written to the disk yet |
| `interval-<ms>` | nothing that returned | the commits since the last sync (see below) |

A commit that had not returned yet (still running when the crash came) is lost in every mode,
as it always was.

After a crash the next load recovers the database as after any unclean stop: the journal is
replayed up to its last complete record and an interrupted last record is cut off
([A server was killed by force](../troubleshooting.md#a-server-was-killed-by-force)). The
commits a machine crash loses are always the last ones: the database comes back at an earlier
commit, never with a commit missing in the middle.

**How long "since the last sync" can be with `interval-<ms>`.** The server has no timer that
syncs on its own: the journal is synced only when a commit (or a mark) arrives at least
`<ms>` after the last sync. A burst of commits followed by a quiet time therefore stays unsynced
until one of these happens:

- the next commit after the interval;
- the journal starts a new segment (about every 16 MiB of journal): the old segment is synced
  first;
- a checkpoint taken by hand, a rollback or an attic restore (the database's Store panel in its
  playground);
- a clean unload of the database or a clean stop of the server (closing a Store always syncs
  its journal);
- the operating system writes the file back on its own.

So the window a machine crash may lose is "the commits since the last sync", which can be
longer than the interval when no commit followed the burst.

`os` and `interval-<ms>` never lose data in a crash of the **process** alone: the bytes are
already in the operating system, which writes them out even though the server is gone.

## Backups of a loaded database

A backup of a loaded database (`db backup`, the Backups tab, a backup job) copies the journal
up to its *durable end*: the last commit whose sync completed. With `every-commit` and `os`
that is the last commit. With `interval-<ms>`, the commits since the last sync are **not** in
the backup. Unload the database first (a clean unload syncs it), or take the backup after a
sync, when the backup must hold every commit. A backup of an unloaded database holds every
commit.

## Choose a mode

- Keep `every-commit` for data you cannot write again: anything typed by people, the only copy.
- Use `interval-<ms>` (for example `interval-1000`) or `os` for data you can rebuild (an
  import you can repeat, a cache, a test or demo database), or when many small commits must
  be fast and losing the last moments after a power loss is acceptable.
- A base never takes another mode: its Store is never written (its layers have their own
  setting).

## Change the setting

The setting is read when the database is loaded: a change is written to its `database.toml` at
once and applies at the next load. A loaded database keeps the mode it was opened with; the
Settings tab, `db info` and the admin API say so and offer the reload.

```bash
graphersal-server db set acme durability interval-1000 --dir ./srv
```

```bash
graphersal-server db unload acme --dir ./srv && graphersal-server db load acme --dir ./srv
```

```bash
graphersal-server db info acme --dir ./srv
```

The `durability` row of `db info` names the mode and, for a loaded database, whether it is in
effect or waits for the next load. Back to the default:

```bash
graphersal-server db set acme durability every-commit --dir ./srv
```

What every new database starts with:

```bash
graphersal-server config set defaults.durability interval-1000 --dir ./srv
```

In the web UI: the Settings tab of the database, section "Journal durability" (the server's
default: "Server defaults"). Over HTTP: `PUT /api/admin/databases/<name>/settings` with
`{"durability": "interval-1000"}` ([Admin API](../reference/admin_api.md#database-settings)).
The keys: [Configuration Reference](../reference/configuration.md#databasetoml).
