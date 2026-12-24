# Requara server → ghcr.io/<owner>/<repo>:<version>, e.g. ghcr.io/anilcharles/requara:0.1.1
# Build context: server/
#
#   docker build -t requara:dev --build-context branding=../branding .
#
# One image, one server: it serves the API, sign-in, mock servers and the web
# UI from the same origin. The default target (requara, the last stage) is the
# Rust server (api/rust) on a slim Debian base. It runs two other programs:
# pg_dump, which backs the database up before a migration
# (REQUARA_BACKUP_METHOD=file), and spec-tools, a small Go helper that lints and
# compares OpenAPI documents and handles SAML.
#
# The Go server builds from the same file as a second target. It is the
# fallback for one release (#788), published as <version>-go, and goes away
# after it (#790):
#   docker build --target requara-go -t requara-go:dev --build-context branding=../branding .
# It has the same base, user, paths, env and entrypoint; only /requara differs.
#
# Downloaded packages and compiled packages go into BuildKit cache mounts.
# A builder that keeps its state (CI's, or your own machine's) then fetches
# and compiles only what changed. Cache mounts never end up in the image.

# 1. Build the React UI. The output is plain files, so build it once on the
#    runner's own architecture. Debian rather than Alpine: musl's resolver
#    gives up (EAI_AGAIN) behind some VM DNS forwarders, such as colima's on
#    the self-hosted runner, and npm ci then crashes.
FROM --platform=$BUILDPLATFORM node:22-slim AS web
WORKDIR /web
COPY web/package.json web/package-lock.json ./
RUN --mount=type=cache,target=/root/.npm npm ci --no-audit --no-fund
COPY web/ .
# The sign-in logos live once, in the repo's branding/ (shared with the desktop). The CI and release builds pass
# that folder as the named context "branding". The web sources import them as ../../../../branding/provider-logos,
# which from /web/src/... resolves to /branding/provider-logos here.
COPY --from=branding provider-logos /branding/provider-logos
RUN npm run build

# 2. Build the Go programs, cross-compiling for the target platform: the
#    fallback server and spec-tools.
FROM --platform=$BUILDPLATFORM golang:1.26 AS api
ARG TARGETOS TARGETARCH
WORKDIR /src
COPY api/go.mod api/go.sum ./
RUN --mount=type=cache,target=/go/pkg/mod go mod download
COPY api/ .
ARG VERSION=dev
RUN --mount=type=cache,target=/go/pkg/mod --mount=type=cache,target=/root/.cache/go-build \
    CGO_ENABLED=0 GOOS=$TARGETOS GOARCH=$TARGETARCH go build -trimpath \
      -ldflags "-s -w -X github.com/anilcharles/requara/server/api/internal/api.Version=${VERSION}" \
      -o /out/requara ./cmd/requara
# The OpenAPI lint and diff (vacuum, oasdiff) and SAML helper the Rust server
# runs as a child process; the Go server has the same code built in.
RUN --mount=type=cache,target=/go/pkg/mod --mount=type=cache,target=/root/.cache/go-build \
    CGO_ENABLED=0 GOOS=$TARGETOS GOARCH=$TARGETARCH go build -trimpath \
      -ldflags "-s -w" -o /out/spec-tools ./cmd/spec-tools

# 3. The personal workspace's engine, which the web app runs in the browser as
#    WebAssembly: the server's own code (api/rust/browser), and the OpenAPI lint
#    and diff in Go (cmd/spec-wasm), which download only when they are used.
FROM --platform=$BUILDPLATFORM rust:1.100-slim-bookworm AS engine
RUN rustup target add wasm32-unknown-unknown
WORKDIR /src
# As in step 3b: rust/engine embeds qjs.wasm.
COPY api/internal/sandbox/qjs.wasm ./internal/sandbox/qjs.wasm
COPY api/rust ./rust
WORKDIR /src/rust
ARG CARGO_BUILD_JOBS
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/rust/target,id=engine-target,sharing=locked \
    set -eux; \
    cargo build --locked --profile browser -p requara-browser --target wasm32-unknown-unknown; \
    mkdir -p /out/core; \
    cp target/wasm32-unknown-unknown/browser/requara_browser.wasm /out/core/requara-core.wasm; \
    gzip -9 -k /out/core/requara-core.wasm

FROM --platform=$BUILDPLATFORM golang:1.26 AS checks
WORKDIR /src
COPY api/go.mod api/go.sum ./
RUN --mount=type=cache,target=/go/pkg/mod go mod download
COPY api/ .
RUN --mount=type=cache,target=/go/pkg/mod --mount=type=cache,target=/root/.cache/go-build \
    mkdir -p /out/core \
 && GOOS=js GOARCH=wasm go build -trimpath -ldflags "-s -w" -o /out/core/requara-checks.wasm ./cmd/spec-wasm \
 && cp "$(go env GOROOT)/lib/wasm/wasm_exec.js" /out/core/ \
 && gzip -9 -k /out/core/requara-checks.wasm

# 3b. The Rust server (server/api/rust), cross-compiled for the target
#     platform like the Go one: the build runs on the runner's architecture and
#     links with Debian's cross gcc when the target differs. bookworm, the same
#     Debian as the image, so the binary needs no newer glibc than it has.
#     build.rs embeds ../internal/db/migrations, so they keep that layout.
FROM --platform=$BUILDPLATFORM rust:1.100-slim-bookworm AS api-rs
ARG TARGETARCH
RUN set -eux; \
    case "$TARGETARCH" in \
      amd64) triple=x86_64-unknown-linux-gnu; gnu=x86_64-linux-gnu; deb=amd64 ;; \
      arm64) triple=aarch64-unknown-linux-gnu; gnu=aarch64-linux-gnu; deb=arm64 ;; \
      *) echo "unsupported TARGETARCH $TARGETARCH" >&2; exit 1 ;; \
    esac; \
    echo "$triple" > /rust-target; \
    if [ "$deb" != "$(dpkg --print-architecture)" ]; then \
      apt-get update; \
      apt-get install -y --no-install-recommends "gcc-$gnu" "libc6-dev-$deb-cross"; \
      rm -rf /var/lib/apt/lists/*; \
      rustup target add "$triple"; \
      upper=$(echo "$triple" | tr 'a-z-' 'A-Z_'); lower=$(echo "$triple" | tr '-' '_'); \
      { echo "export CARGO_TARGET_${upper}_LINKER=$gnu-gcc"; echo "export CC_${lower}=$gnu-gcc"; } > /rust-env; \
    else \
      : > /rust-env; \
    fi
WORKDIR /src
COPY api/internal/db/migrations ./internal/db/migrations
# qjs.wasm is embedded by include_bytes! at ../../../internal/sandbox/qjs.wasm (from rust/engine/src/sandbox).
COPY api/internal/sandbox/qjs.wasm ./internal/sandbox/qjs.wasm
COPY api/rust ./rust
WORKDIR /src/rust
# The version GET /api/version reports, as in the Go build above.
ARG VERSION=dev
# Optional: fewer compile jobs on a small or busy builder (--build-arg CARGO_BUILD_JOBS=2).
ARG CARGO_BUILD_JOBS
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/rust/target,sharing=locked \
    set -eux; . /rust-env; triple=$(cat /rust-target); \
    REQUARA_VERSION="$VERSION" CARGO_PROFILE_RELEASE_STRIP=symbols cargo build --release --locked --target "$triple"; \
    mkdir -p /out; cp "target/$triple/release/requara-server" /out/requara

# 4. The image: the server binary, the built UI, and pg_dump from the PostgreSQL
#    apt repository, the same major version as the bundled postgres:17
#    (pg_dump refuses a newer server). Debian, not Alpine (see step 1).
FROM debian:bookworm-slim AS runtime
ARG PG_MAJOR=17
RUN set -eux; \
    apt-get update; \
    apt-get install -y --no-install-recommends ca-certificates curl; \
    install -d /usr/share/postgresql-common/pgdg; \
    curl -fsSL -o /usr/share/postgresql-common/pgdg/apt.postgresql.org.asc https://www.postgresql.org/media/keys/ACCC4CF8.asc; \
    echo "deb [signed-by=/usr/share/postgresql-common/pgdg/apt.postgresql.org.asc] https://apt.postgresql.org/pub/repos/apt bookworm-pgdg main" > /etc/apt/sources.list.d/pgdg.list; \
    apt-get update; \
    apt-get install -y --no-install-recommends postgresql-client-${PG_MAJOR}; \
    apt-get purge -y --auto-remove curl; \
    rm -rf /var/lib/apt/lists/*; \
    ln -s /usr/lib/postgresql/${PG_MAJOR}/bin/pg_dump /usr/local/bin/pg_dump; \
    ln -s /usr/lib/postgresql/${PG_MAJOR}/bin/pg_restore /usr/local/bin/pg_restore; \
    groupadd -g 65532 nonroot; \
    useradd -u 65532 -g 65532 -d /home/nonroot -m -s /usr/sbin/nologin nonroot; \
    install -d -o 65532 -g 65532 -m 700 /var/lib/requara/backups
COPY --from=web /web/dist /web
COPY --from=engine /out/core/ /web/core/
COPY --from=checks /out/core/ /web/core/
ENV REQUARA_ENV=prod \
    REQUARA_ADDR=:8080 \
    REQUARA_STATIC_DIR=/web \
    REQUARA_BACKUP_METHOD=file \
    REQUARA_BACKUP_DIR=/var/lib/requara/backups
# Backups before migrations; mount a volume here to keep them.
VOLUME /var/lib/requara/backups
EXPOSE 8080
USER 65532:65532
ENTRYPOINT ["/requara"]

# 5. The Go server image, the fallback for one release: docker build --target requara-go.
FROM runtime AS requara-go
COPY --from=api /out/requara /requara

# 6. The Rust server image: the default target, so it stays the last stage.
FROM runtime AS requara
COPY --from=api-rs /out/requara /requara
COPY --from=api /out/spec-tools /usr/local/bin/spec-tools
# NO_COLOR: plain text in the container's log, as the Go server writes it.
ENV REQUARA_SPEC_TOOLS=/usr/local/bin/spec-tools \
    NO_COLOR=1
