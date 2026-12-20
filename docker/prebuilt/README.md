# graphersal-server image from a ready binary

The repository's [`Dockerfile`](../../Dockerfile) compiles graphersal-server from source. This
Dockerfile does not: it builds the same image from a Linux binary that exists already, the
`linux-x86_64` binary of a [GitHub release](https://github.com/graphersal/graphersal-server/releases).
A build takes seconds instead of minutes and needs no Rust toolchain, no BuildKit cache and no
memory for a linker.

The image is the one of the main Dockerfile: Alpine (the same base), the non-root user
`graphersal` (uid and gid 65532), the server directory as the volume `/data`, port `8484`, the
same entry point (it runs `init` on an empty `/data`, or waits for the initialization in the
browser with `--init-in-browser` or `GRAPHERSAL_SERVER_INIT_IN_BROWSER=1`, then `serve`), the
same `HEALTHCHECK` on `/readyz`, `STOPSIGNAL SIGTERM`. How to use the running container (the
first admin token, bind mounts, a TLS proxy, backups, health checks): the book page
[Running in Docker](../../book/src/guide/docker.md).

No image is published. You build it yourself, on the machine that runs it.

## Differences from the main Dockerfile

- No build from source: no `rust` stage, no `LTO`, `LIBC` or `ALLOCATOR` build arguments. The
  binary is what the release built: static musl with the mimalloc allocator.
- x86_64 only. The image is `linux/amd64`; on an ARM host (Apple silicon) Docker runs it under
  emulation (see [Apple silicon](#apple-silicon)). There is no `linux-aarch64` variant yet.
- The binary comes from outside the repository: from the build context or from GitHub.

## Build

Both modes use the **repository root** as the build context, because the entry point
(`docker/entrypoint.sh`) is taken from it. `docker/prebuilt/Dockerfile.dockerignore` limits the
context to that file, the licence files and `bin/graphersal-server`.

### From GitHub (`SOURCE=github`)

The build downloads `graphersal-server-v<VERSION>-linux-x86_64.tar.gz` and the release's
`SHA256SUMS` from
`https://github.com/graphersal/graphersal-server/releases/download/v<VERSION>/` in a throwaway
stage, and unpacks it there. `VERSION` is required, without a leading `v`:

```bash
docker build -f docker/prebuilt/Dockerfile --build-arg SOURCE=github --build-arg VERSION=0.5.0 \
  -t graphersal-server:0.5.0 .
```

The Dockerfile never guesses a "latest" version: that would make the same command build
different images on different days. To use the newest release, look its version up and pass it:

```bash
VERSION=$(curl -fsSLI -o /dev/null -w '%{url_effective}' \
  https://github.com/graphersal/graphersal-server/releases/latest | sed 's|.*/tag/v||')
echo "$VERSION"
docker build -f docker/prebuilt/Dockerfile --build-arg SOURCE=github --build-arg VERSION="$VERSION" \
  -t "graphersal-server:$VERSION" -t graphersal-server:latest .
```

The releases API gives the same answer:
`curl -fsSL https://api.github.com/repos/graphersal/graphersal-server/releases/latest | sed -n 's/.*"tag_name": *"v\([^"]*\)".*/\1/p'`
(`latest` is the newest published release; a draft or a pre-release is not counted).

Besides the download, the image takes `docker/entrypoint.sh` and the licence files from your
checkout, so check out the tag of `VERSION` for an image identical to that release's Docker
setup.

### From a binary you have (`SOURCE=context`, the default)

Put the binary at `bin/graphersal-server` in the repository root (`/bin/` is git-ignored), for
example extracted from the release archive you downloaded and checked yourself:

```bash
mkdir -p bin
tar -xzf graphersal-server-v0.5.0-linux-x86_64.tar.gz --strip-components=1 \
  -C bin graphersal-server-v0.5.0-linux-x86_64/graphersal-server
docker build -f docker/prebuilt/Dockerfile -t graphersal-server .
```

This mode checks nothing about where the file came from: it is your binary. A `VERSION` build
argument is optional here and makes the build fail when the binary reports another version.

### What the build checks

- **The checksum** (`SOURCE=github`). The line for the archive in the release's `SHA256SUMS` is
  checked with `sha256sum -c`. The build fails when the digest differs, when `SHA256SUMS` has no
  line (or more than one) for the archive, or when a download fails: there is no way to turn it
  off. The guarantee is exactly that of the release's own `SHA256SUMS` (the installers check the
  same file): the archive is the one the release lists, not that the release is trustworthy.
  `SHA256SUMS` is fetched from the same place as the archive, over HTTPS. The release
  archives also carry build provenance attestations, which you can check outside the build
  with `gh attestation verify`.
- **The binary runs on the image's runtime.** After it is copied in, the build runs
  `graphersal-server --version` on the Alpine runtime and prints it. A binary of another
  architecture or C library fails the build there. With `VERSION` given, the output must start
  with `graphersal-server <VERSION>`; the released binary prints
  `graphersal-server 0.5.0 (allocator: mimalloc)`.

## Run it

The image runs as uid 65532, which must own the mounted directory, and the server refuses a
directory that is not private to it (`0700`). Create a data directory for it and mount it:

```bash
sudo install -d -o 65532 -g 65532 -m 700 data
docker run -d --name gsrv -p 127.0.0.1:8484:8484 -v "$PWD/data:/data" graphersal-server:0.5.0
docker logs gsrv                       # the first admin token, shown ONCE
```

(Or `docker volume create` and `-v gsrv-data:/data`: a named volume needs no `install`.)

On an empty `/data` the entry point runs `graphersal-server init` and prints the first admin
token into the container log. To keep the token out of the log, initialize in the browser:

```bash
docker run -d --name gsrv -p 127.0.0.1:8484:8484 -v "$PWD/data:/data" \
  graphersal-server:0.5.0 --init-in-browser
```

(or `-e GRAPHERSAL_SERVER_INIT_IN_BROWSER=1`). `/readyz` answers `200` with
`"initialized": false`; open <http://127.0.0.1:8484/>, press "Initialize" and copy the token
shown there. See [Initialize in the
browser](../../book/src/guide/docker.md#initialize-in-the-browser-kubernetes).

The version of the image's binary (the entry point passes plain options to `serve`, so name the
program):

```bash
docker run --rm --entrypoint graphersal-server graphersal-server:0.5.0 --version
```

## Upgrade

The data stays in the mounted directory. Build the image of the new version and replace the
container:

```bash
docker build -f docker/prebuilt/Dockerfile --build-arg SOURCE=github --build-arg VERSION=0.5.3 \
  -t graphersal-server:0.5.3 .
docker stop gsrv && docker rm gsrv
docker run -d --name gsrv -p 127.0.0.1:8484:8484 -v "$PWD/data:/data" graphersal-server:0.5.3
```

Read the [release notes](../../book/src/release_notes/index.md) of the new version first, and
back up the server before an upgrade ([Upgrades](../../book/src/guide/docker.md#upgrades)).

## Apple silicon

The image is `linux/amd64`: a build and a run on an ARM host work through Docker's emulation,
slower than native. Docker Desktop's Rosetta emulation writes a cache directory
`.cache/rosetta` into the image user's home, which is `/data`; the server then finds `/data` not
empty and not a server directory. Give the container another home on such a host:
`docker run -e HOME=/tmp ...`. An x86_64 host needs nothing of this.
