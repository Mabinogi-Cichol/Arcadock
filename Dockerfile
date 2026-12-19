FROM --platform=$BUILDPLATFORM node:22-bookworm-slim AS web-builder
WORKDIR /app/web
RUN corepack enable
COPY web/package.json web/pnpm-lock.yaml web/pnpm-workspace.yaml ./
RUN pnpm install --frozen-lockfile
COPY web/ ./
RUN pnpm build

FROM rust:1-bookworm AS core-builder
WORKDIR /app
COPY rust-toolchain.toml ./
COPY core/ ./core/
COPY --from=web-builder /app/web/dist ./web/dist
WORKDIR /app/core
RUN cargo build --release

FROM debian:bookworm-slim AS runtime
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates curl \
    && rm -rf /var/lib/apt/lists/* \
    && mkdir -p /data /games /config
COPY --from=core-builder /app/core/target/release/arcadock /usr/local/bin/arcadock
ENV ARCADOCK_LISTEN=0.0.0.0:8080 ARCADOCK_DATA_DIR=/data
EXPOSE 8080
HEALTHCHECK --interval=30s --timeout=5s --start-period=10s --retries=3 CMD curl -fsS http://127.0.0.1:8080/api/v1/health || exit 1
ENTRYPOINT ["/usr/local/bin/arcadock"]
