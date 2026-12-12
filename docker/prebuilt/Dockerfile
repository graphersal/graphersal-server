# syntax=docker/dockerfile:1.7
#
# graphersal-server as a container image built from a READY Linux binary: nothing is compiled.
# The result is the image of the repository's Dockerfile (same Alpine runtime, user
# `graphersal` uid/gid 65532, `/data` volume, port 8484, entry point, health check), with the
# static musl x86_64 binary of a GitHub release inside instead of one built from source.
# x86_64 only: the image is `linux/amd64` (on an ARM host Docker runs it under emulation).
# No image is published. Details: docker/prebuilt/README.md.
#
# Build with the repository root as the context (the entry point comes from there):
#
#   # SOURCE=context (default): the binary you already have, at bin/graphersal-server
#   mkdir -p bin && tar -xzf graphersal-server-v0.5.0-linux-x86_64.tar.gz --strip-components=1 \
#       -C bin graphersal-server-v0.5.0-linux-x86_64/graphersal-server
#   docker build -f docker/prebuilt/Dockerfile -t graphersal-server .
#
#   # SOURCE=github: download that release's archive and verify it against its SHA256SUMS
#   docker build -f docker/prebuilt/Dockerfile --build-arg SOURCE=github --build-arg VERSION=0.5.0 \
#       -t graphersal-server:0.5.0 .
#
# VERSION (no leading `v`) is required for SOURCE=github; with SOURCE=context it is optional and,
# when given, the binary's `--version` must name it (the build fails otherwise).

ARG ALPINE_VERSION=3.22
ARG SOURCE=context
ARG VERSION=

# --- SOURCE=github: the release archive, checked against SHA256SUMS ----------------------------
# A throwaway stage; it runs on the build machine's own architecture (it only downloads and
# unpacks). BuildKit builds only the stage that `binary` names.
FROM --platform=$BUILDPLATFORM alpine:${ALPINE_VERSION} AS fetch-github
ARG VERSION
WORKDIR /dl
RUN set -eu; \
    if [ -z "$VERSION" ]; then \
        echo "SOURCE=github needs --build-arg VERSION=<version> (for example 0.5.0)" >&2; exit 1; \
    fi; \
    case "$VERSION" in \
        v*) echo "VERSION=$VERSION: give it without the leading v" >&2; exit 1 ;; \
        *[!0-9A-Za-z.+-]*) echo "VERSION=$VERSION: not a version" >&2; exit 1 ;; \
    esac; \
    asset="graphersal-server-v${VERSION}-linux-x86_64.tar.gz"; \
    base="https://github.com/graphersal/graphersal-server/releases/download/v${VERSION}"; \
    wget -q -O SHA256SUMS "$base/SHA256SUMS"; \
    wget -q -O "$asset" "$base/$asset"; \
    awk -v f="$asset" '$2 == f' SHA256SUMS > asset.sha256; \
    if [ "$(wc -l < asset.sha256)" -ne 1 ]; then \
        echo "SHA256SUMS has no single line for $asset: refusing to build" >&2; exit 1; \
    fi; \
    sha256sum -c asset.sha256; \
    mkdir /out; \
    tar -xzf "$asset" -C /dl "graphersal-server-v${VERSION}-linux-x86_64/graphersal-server"; \
    install -m 0755 "graphersal-server-v${VERSION}-linux-x86_64/graphersal-server" /out/graphersal-server

# --- SOURCE=context: bin/graphersal-server of the build context --------------------------------
FROM scratch AS fetch-context
COPY bin/graphersal-server /out/graphersal-server

FROM fetch-${SOURCE} AS binary

# --- runtime: as the main Dockerfile's `runtime-musl` stage ------------------------------------
# The server's OS user owns the server directory: the directory-owner check refuses a /data
# owned by another user or open to group or others. /data is made 0700 for it, so a new named
# volume mounted there starts empty, owned by it and private.
FROM --platform=linux/amd64 alpine:${ALPINE_VERSION}
ARG SOURCE
ARG VERSION
RUN addgroup -S -g 65532 graphersal \
    && adduser -S -D -H -h /data -s /sbin/nologin -u 65532 -G graphersal graphersal \
    && install -d -m 0700 -o graphersal -g graphersal /data
LABEL org.opencontainers.image.title="graphersal-server" \
      org.opencontainers.image.description="Server for many Graphersal graph databases in one server directory, over HTTP, with a web UI and MCP" \
      org.opencontainers.image.source="https://github.com/graphersal/graphersal-server" \
      org.opencontainers.image.url="https://github.com/graphersal/graphersal-server" \
      org.opencontainers.image.documentation="https://github.com/graphersal/graphersal-server/blob/main/book/src/guide/docker.md" \
      org.opencontainers.image.licenses="Apache-2.0" \
      dev.graphersal.server.libc="musl" \
      dev.graphersal.server.binary-source="${SOURCE}"
COPY --from=binary --chmod=0755 /out/graphersal-server /usr/local/bin/graphersal-server
# The binary must run on this runtime (a wrong architecture or libc fails the build here) and,
# when VERSION is given, be that version.
RUN set -eu; \
    out=$(/usr/local/bin/graphersal-server --version); \
    echo "$out"; \
    if [ -n "$VERSION" ]; then \
        case "$out" in \
            "graphersal-server $VERSION" | "graphersal-server $VERSION "*) ;; \
            *) echo "the binary says '$out', not 'graphersal-server $VERSION'" >&2; exit 1 ;; \
        esac; \
    fi
COPY docker/entrypoint.sh /usr/local/bin/docker-entrypoint
COPY LICENSE-APACHE NOTICE /usr/share/doc/graphersal-server/
USER 65532:65532
ENV GRAPHERSAL_SERVER_DIR=/data \
    GRAPHERSAL_SERVER_PORT=8484
VOLUME ["/data"]
EXPOSE 8484
# The server stops cleanly on SIGTERM (it is PID 1: the entry point execs it): databases are
# closed, server.run removed.
STOPSIGNAL SIGTERM
# Readiness: /readyz answers 200 once the server serves (auto-loaded databases loading in the
# background do not hold it back); probes are exempt from the Host/Origin checks.
HEALTHCHECK --interval=10s --timeout=3s --start-period=30s --retries=3 \
    CMD wget -q -O /dev/null "http://127.0.0.1:${GRAPHERSAL_SERVER_PORT}/readyz" || exit 1
ENTRYPOINT ["/usr/local/bin/docker-entrypoint"]
