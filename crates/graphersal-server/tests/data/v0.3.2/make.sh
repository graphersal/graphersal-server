#!/bin/sh
# Regenerates the golden fixture of a server directory written by graphersal-server 0.3.2
# (server directory format 1: no `format` key in server.toml), for the directory format tests
# (crates/graphersal-server/tests/dir_format_tests.rs). See README.md beside it.
#
#   usage: make.sh <path to a graphersal-server 0.3.2 binary> [<output dir, default: srv beside this script>]
#          make.sh <path to a graphersal-server 0.3.2 binary> --archive [<output dir>]
#
# Run BY HAND only (never by tests or CI). It downloads nothing: build the binary from the
# release tag in a separate checkout, for example
#   git worktree add --detach /tmp/v032 v0.3.2 && (cd /tmp/v032 && cargo build --locked -p graphersal-server)
#   -> /tmp/v032/target/debug/graphersal-server
# Writes the server directory into the output dir and the list of its empty directories into
# empty-dirs.txt beside it, then server-backup.zip beside it: the server backup WITHOUT
# databases that 0.3.2 writes of that directory. With --archive only server-backup.zip is
# written, from the server directory already in the output dir. The tests pin what is written
# below: regenerate only on purpose.
set -eu
VERSION=0.3.2
BIN=${1:?usage: make.sh <graphersal-server 0.3.2 binary> [--archive] [<out dir>]}
shift
ARCHIVE_ONLY=
if [ "${1:-}" = "--archive" ]; then
  ARCHIVE_ONLY=1
  shift
fi
HERE=$(cd "$(dirname "$0")" && pwd)
OUT=${1:-$HERE/srv}
"$BIN" --version | grep -q "^graphersal-server $VERSION\$" \
  || { echo "not a $VERSION binary: $BIN" >&2; exit 2; }

SCRATCH=$(mktemp -d)
trap 'rm -rf "$SCRATCH"' EXIT

# The server backup without databases of the server directory in $OUT, written by 0.3.2 from
# a copy (with the empty directories git does not keep, owner-only modes) into
# server-backup.zip beside it.
archive() {
  COPY=$SCRATCH/copy
  rm -rf "$COPY"
  cp -R "$OUT" "$COPY"
  while IFS= read -r rel; do
    if [ -n "$rel" ]; then mkdir -p "$COPY/$rel"; fi
  done < "$(dirname "$OUT")/empty-dirs.txt"
  find "$COPY" -type d -exec chmod 700 {} +
  find "$COPY" -type f -exec chmod 600 {} +
  ZIP=$(dirname "$OUT")/server-backup.zip
  rm -f "$ZIP"
  "$BIN" backup --dir "$COPY" --out "$ZIP" > /dev/null
  echo "server backup written to $ZIP ($(wc -c < "$ZIP" | tr -d ' ') bytes)"
}

if [ -n "$ARCHIVE_ONLY" ]; then
  archive
  exit 0
fi
DIR=$SCRATCH/srv
run() { "$BIN" "$@" --dir "$DIR" > /dev/null; }

# init prints the first admin's token on stderr: not kept (its hash is in access.toml).
"$BIN" init "$DIR" 2> /dev/null > /dev/null
# server.toml: a server-wide query limit and a default durability.
run config set limits.query.timeout_ms 30000
run config set defaults.durability os
# MCP: switched on and offering new names (so the names below get exposed entries).
run mcp on
run mcp expose-new on
# A plain database with its own settings, a base with a layer over it, an alias.
run db create plain --description "a plain database of the 0.3.2 fixture" --auto-load
run db set plain limit max_operations 1000000
run db set plain durability interval-100
run db create frozen --description "becomes a base"
run db promote frozen
run db create over --base frozen --description "a layer over the base frozen"
run db alias set current plain
# A user with a read grant on the alias, and one on a database.
run user add alice
run user grant alice current read
run user grant alice over write
# One database read-only to MCP, one hidden from it.
run mcp db plain read-only on
run mcp db frozen off

# Only what is meaningful at rest: no lock, run file, log, sessions (none were opened).
rm -f "$DIR/server.lock" "$DIR/server.run" "$DIR/server.open"
rm -rf "$DIR/logs" "$DIR/sessions" "$DIR/tmp" "$DIR/trash"
find "$DIR" -name LOCK -type f -delete
# git keeps no empty directory (a Store's empty WAL directory among them): they are listed in
# empty-dirs.txt beside the fixture, and the tests make them again in their copy.
(cd "$DIR" && find . -mindepth 1 -type d -empty | sed 's|^\./||' | LC_ALL=C sort) \
  > "$SCRATCH/empty-dirs.txt"

rm -rf "$OUT"
mkdir -p "$OUT"
cp -R "$DIR/." "$OUT/"
find "$OUT" -type d -empty -delete
cp "$SCRATCH/empty-dirs.txt" "$(dirname "$OUT")/empty-dirs.txt"
echo "fixture written to $OUT ($(du -sk "$OUT" | cut -f1) KiB)"
archive
