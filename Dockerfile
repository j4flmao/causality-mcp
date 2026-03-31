FROM rust:1.94.0 AS builder

WORKDIR /src
COPY . .
RUN cargo build --release -p causality-mcp-server

FROM debian:bookworm-slim

RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /app
COPY --from=builder /src/target/release/causality-mcp /app/causality-mcp
COPY causality.toml /app/causality.toml

ENTRYPOINT ["/app/causality-mcp"]
CMD ["--config", "/app/causality.toml", "--log-level", "info"]
