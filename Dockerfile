# syntax=docker/dockerfile:1.7
#
# graphersal-server as a container image: by default a static musl binary with mimalloc (the
# build of the Linux release binaries of .github/workflows/release.yml: profile `dist`,
# `--locked`, `--features mimalloc`; thin LTO unless --build-arg LTO=fat) on Alpine (a shell for
# the entry point, busybox wget for the health check), as the non-root user `graphersal`
# (uid/gid 65532). No image is published; build it from a checkout.
#
#   docker build -t graphersal-server .
#   docker run -d --name gsrv -p 127.0.0.1:8484:8484 -v gsrv-data:/data graphersal-server
#   docker logs gsrv          # the first start prints the first admin token ONCE
#
# /data is the server directory (a volume). On the first start (an empty /data) the entry point
# runs `graphersal-server init /data`, then always `serve --dir /data --listen 0.0.0.0:8484`.
# Book: "Running in Docker" (book/src/guide/docker.md): bind mounts and the owner check, the
# token, a TLS proxy (`allowed_hosts`, `public_scheme`), upgrades, backups.
#
# Variants (build arguments; the default is the static musl binary with mimalloc, the build of
# the Linux release binaries; musl's own malloc serves concurrent requests about four times
# slower):
#
#   --build-arg LIBC=musl|glibc               musl: static binary on Alpine (default);
#                                            glibc: dynamically linked, on Debian slim
#   --build-arg ALLOCATOR=mimalloc|system|jemalloc
#                                            the binary's global allocator (cargo feature of the
#                                            same name; mimalloc = default; system = the C
#                                            library's malloc)
#
#   docker build --build-arg LIBC=glibc --build-arg ALLOCATOR=system -t graphersal-server .
#
# `graphersal-server --version` names a feature allocator (mimalloc, jemalloc), the start block
# and GET /api/v1/admin/server name allocator and C library; the image carries them as the labels
# dev.graphersal.server.libc and dev.graphersal.server.allocator. Book: "Running in Docker",
# section "Allocator variants" (the allocators' memory knobs too).
#
# The base image versions are examples: bump them (RUST_VERSION at least the MSRV 1.88) when you
# build.

ARG RUST_VERSION=1.88
ARG ALPINE_VERSION=3.22
ARG DEBIAN_VERSION=bookworm
ARG LIBC=musl
ARG ALLOCATOR=mimalloc

# --- toolchains: musl (static by default on Alpine) or glibc (Debian) -------------------------
FROM rust:${RUST_VERSION}-alpine${ALPINE_VERSION} AS toolchain-musl
ARG ALLOCATOR
# ring (SHA-256, random tokens) compiles C code; jemalloc's build also runs `make`.
RUN apk add --no-cache musl-dev \
    && if [ "$ALLOCATOR" = jemalloc ]; then apk add --no-cache make; fi

FROM rust:${RUST_VERSION}-slim-${DEBIAN_VERSION} AS toolchain-glibc
ARG ALLOCATOR
# The slim image has gcc and the C library headers (ring, mimalloc); jemalloc's build also runs
# `make`.
RUN if [ "$ALLOCATOR" = jemalloc ]; then \
        apt-get update && apt-get install -y --no-install-recommends make \
        && rm -rf /var/lib/apt/lists/*; \
    fi

# --- build -----------------------------------------------------------------------------------
FROM toolchain-${LIBC} AS build
ARG LIBC
ARG ALLOCATOR
WORKDIR /src
# The release binaries link with fat LTO, which needs more memory than a default Docker Desktop
# VM may give; thin LTO builds in less and runs within a few percent of it.
# `--build-arg LTO=fat` builds exactly the release binary.
ARG LTO=thin
ENV CARGO_PROFILE_DIST_LTO=${LTO}
COPY . .
# The registry, git checkouts and the target directory live in BuildKit cache mounts: a source
# change rebuilds only this crate, and no build artefact lands in an image layer. One target
# cache per C library (their toolchains differ).
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,target=/src/target,id=graphersal-server-target-${LIBC} \
    case "$ALLOCATOR" in \
        system) features="" ;; \
        mimalloc | jemalloc) features="--features $ALLOCATOR" ;; \
        *) echo "ALLOCATOR=$ALLOCATOR: expected system, mimalloc or jemalloc" >&2; exit 1 ;; \
    esac \
    && cargo build --locked --profile dist --bin graphersal-server $features \
    && install -D -m 0755 target/dist/graphersal-server /out/graphersal-server

# --- runtime bases: the image's user `graphersal` (uid/gid 65532) and its private /data -------
# The server's OS user owns the server directory: the directory-owner check refuses a /data
# owned by another user or open to group or others. /data is made 0700 for it, so a new named
# volume mounted there starts empty, owned by it and private.
FROM alpine:${ALPINE_VERSION} AS runtime-musl
RUN addgroup -S -g 65532 graphersal \
    && adduser -S -D -H -h /data -s /sbin/nologin -u 65532 -G graphersal graphersal \
    && install -d -m 0700 -o graphersal -g graphersal /data

# The glibc binary links the C library dynamically: a Debian of the build stage's release.
# wget for the health check (Alpine's busybox has it).
FROM debian:${DEBIAN_VERSION}-slim AS runtime-glibc
RUN apt-get update && apt-get install -y --no-install-recommends wget \
    && rm -rf /var/lib/apt/lists/* \
    && groupadd --system --gid 65532 graphersal \
    && useradd --system --uid 65532 --gid graphersal --home-dir /data --no-create-home \
        --shell /usr/sbin/nologin graphersal \
    && install -d -m 0700 -o graphersal -g graphersal /data

# --- runtime ---------------------------------------------------------------------------------
FROM runtime-${LIBC}
ARG LIBC
ARG ALLOCATOR
LABEL org.opencontainers.image.title="graphersal-server" \
      org.opencontainers.image.description="EXPERIMENTAL server for many Graphersal graph databases in one server directory, over HTTP, with a web UI and MCP" \
      org.opencontainers.image.source="https://github.com/graphersal/graphersal-server" \
      org.opencontainers.image.url="https://github.com/graphersal/graphersal-server" \
      org.opencontainers.image.documentation="https://github.com/graphersal/graphersal-server/blob/main/book/src/guide/docker.md" \
      org.opencontainers.image.licenses="Apache-2.0" \
      dev.graphersal.server.libc="${LIBC}" \
      dev.graphersal.server.allocator="${ALLOCATOR}"
COPY --from=build /out/graphersal-server /usr/local/bin/graphersal-server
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
