# syntax=docker/dockerfile:1.7
#
# Three images from one file, all stateless and read-only at runtime (ADR-013):
#
#   cms      (default target) the Rust binary, the built admin SPA, core
#            schemas, themes and the site template
#   builder  the builder service (owns the site repo; never runs repo code)
#   sandbox  the Rust toolchain, test-host, gitleaks, cargo-deny and the
#            sandbox agent; runs untrusted builds and tests (no secrets)
#
# Build from the repo root:
#
#   docker build -f deploy/Dockerfile -t ghcr.io/jcroucher/wordrust/cms:dev .
#   docker build -f deploy/Dockerfile --target builder -t ghcr.io/jcroucher/wordrust/builder:dev .
#   docker build -f deploy/Dockerfile --target sandbox -t ghcr.io/jcroucher/wordrust/sandbox:dev .

ARG RUST_IMAGE=rust:1.98.0-bookworm
ARG NODE_IMAGE=node:22.23.3-bookworm-slim
ARG RUNTIME_IMAGE=debian:bookworm-20261005-slim
ARG GITLEAKS_VERSION=8.30.1
ARG CARGO_DENY_VERSION=0.20.2

# ---- admin SPA -------------------------------------------------------------
FROM ${NODE_IMAGE} AS admin
WORKDIR /src/admin
COPY admin/package.json admin/package-lock.json ./
RUN npm ci --no-audit --no-fund
COPY admin/ ./
RUN npm run build

# ---- binaries -----------------------------------------------------------------
FROM ${RUST_IMAGE} AS build
WORKDIR /src
# rust-toolchain.toml pins the exact toolchain; rustup installs it on first use.
COPY . .
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    cargo build --release --locked -p cms -p builder -p test-host \
 && install -D -m 0755 target/release/cms /out/cms \
 && install -D -m 0755 target/release/builder /out/builder \
 && install -D -m 0755 target/release/test-host /out/test-host

# ---- builder image -------------------------------------------------------------
# Owns the site repo and orchestrates; it never executes repo code, so it has no
# toolchain. UID 10002 shares GID 10001 with cms (releases/ hand-off).
FROM ${RUNTIME_IMAGE} AS builder
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates \
 && rm -rf /var/lib/apt/lists/* \
 && groupadd --system --gid 10001 cms \
 && useradd --system --uid 10002 --gid 10001 --home-dir /nonexistent --shell /usr/sbin/nologin builder
COPY --from=build /out/builder /usr/local/bin/builder
COPY schemas /app/schemas
# The pinned SDK docs bundle the agent gets in context (E09-12, E12-05).
COPY crates/cms-sdk/SDK.md /opt/wordrust/sdk/SDK.md
COPY wit/guest.wit /opt/wordrust/sdk/guest.wit
ENV CMS_DATA_DIR=/data \
    CMS_SCHEMAS_DIR=/app/schemas \
    RUST_LOG=info,sqlx=warn
WORKDIR /app
USER 10002:10001
ENTRYPOINT ["/usr/local/bin/builder"]
CMD ["serve"]

# ---- sandbox image -------------------------------------------------------------
# Runs untrusted code. Jobs are offline and take crates only from the crate
# mirror (/mirror, read-only; E11-09). Until the builder's first sync, the SDK's
# dependency closure fetched here into a seed registry (copied into CARGO_HOME,
# /cargo, at start) is the fallback; the gate's `crates` step stays red until
# the mirror has synced.
FROM ${RUST_IMAGE} AS sandbox
ARG GITLEAKS_VERSION
ARG CARGO_DENY_VERSION
ARG TARGETARCH
RUN rustup toolchain install 1.98.0 --profile minimal --component rustfmt,clippy --target wasm32-wasip2 \
 && rustup default 1.98.0 \
 && cargo install --locked --root /usr/local cargo-deny@${CARGO_DENY_VERSION} \
 && arch="$(case "${TARGETARCH:-amd64}" in arm64) echo arm64;; *) echo x64;; esac)" \
 && curl -fsSL "https://github.com/gitleaks/gitleaks/releases/download/v${GITLEAKS_VERSION}/gitleaks_${GITLEAKS_VERSION}_linux_${arch}.tar.gz" \
    | tar -xz -C /usr/local/bin gitleaks \
 && groupadd --system --gid 10003 sandbox \
 && useradd --system --uid 10003 --gid 10003 --home-dir /tmp --shell /usr/sbin/nologin sandbox
COPY --from=build /out/builder /out/test-host /usr/local/bin/
COPY schemas /opt/wordrust/schemas
# Core themes, for the perf budget's pages of sites without their own (E11-11).
COPY themes /opt/wordrust/themes
# The SDK, at a fixed path site modules can depend on. Its manifests inherit
# from the workspace root, so that comes too (members that aren't copied are
# simply absent from the glob).
COPY Cargo.toml /opt/wordrust/Cargo.toml
COPY wit /opt/wordrust/wit
COPY crates/cms-sdk /opt/wordrust/crates/cms-sdk
COPY crates/cms-sdk-macros /opt/wordrust/crates/cms-sdk-macros
COPY examples /opt/wordrust/examples
RUN CARGO_HOME=/opt/wordrust/cargo-seed cargo fetch --locked --manifest-path /opt/wordrust/examples/Cargo.toml \
 && rm -rf /opt/wordrust/examples/target \
 && chmod -R a+rX /opt/wordrust
ENV CARGO_HOME=/cargo \
    RUSTUP_HOME=/usr/local/rustup \
    CARGO_NET_OFFLINE=true
USER 10003:10003
EXPOSE 7070
ENTRYPOINT ["/usr/local/bin/builder"]
CMD ["sandbox-agent"]

# ---- cms image (the default target: keep it last) --------------------------------
FROM ${RUNTIME_IMAGE} AS cms
# Fixed IDs so file ownership in the data root survives image rebuilds
# (docs/ops/docker.md "Fixed UIDs and GIDs").
ARG CMS_UID=10001
ARG CMS_GID=10001
# restic copies backups off-host (CMS_BACKUP_RESTIC_REPOSITORY). Backups and
# exports need no Postgres client: cms reads and loads rows itself (COPY).
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates restic \
 && rm -rf /var/lib/apt/lists/* \
 && groupadd --system --gid ${CMS_GID} cms \
 && useradd --system --uid ${CMS_UID} --gid ${CMS_GID} --home-dir /nonexistent --shell /usr/sbin/nologin cms
COPY --from=build /out/cms /usr/local/bin/cms
COPY --from=admin /src/admin/dist /app/admin/dist
COPY schemas /app/schemas
COPY themes /app/themes
COPY templates /app/templates
ENV CMS_DATA_DIR=/data \
    CMS_REQUIRE_MOUNT=1 \
    CMS_BIND=0.0.0.0:8080 \
    CMS_SCHEMAS_DIR=/app/schemas \
    CMS_THEMES_DIR=/app/themes \
    CMS_ADMIN_DIR=/app/admin/dist \
    CMS_SITE_TEMPLATE_DIR=/app/templates/site \
    RUST_LOG=info,sqlx=warn
WORKDIR /app
USER ${CMS_UID}:${CMS_GID}
EXPOSE 8080
HEALTHCHECK --interval=10s --timeout=5s --start-period=30s --retries=3 \
  CMD ["/usr/local/bin/cms", "healthcheck"]
ENTRYPOINT ["/usr/local/bin/cms"]
CMD ["serve"]
