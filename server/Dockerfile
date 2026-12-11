# Requara server → ghcr.io/<owner>/<repo>:<version>, e.g. ghcr.io/anilcharles/requara:0.1.1
# Build context: server/
#
# One image, one Go program: it serves the API, sign-in, mock servers and the
# web UI from the same origin. The server is memory-safe Go on a slim Debian
# base; the only other program is pg_dump, which backs the database up before
# a migration (REQUARA_BACKUP_METHOD=file).
#
# Downloaded packages and compiled Go packages go into BuildKit cache mounts.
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

# 2. Build the Go server, cross-compiling for the target platform.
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

# 3. The personal workspace's engine: the same Go code compiled to
#    WebAssembly, which the web app runs in the browser (cmd/requara-wasm).
FROM --platform=$BUILDPLATFORM golang:1.26 AS core
WORKDIR /src
COPY api/go.mod api/go.sum ./
RUN --mount=type=cache,target=/go/pkg/mod go mod download
COPY api/ .
RUN --mount=type=cache,target=/go/pkg/mod --mount=type=cache,target=/root/.cache/go-build \
    mkdir -p /out/core \
 && GOOS=js GOARCH=wasm go build -trimpath -ldflags "-s -w" -o /out/core/requara-core.wasm ./cmd/requara-wasm \
 && cp "$(go env GOROOT)/lib/wasm/wasm_exec.js" /out/core/ \
 && gzip -9 -k /out/core/requara-core.wasm

# 4. The image: the Go binary, the built UI, and pg_dump from the PostgreSQL
#    apt repository, the same major version as the bundled postgres:17
#    (pg_dump refuses a newer server). Debian, not Alpine (see step 1).
FROM debian:bookworm-slim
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
COPY --from=api /out/requara /requara
COPY --from=web /web/dist /web
COPY --from=core /out/core/ /web/core/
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
