# Troubleshooting

Task recipes for things that go wrong. Each recipe starts with what you see, then the steps.
The commands use the server directory `./srv`; replace it with yours. Run them as the OS user
who owns the directory.

Every console error has an `Error:` line and, most of the time, a `Help:` line with the next
command. Read the `Help:` line first: it usually names the fix.

## Lost the admin token

A token is never stored, only its SHA-256 hash, so a lost token cannot be shown again. Make a
new one, as the directory's owner:

```bash
graphersal-server user token admin --dir ./srv
```

The new token is printed once. The old token stops working, and the user's browser and MCP
sessions end. It works with the server running or stopped, and needs no token: the owner of
the directory is the operator.

Every admin token lost and no shell on the server's machine? Someone with access to the OS user
who owns the directory must run the command above; there is no other way in, by design.

Not sure which user is an admin?

```bash
graphersal-server user list --dir ./srv
```

## Restore a database from a backup

1. Find the backup:

   ```bash
   graphersal-server db backups acme --dir ./srv
   ```

2. Restore it next to the current database first, to look at it:

   ```bash
   graphersal-server db restore acme 2026-11-22T10-00-00Z --name acme-restored --dir ./srv
   graphersal-server db load acme-restored --dir ./srv
   ```

3. Either point clients at the copy (an alias), or replace the database:

   ```bash
   graphersal-server db unload acme --dir ./srv
   graphersal-server db restore acme 2026-11-22T10-00-00Z --dir ./srv
   graphersal-server db load acme --dir ./srv
   ```

The replaced database moves to `trash/`. Everything written after the backup is lost. A
restore over the database keeps its grants; the restore of a DELETED database does not bring
its grants back: grant access again (`user grant`). Details: [Backups and
Restore](guide/backups.md#restore-one-database).

`Error: database 'acme' has no backup '...'`: the name is the one `db backups` prints (the UTC
time with dashes), without the `.zip`.

## Throw away a layer's changes, or undo a reset

A layer (a database made with `--base`) collected changes you do not want: reset it. The base
and the other layers are untouched; the name, settings, grants, aliases, MCP settings and
scheduled jobs stay:

```bash
graphersal-server db reset-layer scratch --yes --dir ./srv
```

Reset by mistake? The reset is one commit of the layer's own Store, and its history keeps the
state before: open the layer's playground (`/db/scratch/`), Store menu, and roll back to the
commit before the reset (the rolled-back commits go to the attic, so the rollback has an undo
too). Or restore a backup of the layer taken before the reset ([Restore a database from a
backup](#restore-a-database-from-a-backup)). A plain database cannot be reset: restore a backup.

## Restore a whole server on a new machine

From a full server backup (`backup --with-databases`):

```bash
graphersal-server restore /secure/graphs-full.zip --dir /srv/graphs
graphersal-server status --dir /srv/graphs
graphersal-server start --dir /srv/graphs
graphersal-server db list --dir /srv/graphs
graphersal-server user list --dir /srv/graphs
```

Check `server.toml` before the start (listen address, `[http] allowed_hosts`, an absolute `[jobs]
backup_root`). Users log in with their old tokens; browser and MCP sessions start afresh. The
whole recipe, with the backup on the old machine: [Move a server to a new
machine](guide/backups.md#move-a-server-to-a-new-machine).

`restore` refuses:

| Message | Fix |
|---|---|
| a restore builds a NEW server directory and never writes over an existing one | give a new or empty directory; `restore` never writes over an existing one |
| `... checksum mismatch` (or an entry the manifest does not list) | the archive is damaged or was changed: copy it again |
| an archive of a newer graphersal-server or format | use that version, or try `--force-version` |
| `the archive is of a server directory of format N, ...` | the archive's format is newer, or older than this version upgrades: [A server backup is of a format too old or too new](#a-server-backup-is-of-a-format-too-old-or-too-new) |

A database whose data the archive does not hold (a configuration-only backup, or one whose
backup failed) is skipped and reported. Copy its directory `databases/NAME/` from the old
machine with `rsync -aH` while both servers are stopped, or restore its own backup.

## The server directory was written by a newer graphersal-server

You see (from `serve`, `start`, `status`, a console command, `openapi`, `backup` or `init`):

```text
Error: refused: the server directory ./srv has format 2; it was written by a newer graphersal-server (graphersal-server 0.3.3 reads format 1)
Help: run the graphersal-server that upgraded it (or a newer one) on it; to go back to this version, undo the upgrade from the copy it left in upgrades/ (the book's troubleshooting: "Undo a directory upgrade")
```

A newer graphersal-server upgraded the directory's format ([Format
version](reference/server_directory.md#format-version)); this one cannot read it safely, so it
changes nothing.

1. Check which version you run, and use the newer one (or a later one) on this directory:

   ```bash
   graphersal-server --version
   ```

2. To go back to the older version for good, undo the upgrade: [Undo a directory
   upgrade](#undo-a-directory-upgrade).

A server backup of such a directory is refused the same way by `restore` (`--force-version`
does not help: this version could not open the restored directory).

## A server backup is of a format too old or too new

`restore` refuses with one of (the formats and versions here are examples: 0.3.3 reads format
1 only):

```text
Error: '/secure/graphs.zip': the archive is of a server directory of format 2, this graphersal-server 0.3.3 reads format 1: restore it with the graphersal-server that wrote it (0.4.0) or a newer one (--force-version does not help: this version could not open the restored directory)
```

```text
Error: '/secure/graphs.zip': the archive is of a server directory of format 1, older than this graphersal-server 0.6.0 reads (formats 2 to 4): restore it with an intermediate graphersal-server release that reads both formats, start that once (it upgrades the directory), back it up again, and restore that archive here (--force-version does not help)
```

An archive of an older format this version still upgrades needs nothing: `restore` migrates its
files before it reads them ([Format
version](reference/server_directory.md#restoring-a-server-backup-of-an-older-format)).

- Newer: run `restore` with the graphersal-server named in the message, or a newer one.
- Too old: go through an intermediate release (one whose release notes say it reads the
  archive's format) in a scratch directory, then back up again with it:

  ```bash
  graphersal-server-intermediate restore /secure/graphs.zip --dir /tmp/graphs-step
  graphersal-server-intermediate db list --dir /tmp/graphs-step
  graphersal-server-intermediate backup --dir /tmp/graphs-step --out /secure/graphs-step.zip --with-databases
  graphersal-server restore /secure/graphs-step.zip --dir /srv/graphs
  ```

  The `db list` is the console command that upgrades the scratch directory to that release's
  format. Remove `/tmp/graphs-step` afterwards: it holds the users' token hashes.

## Undo a directory upgrade

A newer graphersal-server upgraded the directory's format at its first start or console command,
and you want the older version back. The upgrade kept the files it changed, as they were, in
`upgrades/<from>-<to>-<UTC time>/`.

1. Stop the server:

   ```bash
   graphersal-server stop --dir ./srv
   ```

2. Find the copy (the newest for the format you go back to) and read its record:

   ```bash
   ls ./srv/upgrades
   cat ./srv/upgrades/1-2-2026-12-01T10-00-00Z/upgrade.json
   ```

3. Copy every file it lists under `files` back over the directory's (`upgrade.json` itself is
   not one of them), keeping the modes, and remove every file listed under `absent`:

   ```bash
   cd ./srv/upgrades/1-2-2026-12-01T10-00-00Z
   cp -p server.toml ../../server.toml
   ```

   (One `cp -p FILE ../../FILE` per listed file; `rm ../../FILE` per `absent` one.)

4. Run the older graphersal-server on the directory:

   ```bash
   graphersal-server status --dir ./srv
   graphersal-server start --dir ./srv
   ```

What the newer version changed after the upgrade in those files is lost (a user added, a
setting changed); the databases' data is not part of the copy and stays as it is. A Store the
newer engine upgraded is not undone by this (see that version's release notes). Starting the
newer version again upgrades the directory again.

## The directory is refused by the permission check

You see:

```text
Error: refused: the server directory ./srv is not private to its owner: ./srv is writable by group or others (mode 0775); ./srv/access.toml is open to group or others (mode 0644) (it holds token hashes or tokens)
Help: the OS user owning the server directory is its operator: whoever else can change it, or read its secrets, could make themselves an admin; keep it private (as ssh keeps ~/.ssh)
  # owner only: mode 0700
  chmod 700 ./srv
  # owner only: mode 0600
  chmod 600 ./srv/access.toml
  # or let init set every mode at once
  graphersal-server init ./srv
```

`serve` and every console command check the directory first ([Security
Model](guide/security.md#the-directory-owner-is-the-operator)).

**Wrong modes**, for example a directory made by 0.2.0 or earlier (they did not set modes):
let `init` fix every mode at once. On an existing server directory `init` only adds missing
parts, keeps `server.toml` and lists what it tightened under `owner only`:

```bash
graphersal-server init ./srv
```

**Another owner**, for example you run the command as yourself but the directory belongs to the
service user `graphersal`: run it as the owner.

```bash
sudo -u graphersal graphersal-server db list --dir /srv/graphs
```

`root` is refused too on a directory it does not own. To give the directory to another user
for good:

```bash
sudo chown -R graphersal:graphersal /srv/graphs
```

**Another OS user who should administer**, without access to the owner's account: give them an
admin token and let them use `--token` ([The console with an admin
token](guide/security.md#the-console-with-an-admin-token)).

On Windows there is no permission check: the directory's ACL is the boundary.

## The server does not start

| Message | Cause and fix |
|---|---|
| `cannot listen on 127.0.0.1:8484: Address already in use` | another program uses the port: [The port is in use](#the-port-is-in-use) |
| `another graphersal-server already serves ./srv (its server.lock is held)` | a server already runs on this directory: `graphersal-server status --dir ./srv`, then `stop` it or use it |
| `a graphersal-server already runs on ./srv (pid N, URL)` (from `start`) | the same: see it with `status`, stop it with `stop` |
| `./srv/server.toml: unknown field ...` (with the line) | a typo or a key of another version in `server.toml`: fix the line it names. Every key is in the [Configuration Reference](reference/configuration.md) |
| `invalid listen address "...": ...` | `listen` must be `IP:PORT` (or `localhost:PORT`), such as `127.0.0.1:8484`; port `0` picks a free one |
| `./srv is not a server directory (no server.toml)` | wrong `--dir`, or the directory was never made: `graphersal-server init ./srv` |
| `refused: the server directory ... is not private to its owner` | [The directory is refused by the permission check](#the-directory-is-refused-by-the-permission-check) |
| `./srv/mcp.toml: ...` | a broken `mcp.toml` stops the server with the line it points at: fix it, or delete it while stopped (the defaults apply) |
| `the server exited before it was ready` (from `start`) | the last lines of the log follow the message; the whole log is `./srv/logs/server.log` |
| `the server (pid N) did not get ready within 60 s; it keeps running` | a large directory may still be scanning: watch `graphersal-server status --dir ./srv` and the log, or give `start --timeout 300` next time |

Run it in the foreground to see everything at once:

```bash
graphersal-server serve --dir ./srv
```

A broken `database.toml` or Store never stops the server: that database is listed as `failed`
with the reason ([A database is failed](#a-database-is-failed)).

## The port is in use

```text
Error: cannot listen on 127.0.0.1:8484: Address already in use (os error 48)
```

Find what holds the port:

```bash
lsof -nP -iTCP:8484 -sTCP:LISTEN
```

On Linux also:

```bash
ss -ltnp 'sport = :8484'
```

If it is an old graphersal-server, stop it with `graphersal-server stop --dir <its directory>`.
Otherwise use another port, for one start or for good:

```bash
graphersal-server start --dir ./srv --listen 127.0.0.1:8485
```

Or set `listen = "127.0.0.1:8485"` in `server.toml`. Port `0` picks a free port; `server.run`
and the start block name it.

## The server does not stop

`graphersal-server stop` asks the server to stop through its admin API, the same clean stop as
Ctrl+C: the running queries are cancelled, the requests still running get about two seconds,
then every database's Store is closed cleanly, all databases at once (the layers before their
base). The memory of the loaded databases is not freed one graph at a time: the process exits
and the operating system takes it back, so a stop with large databases is quick. What still
takes time is closing a Store itself (its journal synced, and a checkpoint when one is due), and
a database whose load is still running: the stop waits for the load to end.

| Message | Fix |
|---|---|
| `the server (pid N) did not stop within 60 s; it may still be unloading its databases` | wait, then `graphersal-server status --dir ./srv`; look at `./srv/logs/server.log`; give `stop --timeout 300` next time |
| `the server (pid N) could not be asked to stop: ...` (Windows) | Ctrl+C in the server's console, or `taskkill /PID N /F` (a hard stop) |
| `not running` | nothing to stop; a stale `server.run` was removed |

On Unix `stop` sends SIGTERM when the admin API cannot be reached (same clean stop). The last
resort is `kill -9 PID`: no clean unload, but no data loss either: every acknowledged commit is
in the journal, and the next start checks the databases ([A server was killed by
force](#a-server-was-killed-by-force)).

A server run by systemd or launchd: stop it with the service manager (`systemctl stop
graphersal-server`), else it may be restarted ([Running as a Service](guide/service.md)).

## A stale `server.run`

`status` says the server is stopped but reports a stale `server.run`, or a tool finds
`server.run` while nothing runs. The file is left behind by a server that did not stop cleanly
(killed, crashed, power loss). It means nothing without the lock: `server.lock` is held only
by a running server, and the OS releases it when the process ends.

Nothing to do: the next `serve` or `start` overwrites it. To remove it now:

```bash
graphersal-server stop --dir ./srv
```

`stop` on a stopped directory removes a stale `server.run` (holding the lock meanwhile) and
prints `not running`. It never removes `server.open`, so the next start still checks the
databases that were open (or whose verify the last stop cut short). Do not delete `server.run` by hand while a server might run.

## A server was killed by force

A server killed by force (`kill -9`, an OOM kill, a power loss, a crash) leaves its databases'
Stores open. Nothing has to be repaired by hand first:

1. **The lock.** The OS releases `server.lock` with the process; `server.run` (and
   `server.open`) stay behind. `status` reports the stale `server.run` and, under "Last
   unclean shutdown", what the next start will check.
2. **The journal.** Every commit a client got an answer for is in its database's WAL; the next
   open of the Store replays it onto the last snapshot and cuts an interrupted last write (a
   commit in flight at the kill may or may not be there; it was never acknowledged).
3. **The check at the next start.** `serve` (or `start`) finds the stale files, says so in the
   start block (`UNCLEAN SHUTDOWN` and an "Unclean shutdown" section) and the log, records an
   audit event, and checks every database of `server.open`. **The check loads nothing on its own:
   whether a database is loaded is its `auto_load` setting, as at every start.** A database
   without `auto_load` stays unloaded, however it was open before the kill (a server often holds
   many more databases than its memory holds loaded at once; loading all of them after a crash
   would only get the process killed again): its files are verified, and the next load recovers
   it as after any unclean stop. A database with `auto_load` goes through two parts of the
   engine's verify, which reads checksums only (no graph is built; it needs memory for one
   chunk, not for the database): first what **loading it needs** (`GRAPH`, the newest snapshot,
   the WAL after it), then it is loaded **as soon as that first part ended**: the open is the
   recovery (the last snapshot, the WAL replayed, an interrupted last write cut), its report is
   kept, and the database answers reads and writes from then on. If the first part found damage
   the database is still loaded (the engine opens a damaged Store read-only), and the damage is
   reported. The rest of the verify (older snapshots, older WAL, attic, blobs, models) runs
   afterwards **in the background**,
   concurrently with serving, on at most two threads at a time; it takes no lock the queries
   need. It is **incremental**: files an earlier verify of the Store read whole and that are
   unchanged since (the Store's record of verified files, written by every verify of an open
   database, also your own `db verify`) are not read again; new and changed files are, and so is
   the newest WAL segment. The result says how much it read (`incremental`, `files_checked`,
   `files_skipped`). Without such a record it reads every file, which takes long on a big
   database. In `recovery.json`, `GET
   /api/v1/admin/recovery`, `status` and the Databases tab the database shows `verifying` (with
   what the open did already filled in, when it was loaded) until the verify ends, then its result. Each result is
   logged (`unclean shutdown: database 'x' is ok: ...`), audited (`database 'x' checked: ok
   (...)`) and written to `recovery.json`. Without `server.open` (a crash of a server older than
   0.3.0) the open set is unknown and the `auto_load` databases are checked.
   Stopping the server while verifies run cancels them: a verify stops at its next file or
   chunk, the stop waits for that (at once) and closes the Stores cleanly, and the check is
   recorded as `cancelled`. Unloading a database while its verify runs cancels that verify the
   same way. A database whose verify did not finish stays in `server.open` (marked
   `interrupted`; the Store itself closed cleanly), also after an unload and a later clean
   stop: the next start checks it again from the start, like after a kill, and says why (its
   check shows that its verify did not end, the start block says the last server was stopped,
   not killed). It leaves `server.open` when a verify of it ends (that check, or your own `db
   verify NAME`); loading it again does not count. A stop with no verify pending removes
   `server.open` as always. Run `db verify NAME` yourself when you want the deep scrub now: it
   is always a FULL verify (every byte of every file; the incremental check after a crash does
   not find damage inside a file an earlier verify read). A `db verify NAME` of a database the
   check is verifying is refused (busy) until that verify ends.
4. **Damage.** A Store the engine finds damaged at the open opens in maintenance mode and is
   served **read-only** in the state `maintenance` from the start. Damage the background
   verify finds in a database that is already being served, under the damage policy
   `maintenance` (the default), freezes the open Store: from then on the database is **read-only**
   in the state `maintenance` with its damage report, while it stays up (a write in flight
   either finished before or is refused, never half applied). The log, the audit record and the
   check in `recovery.json` (`outcome: damaged`, with a message saying it was found after the
   database was served) name it; `db list`, `db info`, `status`, the Databases tab and the
   Settings tab show the state. Queries read the intact data; writes are refused.
5. **Per database:** `db verify NAME` (or `--all`) scrubs a Store again at any time (exit 1 on
   damage). `db repair NAME [--name NEW]` builds a repaired copy as a NEW database (default
   `NAME-repaired`; the engine's `repair_to`: damaged snapshot chunks rebuilt from older
   snapshots and the WAL, what has no donor reported as lost, elements whose state differs from
   the journal reported as diverged; the copy is verified before it is registered; the damaged
   database is never written). Then either `db swap NAME NEW --yes` (the copy takes the name;
   the damaged one moves to `trash/`; grants, aliases, MCP settings and `database.toml` of the
   name stay) or keep both. A repaired copy starts a new history: older snapshots, marks and
   the store id (so the backup chain) are not carried. Layers and bases are not repaired.
6. **Or a backup.** `db backups NAME` lists the verified backups; `db restore NAME BACKUP`
   (unloaded) or `--name NEW` brings one back: everything after the backup is lost, so prefer a
   lossless repair when the repair report says so.

**In the web UI** the Databases tab shows a "Last unclean shutdown" banner with the check of
each database, but only while it is news: the running server found the unclean shutdown at its
start, the verify still runs, or a database the check found damaged is still in `maintenance`.
After a clean restart an older report whose databases were all ok shows no banner. × hides the
banner for good for that shutdown (the browser keeps the choice); the next unclean shutdown
shows a new one. The report itself stays: `status`, `db info`, the Settings tab ("Damage and
recovery") and `GET /api/v1/admin/recovery` keep showing the last unclean shutdown until the
next one replaces it.

The same routes for scripts: `POST /api/v1/admin/databases/<name>/verify`, `POST
/api/v1/admin/verify`, `POST /api/v1/admin/databases/<name>/repair`, `POST
/api/v1/admin/databases/<name>/swap`, `GET /api/v1/admin/recovery`
([Admin API](reference/admin_api.md#verify-repair-and-swap)).

## A database is in maintenance

`db list` shows the state `maintenance`: the database is loaded **read-only** because its Store
is damaged. Queries read the intact data; writes are refused. `db info` (and the Database
settings tab) show the damage report.

1. Read the report and check the Store again:

   ```bash
   graphersal-server db info acme --dir ./srv
   graphersal-server db verify acme --dir ./srv
   ```

2. Repair a plain database into a NEW one (the damaged one is never written):

   ```bash
   graphersal-server db repair acme --dir ./srv
   ```

   The output says what was rebuilt, what is lost and what diverged. The copy, `acme-repaired`,
   is verified before it is registered.

3. Check the copy, then let it take the name:

   ```bash
   graphersal-server db verify acme-repaired --dir ./srv
   graphersal-server db swap acme acme-repaired --yes --dir ./srv
   ```

   `acme` moves to `trash/`; the copy becomes `acme` with acme's grants, aliases, MCP settings
   and `database.toml`. It is loaded again when acme was loaded. Or keep both and point an alias
   at the copy.

4. Or restore a backup instead ([Restore a database from a
   backup](#restore-a-database-from-a-backup)). A backup loses everything after it; prefer the
   repair when its report shows nothing lost.

Layers and bases are not repaired: restore a backup. A repaired copy starts a new history: older
snapshots, marks and the store id (so the backup chain) are not carried; make a new backup
after the swap.

## A database needs a model

`db list` shows `needs-model` and the model's repository. The database's Store names an
embedding model whose blob neither it nor the server's `models/` holds (typically an import of
a snapshot exported without models). It cannot load until the model is there:

```bash
graphersal-server models add /models/potion-base-8M --dir ./srv
graphersal-server db load acme --dir ./srv
```

`models add` takes a model directory, a `.tar`/`.tar.gz` of one, a `.gsnap` carrying the model,
or the repository name when `models/` already holds it. Every waiting plain database is
resolved at once and becomes `unloaded`. More in [Embedding Models](guide/models.md).

## A database is failed

`db list` shows `failed` with a reason. Its directory, its `database.toml` or its Store could
not be read, or its last load failed. It never stops the server.

- `database.toml` does not parse (an unknown key, a typo in a hand edit): fix the line the reason
  names, then `db load NAME`.
- A query limit in `database.toml` or `server.toml` is invalid: the load fails with the reason;
  fix it and load again.
- The Store cannot be opened: `db verify NAME`, then repair or restore as for [a database in
  maintenance](#a-database-is-in-maintenance).


## 409: changed by someone else

```text
Error: the users and grants changed by someone else since you read them (now revision 3f2a...); nothing was changed
Help: changed by someone else: reload
```

Two people (or a person and a script) changed the same object at once: users and grants,
aliases, a database's settings, or the MCP settings. The later change was refused and nothing
changed. Read the current state again (the web UI does it for you) and repeat the change if it
is still needed. The console reads the current state on every command, so it meets this only
in a race. Details: [Revisions](reference/admin_api.md#revisions-concurrent-changes).

## A new name is refused

```text
Error: invalid name "acme-": a name ends with a lower-case letter or a digit
```

A new database, alias or user name has at most 32 characters (`[a-z0-9._-]`), starts and ends
with a letter or digit, holds no `..` and is no Windows device name (`con`, `nul`, ...). `jobs` is
reserved for databases and aliases. Pick a name that fits ([Names](concepts/concepts.md#names)).

Names made by 0.2.0 or earlier under the older rule keep working: they are served, granted,
aliased and restored under their own name. Only making a NEW name is refused.

`the name 'acme' is taken by a database (databases and aliases share one namespace,
case-insensitive)`: pick another name; `db list` lists the taken ones.

## A database is not loaded

```json
{"type": "https://server.graphersal.dev/docs/reference/errors.html#7503", "title": "Database not loaded", "status": 409, "detail": "database 'acme' is not loaded", "code": 7503, "retryable": false, "help": "load it: POST /api/v1/admin/databases/acme/load", "details": {"name": "acme", "state": "unloaded"}}
```

Requests never load a database implicitly. An admin loads it:

```bash
graphersal-server db load acme --dir ./srv
graphersal-server db auto-load acme on --dir ./srv     # and at every start
```

`it is loading`: `503` (code `7002`), retry in a moment (`Retry-After: 1`). `it failed (...)`: [A database is
failed](#a-database-is-failed). `it needs the embedding model ...`: [A database needs a
model](#a-database-needs-a-model).

## A slow client gets 400 "sent the body too slowly"

A request without credentials (the login; with access control on, any request without a token
or session cookie) has 10 seconds for its whole body, and a login body is at most 4 KiB (`413`).
A client on a very slow link, or one that sends a large anonymous body, is cut off: send a token
(`Authorization: Bearer`) with large or slow requests; authenticated bodies have no total
deadline.

## A user gets 401 or 404

- `401` (code `2501` or `2502`, `details.login: "/"`): no credentials (and no anonymous grant), or a token nobody holds
  (a revoked or replaced token, a typo). Check the token, or give the user a new one: `user token
  NAME`.
- `404` for a database that exists: the user has no grant on it. A database without a grant does
  not exist for that user. Grant it: `user grant NAME DATABASE read`.
- `404` for a database's real name while the alias works: the grant names the alias, and an
  alias grant reaches the database only through the alias ([Grants on
  aliases](guide/access.md#grants-on-aliases)).
- `404` on `/api/v1/admin/...`: the user is not an admin. `user admin NAME on`.
- `409` "the graph is served read-only": a `read` grant, a read-only database or a base.

## Requests through a proxy get 403

Every request is checked by its `Host` (and a browser's `Origin`). Behind a reverse proxy the
public name is not one of the server's own names. Add it, then restart:

```toml
[http]
public_scheme = "https"
allowed_hosts = ["db.example.com"]
```

## A query fails at a limit

- `OptionAboveCeiling`: the query tried to raise or remove a configured limit
  (`g.with("evaluationTimeout", ...)` above the ceiling, or `0`). A query may only lower a
  configured limit. Raise the limit for the database (`db set NAME limit KEY VALUE`, then
  unload and load) or in `server.toml`.
- A `memory.limit` diagnostic: the query, import or write would take the process over its
  memory ceiling (`[limits] memory_limit`) and was rolled back. Look at `graphersal-server status
  --dir ./srv` (memory rows), unload unused databases, or raise the limit and restart.
- A limit change made with `db set` applies at once to the database's new runs (a query already
  running keeps its limits). A hand edit of `database.toml` or `server.toml` applies at the
  database's next load (or the next change through the server).

## An upload is refused with 413

The body is larger than `server.toml`'s `[limits] upload_bytes` (default 4 GiB). Raise it and
restart, or copy the file into the import inbox `./srv/imports/` and import it by name (no size
limit):

```bash
graphersal-server import ./srv --inbox big.gsnap --name big
```

## The last admin cannot be removed

`'admin' is the last admin: no other user with the admin role and a token would be left`. Make
another admin first, then remove, demote or revoke the first:

```bash
graphersal-server user add carol --admin --dir ./srv
graphersal-server user remove admin --dir ./srv
```

## A delete is refused

- the database is loaded: `db unload NAME` first;
- an alias names it: remove or flip the alias first (`db alias remove ALIAS`);
- it is a base that layers name: delete the layers first.

## MCP clients get 503, 404 or lose their session

- `503 "MCP is switched off on this server"`: an admin switched MCP off. `graphersal-server mcp
  on --dir ./srv`. Sessions are kept and go on.
- `404 "MCP is switched off for 'acme'"`: the database is hidden from MCP. `graphersal-server mcp
  db acme on --dir ./srv`.
- `404` on `/mcp` and `/db/<name>/mcp` while the rest works: `server.toml [mcp] enabled =
  false`. Set it to `true` and restart.
- `404` for a session id: the session ended (a new token for its user, the user removed, more than
  `[mcp] max_sessions` sessions, or the same principal opened more than `[mcp]
  max_sessions_per_identity` sessions, default 16: its oldest end first). The client initializes
  again and selects its database again. A client that opens a new session per task and never
  ends it (`DELETE /mcp`) loses its oldest ones this way.
- `401` on `/mcp` without a token: anonymous may use MCP only when `access.toml` grants
  anonymous something. Send a user token (`Authorization: Bearer`), or grant anonymous a
  database (`user grant anonymous DATABASE read`).

More in [MCP](guide/mcp.md).

## An MCP profile is refused, or the agent does not see a tool

- `400 "the MCP profile is not valid: unknown key \"tools.inclde\" (did you mean
  \"tools.include\"?)"`: fix the key the message names (the web UI keeps your form; the JSON view
  shows what is sent). `... not in a file` means the profile names an instructions `file`: use
  `mcp profile set FILE` (it reads the file into the profile) or put the text into
  `instructions.text`.
- `serve` stops with `mcp.toml: databases.<name>.profile: ...`: a hand edit of `mcp.toml` broke a
  profile. Fix the key the message names, or remove the `[databases.<name>.profile...]` tables.
- The agent misses a writing tool the profile names: it may only read (a `read` grant, a
  read-only database or base, MCP read-only). `graphersal-server mcp profile preview NAME --read
  --dir ./srv` shows what a reader gets.
- The agent still shows the old tools: it keeps the list of its session start. Reconnect it (a
  new MCP session); the server serves the new profile from the next request on.
- A saved-query tool is missing on `/mcp`: saved queries are tools of their own only on
  `/db/<name>/mcp`; on `/mcp` the agent runs them with `run_saved_query`.

## `--token` is refused

- `cannot reach the running graphersal-server at ...`: no server runs, or `--server` names
  another address. A token works only through a running server.
- `401`: the token is wrong or was replaced.
- `404` on admin commands: the token's user is not an admin.
- `--server` without a token is a usage error: set `--token-file`, `--token` or
  `GRAPHERSAL_SERVER_TOKEN`.
- `no server holds server.lock`: `server.run` is stale (the server crashed or was killed), and
  its address may belong to another program now, so the token is not sent there. Start the
  server again, or name its address with `--server ADDRESS` when you know it runs there.
- `server.run belongs to the OS user ...`: the run file was not written by the directory's
  owner; its address is not trusted. Name the address with `--server ADDRESS`.
- `warning: a token on the command line is visible to other users`: not an error; use
  `--token-file PATH` (`-` for stdin) or `GRAPHERSAL_SERVER_TOKEN` to keep the token out of
  `ps`.

## Everybody is logged out after a restart

Sessions survive a restart in `sessions/`. A warning at start that a sessions file cannot be read
or parsed means it was damaged: the server starts without those sessions (users sign in again,
MCP clients initialize again) and overwrites the file with the next change. Sessions also end
by `[sessions] lifetime_secs` and `idle_timeout_secs`: by default 30 days after the login and 7
days after the last request (`0` lifts a limit), and a user's 33rd login ends that user's oldest
browser session.

A restored server backup never holds sessions: every user signs in again.

## A backup job was dropped at load

```text
WARN graphersal_server: database 'acme': dropped the backup job 'nightly': it writes '/mnt/old' outside the backup root (...); define it again with a path inside the root (server.toml [jobs] backup_root)
```

A stored backup job of a database (imported, restored or cloned from elsewhere, or after the
backup root moved) wrote outside `server.toml`'s `[jobs] backup_root`. It was removed from the
database's catalog before the database was served. Define it again in the database's
playground (Jobs panel) with a path relative to the backup root ([Backup
jobs](guide/backups.md#backup-jobs)). For a database you are about to import, `import ...
--rebase-jobs` keeps such backup jobs by moving them under the backup root ([Jobs from an
imported store](guide/backups.md#jobs-from-an-imported-store)); for one imported already,
`db delete` it before its first load and import it again with `--rebase-jobs`.

## The load log says no model is the default

```text
INFO graphersal_server: database 'kb': the store .../databases/kb/store holds embedding models but none is the default; effect: embed() without a model name uses hash-ngram/1; ...; or make one the default (it may stay loaded): graphersal-server models default kb <repo> --dir <server directory> (or Default model... on the Databases tab)
```

The database's Store holds embedding models, but none is its default, so `embed(text)` and text
queries without a model name use `hash-ngram/1`, not the model. Make one the default (the
database may stay loaded; its next queries use it):

```bash
graphersal-server models default kb org/model --dir ./srv
```

Or in the web UI: Databases tab, the row's "…" menu, "Default model…" ([The default
model](guide/models.md#the-default-model)). A layer takes its base's default; a read-only
database needs read-only off for the change.

## A database has no embedding model

`models default` (or "Default model…") answers:

```text
Error: 'kb': its Store holds no embedding model at all (asked for 'org/model')
```

The model is in the server's shared models (`models list`) but not in the database's own Store.
Give it to the database, as its default (it may stay loaded):

```bash
graphersal-server models attach kb org/model --default --dir ./srv
```

Or in the web UI: Databases tab, the row's "…" menu, "Add model…" ([Give a database a
model](guide/models.md#give-a-database-a-model)). When `models attach` answers "the server's
shared models hold no model 'org/model'", add the model first (`models add` or `models
download`, [Add a model](guide/models.md#add-a-model)); the help lists the ones they hold.

## Model blobs are copied, not linked

A `link_warning` in a model's or database's row, and a warning in the log: the file system
refuses hard links (another file system, FAT/exFAT, most SMB shares, FUSE mounts), so the model
blob was copied. Correct, but no disk saving. Keep `models/` and `databases/` on one file system
that supports hard links.

## Keep a log of a foreground server

`serve` logs to stderr. Keep it, with every audit line:

```bash
RUST_LOG=warn,graphersal_server::audit=info graphersal-server serve --dir ./srv 2>> ./srv/logs/serve.log
```

A server run by `start` already logs to `./srv/logs/server.log`. Nothing rotates the log:
truncate or rotate it while the server is stopped (or use `copytruncate`).
