#!/bin/bash
# Builds the site of server.graphersal.dev into target/site/: the promo page (site/) at the root
# and the book (book/, `mdbook build`) under docs/.
#
#   deploy/build-site.sh
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
out="$root/target/site"

command -v mdbook >/dev/null || { echo "build-site: mdbook is not installed" >&2; exit 1; }
rm -rf "$out"
mkdir -p "$out"
cp -R "$root/site/." "$out/"
mdbook build "$root/book" --dest-dir "$out/docs"
echo "built $out (promo page + docs/)"
