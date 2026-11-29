#!/bin/bash
# Uploads target/site/ (deploy/build-site.sh) to the web server of server.graphersal.dev.
#
#   deploy/deploy.sh [ssh-host]        default host: graphersal-web (an alias in ~/.ssh/config
#                                      for the web server's `deploy` user)
#
# The book goes up first, then the promo page that links into it. Files are compared by content
# (--checksum) and keep their server time when unchanged, so their ETag stays and browsers
# revalidate them with a 304.
set -euo pipefail

host=${1:-graphersal-web}
root=$(cd "$(dirname "$0")/.." && pwd)
site="$root/target/site"
web=/var/www/graphersal/server

[ -f "$site/index.html" ] && [ -f "$site/docs/index.html" ] \
  || { echo "deploy: run deploy/build-site.sh first" >&2; exit 1; }
sync=(rsync -rlzcO)   # recursive, links, compress, by checksum, no dir times (openrsync too)

"${sync[@]}" --delete "$site/docs/" "$host:$web/docs/"
"${sync[@]}" --delete --exclude '/docs/' "$site/" "$host:$web/"
echo "deployed the promo page and the book to $host:$web"
