# The Server Directory

Everything `graphersal-server` keeps lives in ONE directory: its configuration, its databases,
the shared embedding models, backups and deleted databases. `graphersal-server init DIR` creates
it; `graphersal-server serve --dir DIR` serves it. A directory is a server directory when it
holds `server.toml`.

The directory is private to the OS user that owns it, the operator: `init` creates it with mode
`0700` (unix), `sessions/` `0700` and the secret files (`access.toml`, `server.run`,
`sessions/*.json`) `0600`; `serve` and the console refuse a directory or secret owned by
another user or open to group or others ([Security Model](../guide/security.md#the-directory-owner-is-the-operator)).

```
<server-dir>/
  server.toml          configuration
  access.toml          users (token hashes), roles and grants (mode 0600)
  server.lock          one running server per directory (an OS file lock)
  server.run           the running server's address and operator token (mode 0600, only while it runs)
  server.open          the databases the running server has open (removed at a clean stop, unless a verify was cut short)
  recovery.json        the last unclean shutdown and its check of each database
  aliases.toml         alias -> database
  mcp.toml             the MCP switches and profiles (written by the server; missing = the defaults)
  databases/
    <name>/
      database.toml    the database's configuration
      store/           its graphersal Store (a directory Store)
  models/
    blobs/<2 hex>/<sha256>   one copy of every embedding model blob
    models.toml        derived index of the models (rebuilt, never read back)
  backups/<name>/      <UTC time>.zip + <UTC time>.toml per backup
  backups/jobs/        the backup root of backup jobs (server.toml [jobs] backup_root)
  trash/               deleted and replaced databases, reset layers: <name>-<UTC time>/
  tmp/                 builds and uploads in progress (emptied at start)
  imports/             the import inbox: files and Store directories an admin imports by name
  sessions/            (mode 0700)
    browser.json       browser sessions (hashes only, mode 0600): they survive a restart
    mcp.json           MCP sessions (hashes only, mode 0600): they survive a restart
  logs/                (mode 0700, made by the first `start`)
    server.log         stdout and stderr of a server `start` runs in the background (mode 0600)
  upgrades/            (mode 0700, made by the first directory format upgrade)
    <from>-<to>-<UTC time>/   the files an upgrade changed, as they were, and upgrade.json
```

`serve` logs to stderr (redirect it to keep a log file). `graphersal-server start` runs
`serve` in the background and appends its stdout and stderr to `logs/server.log` (created on
the first `start`: `logs/` mode `0700`, the log `0600` on unix; each start adds a line `== <UTC
time> graphersal-server start: serve --dir ... ==`). Nothing rotates the log: truncate or
rotate it while the server is stopped (or use `copytruncate`). A `logs/` directory an earlier
version's `init` created is reused.

`init DIR` accepts a missing or empty directory, or an existing server directory (then it only
creates the missing parts and keeps `server.toml` as it is).

## Format version

The server directory has ONE format version for the server's own files in it. It is the
top-level key `format` of `server.toml`. A `server.toml` without it is format 1: every directory
written up to graphersal-server 0.3.x, and every directory of this version (format 1 is still
the current one, so nothing writes the key yet).

| Belongs to the server's format | Belongs to the engine |
|---|---|
| `server.toml`, `access.toml`, `aliases.toml`, `mcp.toml`, each `databases/<name>/database.toml`, and each per-database backup's sidecar `backups/<name>/<UTC time>.toml` | everything below `databases/<name>/store/`: each Store has its own format, which the engine checks and upgrades itself (also when it restores a database's backup) |

The JSON state files (`databases/<name>/verify.json`, `sessions/*.json`, `recovery.json`,
`server.open`) carry their own `version`; one this version does not know is ignored (a lost
cache or state, never configuration), so they are not part of the format.

| The directory's format | What happens |
|---|---|
| this version's | opened as it is |
| newer (written by a newer graphersal-server) | refused by every command that opens the directory: `serve`, `start`, `status`, every console command, `openapi --dir`, `backup`, `init`, and `restore` of an archive of such a directory. Nothing is changed ([recipe](../troubleshooting.md#the-server-directory-was-written-by-a-newer-graphersal-server)) |
| older, but not older than the oldest this version upgrades (today format 1) | upgraded automatically by `serve` (and so `start`) and by the first console command that acts on the directory without a server (`db list`, `user list`, `backup`, ...), with the server lock held, before anything else reads it. `status` of a stopped server reports `format: 1 (upgraded to N at the next start or console command)`; `openapi --dir` refuses until it is upgraded (a look never upgrades) |

| older than the oldest this version upgrades | refused like a newer one; open it with an intermediate graphersal-server release first (one that reads both formats), which upgrades it |

`stop` works on a directory of any format (it only asks the running server to stop).

A migration (one per format) works on the server's own files in memory: it reads and writes
them as plain TOML, JSON or text, never through this version's typed settings, so the
migration from format 1 to 2 keeps meaning the same when a later format changes the settings
again. The same migrations serve the upgrade of a directory on disk and the
[restore of a server backup](#restoring-a-server-backup-of-an-older-format).

An upgrade, step by step:

1. Every file the upgrade may change (always `server.toml`) is copied into
   `upgrades/<from>-<to>-<UTC time>/` (same relative paths, same modes), with `upgrade.json`:
   the formats, the copied files, the files that did not exist yet (`absent`), the state.
2. The migrations run in memory, one per format, oldest first, and `format = <new>` is set in
   `server.toml`. The files they create are added to `absent` before anything is written.
3. The changed files are written (each atomically, with its mode; a new file owner only), the
   removed ones removed, and `server.toml` with its new `format` last.
4. The record says `done`. The upgrade is logged, audited (`server directory upgraded from
   format 1 to 2 ...`), shown in the `serve` start block (a warning row and the section
   "Directory upgrade"), in the note of the console command that ran it, and in `status` (`last
   upgrade`). `GET /api/v1/admin/server` answers it as `directory_format`.

A crash or an error before `server.toml` is written leaves the old format in it: the next
start (or console command) puts the copied files back, removes the `absent` ones, and runs the
upgrade again from the original files. A copy interrupted before it was complete is a directory
`upgrades/.partial-*`, removed by the next upgrade (nothing was changed yet).

The copies stay until you remove them: they are how an upgrade is undone by hand
([recipe](../troubleshooting.md#undo-a-directory-upgrade)). Once you know the new version is
the one you keep, delete them (while no server runs). `upgrades/` holds a copy of
`access.toml`, so it is owner only (`0700`) and checked like `sessions/`; a server backup
leaves it out.

The format changes when a release changes the meaning or shape of one of these files; its
release notes say so. graphersal-server 0.3.x refuses a directory upgraded past format 1 (an
unknown key in `server.toml`).

### Restoring a server backup of an older format

A server backup records the directory format in its manifest (`directoryFormat`; an archive of
0.3.2 or older is format 1). `restore` checks the archive first (every checksum, the manifest),
then its directory format:

| The archive's format | What `restore` does |
|---|---|
| this version's | reads and writes its files as they are |
| older, but not older than the oldest this version upgrades | runs the same migrations over the archive's configuration files in memory, BEFORE it reads them with this version's settings, then writes the migrated files. An old archive whose files this version could not read restores all the same. No copy goes into `upgrades/`: the archive is the original. The report says `the archive's files of server directory format N were migrated to format M` |
| older than the oldest this version upgrades | refused, also with `--force-version`: restore it with an intermediate graphersal-server release, start that once (it upgrades the directory), back it up again and restore that archive ([recipe](../troubleshooting.md#a-server-backup-is-of-a-format-too-old-or-too-new)) |
| newer | refused, also with `--force-version`: restore it with the graphersal-server that wrote it, or a newer one |

The databases' data in a full backup (`databases/<name>/backup.zip`) are Stores: the engine's
restore checks and upgrades their format.

## The configuration files

`server.toml`, `access.toml`, `aliases.toml`, `mcp.toml` and each `databases/<name>/database.toml`
are described key by key in the [Configuration Reference](configuration.md).

## `server.lock` and `server.run`

`server.lock` holds the OS's advisory file lock (`flock` on Unix, `LockFileEx` on Windows) while
a server or an offline console command works on the directory; the OS releases it when the
process ends, also on a crash. The file itself stays and means nothing when unlocked. A second
`serve` on a locked directory is refused.

`server.run` is written once the listener is bound (mode `0600` on unix) and removed at a
clean stop:

```toml
address = "127.0.0.1:51234"
url = "http://127.0.0.1:51234/"
pid = 12345
version = "0.3.0"
operator_token = "<64 hex digits>"
started_at_ms = 1764151975000
```

It holds the address actually bound (port `0` resolved) and the operator token of this run: a
new one at every start, an admin credential the console sends (`Authorization: Bearer`), so
whoever reads the file can act as an admin while the server runs ([Users, Tokens and Grants](../guide/access.md)). The console reads it to reach a
running server; it is trustworthy only while `server.lock` is held (a crash leaves it behind,
the next server overwrites it).

`graphersal-server status` reads both: a held lock is a running server (its facts come from
`GET /api/v1/admin/server`, the uptime from `started_at_ms` when the server does not answer); a
`server.run` without the lock is reported as stale. `graphersal-server stop` removes a stale
one (holding the lock meanwhile) and `start` refuses while the lock is held.

## `server.open` and `recovery.json`

`server.open` (round 3) names the databases the running server has open: rewritten
atomically (with the directory's `fsync`) when a load starts, when it ends and after an unload,
and removed at a clean stop (after every Store closed cleanly). A database stays listed while
its Store is being closed, and a database whose Store could not be closed cleanly (at an unload
or at the stop) stays listed until it is loaded again. A database whose background verify (the
check after an unclean shutdown) the stop or an unload of the database cancelled stays listed
too, in the optional `interrupted` list, and `server.open` is not removed at a clean stop while
one is listed: the next start checks it again from the start; it leaves the file when a verify
of it ends (the next check, or an admin's `db verify`), not when it is loaded again.

```toml
pid = 12345
started_at_ms = 1764151975000
databases = ["acme", "orders"]
```

A `server.open` (or a stale `server.run`) found by the next `serve` (with the lock held) means
the last server did not stop cleanly: see [After a crash](../troubleshooting.md#a-server-was-killed-by-force). `stop` on a
stopped directory removes a stale `server.run`, never `server.open`, so the next start still
checks those databases.

`recovery.json` is the last unclean shutdown and its check, written by the server (JSON, the
shape of `unclean_shutdown` in [Admin API](admin_api.md#server)): when it was found, the
pid of the server that did not stop, whether its open set was known, and per database the
outcome (`pending`, `checking`, `verifying`, `ok`, `damaged`, `failed`, `needs-model`, `missing`, `cancelled`), the state
afterwards, what the open of its Store did (clean close, journal commits replayed, the position,
a torn tail cut, ...), what the verify found and the damage report. It stays until the next
unclean shutdown replaces it; deleting it while the server is stopped only forgets the report.

## `databases/<name>/`

There is no registry file: the databases ARE the directories under `databases/`, read at start.
Names are unique case-insensitively. A NEW database or alias name (and a new user name) has
at most 32 characters, `[a-z0-9]` first, `[a-z0-9._-]` inside, a letter or digit last, no `..`
and no Windows device name (`con`, `nul.db`, `com1`, ...). A new database or alias cannot be
named `jobs` either (reserved: the default backup root `backups/jobs/` would also hold the
admin backups of a database of that name). A directory, alias or user named by 0.2.0 or
earlier under the older rule `[a-z0-9][a-z0-9._-]{0,62}` (not ending in `.`; so up to 63
characters, a trailing `-` or `_`, `..` inside, or `jobs`) is still loaded, served, granted
and restored under its own name; only making a new one is refused.

**Long paths on Windows.** A database's files live at `<server-dir>\databases\<name>\store\...`,
and the Store adds directories and file names of its own below that (and backups, `tmp\`,
`trash\` add a time stamp to the name). Windows refuses a path over 260 characters
(`MAX_PATH`) unless long paths are enabled (the `LongPathsEnabled` policy). The 32-character
name limit keeps the server's part short; keep the server directory itself short as well
(e.g. `C:\gs\srv`, not a deep folder under the user profile). A directory whose `database.toml` or Store is broken is listed as `failed`
with the reason; it never stops the server.

`databases/<name>/verify.json` is the database's last verify (JSON, `version` 1: when it ended,
the verdict `ok` / `needs-model` / `damaged` / `failed`, the problem count and the first 100
problems, the missing models), written atomically after every verify. It goes with the
directory (a delete moves it to `trash/`, a swap brings the other directory's); a missing file
means "never verified", a broken one is ignored with a warning and replaced by the next verify.
A server backup does not carry it.

Every create, clone, import and restore builds the new database in `tmp/` and renames it into
`databases/` in one step: a failure leaves no database, and the debris of a crash in `tmp/` is
removed at the next start.

### `database.toml`

The database's settings: [Configuration Reference](configuration.md#databasetoml).

### `store/`

An ordinary graphersal directory Store (snapshot chunks, journal, `blobs/`). The graphersal
tools can open it while no server serves it.

## `models/`

The server keeps ONE copy of every embedding model blob in `models/blobs/<2 hex>/<sha256>` (the
Store blob layout) and puts a HARD LINK of it into each database's `store/blobs/`. Store blobs
are content-addressed and immutable, so for the engine the link is an ordinary blob file: a
database's delete or prune removes only its link, an export embeds the bytes. Every create,
clone, import and restore links the new database's model blobs before the database appears; at
start the server does it for every idle database. An import whose source names a model without
carrying it gets the model from `models/` (linked the same way) when `models/` holds it; so does a
database given a model with `models attach` or `db create --model` (a loaded one gets the link
before the engine's import, which keeps it). A
Store import whose source lacks a model blob gets the blob filled into its copy from
`models/blobs/` (checked by its hash), and the filled file is then replaced by a hard link like
any other; a blob `models/` lacks too refuses the import (add the model first), one `models/`
holds damaged refuses it naming the file.

Where the file system refuses hard links (another file system, FAT/exFAT, most SMB shares, FUSE
mounts) the blob is COPIED instead: correct, but no disk saving. The server logs a warning and
shows it in an import's `notes`, the model's row and the database's row (`link_warning`).

`models/models.toml` is a derived index, one row per blob (repository, identity, licence and
size read from the model's own manifest inside the blob; the databases holding it; the
`needs-model` databases waiting for it; the users holding a copy). It is rebuilt at every
listing and model change and never read back: edits are lost.

`graphersal-server models list|add|remove` and `/api/v1/admin/models` manage it
([Admin API](admin_api.md#models)): a model is added from a Model2Vec model directory, a `.tar` or `.tar.gz`
of one (unpacked safely into `tmp/` first) or a `.gsnap` carrying models, on the server's machine
or uploaded through the web UI's Models tab (the upload goes through `tmp/` too).

## `backups/`

`backups/<name>/<UTC time>.zip` is a verified ZIP backup of the database `<name>` (the time with
dashes instead of colons, such as `2026-11-22T10-00-00Z`; `-2`, `-3`, ... when that name exists),
with a sidecar `<UTC time>.toml` recording the database's kind, role, base, description and, for
a layer, its base's identity. A layer's backup holds only the layer and restores only over a
base with the same identity. Backups stay when their database is deleted; nothing removes them
automatically.

Scheduled backup jobs write into the backup root, `backups/jobs/` by default: [Backup
jobs](../guide/backups.md#backup-jobs). The server's own backup of the whole directory is in
[Backups and Restore](../guide/backups.md#back-up-the-whole-server).

## `trash/`

A deleted database, and the database a restore replaced, move to `trash/<name>-<UTC time>/`
(recoverable by hand: stop the server and move it back into `databases/`). A layer reset does
not: it is a commit of the layer's own Store. Nothing empties `trash/` automatically.

## `tmp/`

New databases, backups, exports, upload bodies (imports and models) and unpacked model archives
are written in `tmp/` and renamed into place (or streamed or read, then removed). The server empties it at every start; leave it alone while a server
runs. (The temporary files of the atomic writes of configuration files live beside their file,
not here: [Concurrent changes](#concurrent-changes).)

## `imports/`

The import inbox: put a `.gsnap`, a `.gstore`, a Store directory, a GraphSON or a GraphML file
here by any means (scp, a mounted volume, a shared folder), and an admin imports it by its NAME:
the web UI's Import tab lists the inbox ("A file of the server's import inbox"), the admin API
lists it (`GET /api/v1/admin/imports`) and imports one entry (`POST /api/v1/admin/import {"inbox":
"<file>", "name", ...}`), the console as `graphersal-server import DIR --list` and
`graphersal-server import DIR --inbox FILE --name NAME`. The import copies what it needs: the
file stays in the inbox (remove it yourself when done); the import runs within the request, as
every import does.

The inbox is flat: an inbox name is ONE entry of `imports/` (no subdirectory paths; a name with
`/`, `\`, `:` or a leading `.`, `..` included, is refused). Entries starting with `.` (such as
`.DS_Store`, or a copy in progress named `.acme.gsnap.part`) are not listed. A symbolic link in
the inbox is followed only when it resolves inside `imports/`; one leading outside is neither
listed nor imported. `init` creates `imports/`; an older server directory gets it at its next
`init` or at the first listing.

## `sessions/`

The sessions that survive a restart (always on: there is no setting to turn it off), so a
release or a restart does not log browsers out or make MCP clients initialize again.

- `browser.json`: one row per browser session (`gs_session` cookie): the SHA-256 of the session
  id, the user, the SHA-256 of the token it logged in with, created and last seen (seconds since
  the Unix epoch; last seen is updated coarsely, at most every minute).
- `mcp.json`: one row per MCP session: the SHA-256 of its `Mcp-Session-Id`, the identity of its
  `initialize` (`user:<name>`, `operator`, or none for anonymous), the selected database or
  alias, a pending alias rename note, the protocol revision, the client's name and version, and
  when it was created.

```json
{
  "version": 1,
  "sessions": [
    { "id_sha256": "<64 hex>", "user": "alice", "token_sha256": "<64 hex>",
      "created_unix_s": 1795000000, "last_seen_unix_s": 1795003600 }
  ]
}
```

Neither file holds a usable id or token, only their hashes. Every change is written at once
(login, logout, a new MCP session, `use_graph`, a rename note taken, an end), the whole file
atomically, mode `0600` on unix. At start both are read back: a browser session whose user is
gone, whose user holds another token now, or that expired (`[sessions]` above) is dropped, and
so is an MCP session of a user that is gone or has no token. A missing file is no sessions; a
file that cannot be read or parsed is a warning on stderr and no sessions (the server starts;
browsers log in again, MCP clients initialize again) and is overwritten by the next change.

Revoking or reissuing a user's token, or removing the user, ends its browser and MCP sessions at
once, in memory and in these files, through the running server or with the console on the
directory (`graphersal-server user ...`). Deleting the files (while no server runs) logs every
browser out and ends every MCP session. The MCP endpoint keeps at most `[mcp] max_sessions`
sessions, the oldest forgotten first, restarts included.

## Concurrent changes

Many browsers, scripts and the console may change the server at the same time. The files stay
whole and correct:

- **Atomic writes.** Every configuration file is written to a temporary file beside it
  (`<file>.tmp-<pid>-<n>`, a new name for every write, so two writers never share one), flushed
  to the disk (`fsync`), renamed over the file, and on unix the directory is flushed too (not
  for `server.run`, which a power loss makes stale anyway): a reader, a crash or a power loss
  sees the old file or the whole new one, never a mix. A crash
  between the write and the rename leaves the temporary file; the next `serve` (and the console
  on a stopped server) removes it at start: only names this server makes
  (`<file>.tmp-<pid>-<n>`, `<file>.tmp` of the files below as written by 0.2, `access.toml.new-<pid>`),
  in the root, `sessions/`, `models/`, `databases/<name>/` and `backups/<name>/`.
- **One lock per file, held across read, change and write.** The change is made on a copy, the
  file is written, and only then does the server's memory take the new state: a failed write
  changes nothing.
- **Revisions against lost updates.** Users and grants, aliases, each database's settings and
  the MCP settings carry a `revision` that a change may name; a change based on an older state is refused
  (`409`, help `changed by someone else: reload`; [Admin API](admin_api.md#revisions-concurrent-changes)).

What writes which file at runtime, and under which lock:

| File | Writers | Lock |
|---|---|---|
| `server.toml` | `init` (`--config`/`--set`), the server settings change (`PUT /api/v1/admin/config`, the Settings tab, `config set`/`unset`: read, revision check, write, then the running server applies its `now` keys) | `init`: the server lock (an existing directory is never rewritten); a change: the settings writer's mutex (a leaf), online; offline the server lock (one console command) |
| `server.lock` | `serve`, the offline console, `start` | the OS file lock itself |
| `server.run` | `serve` at start (removed at stop); `stop` removes a stale one | the server lock |
| `server.open` | the loader: each load start, load end and unload (removed at a clean stop) | its writer's mutex (a leaf, taken before the loader's state is read, never while it is held) |
| `recovery.json` | the unclean-shutdown check at start (one write per database checked) | its report's mutex (a leaf) |
| `access.toml` | user and grant changes (admin API, console), alias rename/remove and database delete (grants follow), a new name taking leftover grants, the first admin (`init`, `serve`, `POST /api/ui/init` of `serve --init-in-browser`: created new, never replaced) | the access file's lock (`Access`), online; offline the server lock (one console command) |
| `aliases.toml` | alias set/flip, rename, remove | the registry's write lock |
| `mcp.toml` | the MCP switches and profiles (admin API, MCP tab, console `mcp`), alias rename (settings move) and remove, database delete and a new name (settings dropped) | the MCP settings' write lock (a leaf: it takes no other lock; a change of a name's settings holds the registry's read lock around it while the name must exist) |
| `databases/<name>/database.toml` | read-only, auto-load, promote, the `needs_model` marker, the settings change (description, read-only, auto-load and the `[limits.query]` overrides in ONE write: `PUT /api/v1/admin/databases/<name>/settings`, `db set`, the Settings tab); a new database's file is written in its build in `tmp/` before the rename into `databases/` | the registry's write lock, held across the revision check, the read of the file's current limits, the write and the memory update (read-only, also through the settings, also the loader's flip lock, taken before the registry) |
| `databases/<name>/verify.json` | every verify of the database (the last one replaces it) | none needed: each write is one whole file (`write_atomic`), the last verify wins |
| `databases/<name>/store/` | the graphersal engine (the Store, its WAL, the database's job definitions); a layer reset (`db reset-layer`, `POST .../reset-layer`), the default model (`models default`) and a model attach (`models attach`, `POST .../models`: the model's commit, its blob hard-linked from `models/blobs/`) are commits of it | the engine's own (one open Store per database; the reset holds the graph's write lock; an unloaded database's reset, default model or attach also the loader's lock, so nothing loads it meanwhile; the attach's link into `blobs/` takes the models lock) |
| `databases/` (add, remove), `trash/` | create, clone, import, restore (rename of a build), repair (a new database built in `tmp/`), delete, restore over a database, swap (the old directory to `trash/`, the copy renamed) | the registry's write lock; delete, promote and a restore over a database also hold the loader's lock (nothing loads meanwhile) |
| `sessions/browser.json` | login, logout, a session touched or ended | the browser session table's mutex |
| `sessions/mcp.json` | MCP sessions (new, `use_graph`, rename note, end), token changes | its writer's mutex (the MCP endpoint writes snapshots in order) |
| `models/blobs/`, `models/models.toml` | adopting blobs, the models listing (rebuilds the index), model add/remove, a model attach (rebuilds the index) | the models lock |
| `backups/<name>/<time>.zip`, `<time>.toml` | backups (built in `tmp/`, then renamed) | the backup naming lock (two backups in one second get `-2`) |
| `backups/jobs/` | backup jobs of the engine | the engine's job runner |
| `tmp/` | builds, uploads, exports, unpacked models, server backups being downloaded | none needed: every name is unique (a counter) |
| `imports/` | nothing (created only; the admin fills it) | |
| `upgrades/`, and the files a directory format upgrade migrates (`server.toml` last) | the directory format upgrade of `serve` at start (before the scan), of the offline console (before its scan) and at the end of a server backup's restore | the server lock, held across the copy, the migrations and the `format` write; no other writer runs then |
| `logs/server.log` | `start` (one line, appended), then the server's stdout and stderr | append mode |

Lock order (a thread holding one lock takes only those after it, so no two requests can
deadlock): the loader's state lock, then the loader's read-only flip lock, then the registry
(write or read), then the access file, then a session table (browser or MCP); the models lock,
the backup naming lock, the MCP settings' lock, the `server.open` writer's lock and the
recovery report's lock take no other lock (the `server.open` writer reads the loader's state
inside its own lock, never the other way round). The audit records go to the log, no file of
their own.
