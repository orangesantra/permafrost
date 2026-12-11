# Build context is the REPO ROOT, not this directory:
#
#     docker build -f deploy/Dockerfile .
#
# The publisher depends on ../../crates/pq-core by path, because every signed
# byte layout lives there and nowhere else (CLAUDE.md rule 1). A build context
# of services/oracle-publisher alone cannot see it.

FROM rust:1.89-bookworm AS build
WORKDIR /src

# The root manifest is required even though the publisher is its own workspace
# root. pq-core declares `edition.workspace = true` and
# `rust-version.workspace = true`, so without it cargo fails at
# "failed to find a workspace root" while parsing a dependency — found by
# building from a context that had only the two directories below. The
# `programs/*` member glob matching nothing is fine.
COPY Cargo.toml ./Cargo.toml

# rust-toolchain.toml is deliberately NOT copied: this image already pins
# 1.89, and the file would send rustup looking for components over the network
# mid-build.

# pq-core next: it changes far less often than the publisher, so this layer
# survives most rebuilds.
COPY crates/pq-core ./crates/pq-core
COPY services/oracle-publisher ./services/oracle-publisher

WORKDIR /src/services/oracle-publisher
# --locked, deliberately. A bare resolve here could pull solana-address 2.7+,
# which moved to wincode 0.6 and breaks the graph this project pins
# (CLAUDE.md, "Adding a dependency"). A host that silently re-resolves would
# fail in a way the error message does not explain.
RUN cargo build --release --locked

FROM debian:bookworm-slim AS runtime
# ca-certificates only: the publisher talks HTTPS to CoinGecko and to an RPC
# endpoint. Everything else it needs is statically in the binary.
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates \
 && rm -rf /var/lib/apt/lists/*

# Not root. The process holds signing seeds in memory; there is no reason for
# it to also be able to write outside its own state directory.
RUN useradd --system --create-home --uid 10001 publisher

WORKDIR /app
COPY --from=build /src/services/oracle-publisher/target/release/oracle-publisher /usr/local/bin/
COPY services/oracle-publisher/feeds.toml /app/feeds.toml
COPY deploy/entrypoint.sh /usr/local/bin/entrypoint.sh
RUN chmod +x /usr/local/bin/entrypoint.sh

# The volume mount point. publisher-state/ holds the write-ahead record: a
# signature is written here BEFORE it is broadcast, so a crash between the two
# rebroadcasts the same bytes instead of signing a second time at the same
# Winternitz position (plan.md 5.2). On ephemeral storage that guarantee is
# gone.
ENV PUBLISHER_STATE_DIR=/data
ENV FEEDS_CONFIG=/app/feeds.toml
ENV API_BIND=0.0.0.0:8080
RUN mkdir -p /data && chown publisher:publisher /data

USER publisher
EXPOSE 8080
ENTRYPOINT ["/usr/local/bin/entrypoint.sh"]
