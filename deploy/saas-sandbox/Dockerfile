# Reference per-tenant sandbox container image for Enterprise / SaaS hosting (`M6-T06` / `ADR-011`)
# Runs an unprivileged `jooy daemon --foreground --http 0.0.0.0:7777` instance inside an isolated
# container or Firecracker microVM per tenant. Never expose a single shared daemon directly to untrusted
# multi-tenant code execution without container / microVM kernel isolation.

FROM rust:1.86-bookworm AS builder
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
COPY packs ./packs
COPY preview-inject ./preview-inject
RUN cargo build --release -p jooy-cli --bin jooy

FROM node:22-bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends \
      ca-certificates \
      git \
      tini \
    && rm -rf /var/lib/apt/lists/* \
    && corepack enable \
    && useradd --create-home --uid 10001 --shell /bin/bash jooytenant

COPY --from=builder /src/target/release/jooy /usr/local/bin/jooy
COPY --from=builder /src/packs /opt/jooy/packs

USER jooytenant
WORKDIR /home/jooytenant
ENV JOOY_HOME=/home/jooytenant/.jooy \
    JOOY_WORKSPACE=/home/jooytenant/workspace \
    JOOY_PACKS_DIR=/opt/jooy/packs

EXPOSE 7777
ENTRYPOINT ["/usr/bin/tini", "--", "/usr/local/bin/jooy"]
CMD ["daemon", "--foreground", "--idle-timeout-secs", "0", "--http", "127.0.0.1:7777"]
