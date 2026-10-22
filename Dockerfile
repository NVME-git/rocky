# syntax=docker/dockerfile:1
FROM rust:1-bookworm AS builder

WORKDIR /usr/src/rocky
COPY Cargo.toml Cargo.lock ./
COPY src ./src
COPY skills ./skills

RUN cargo build --release --locked && strip target/release/rocky

FROM debian:bookworm-slim

RUN apt-get update && apt-get install -y --no-install-recommends \
    ca-certificates \
    git \
    && rm -rf /var/lib/apt/lists/*

COPY --from=builder /usr/src/rocky/target/release/rocky /usr/local/bin/rocky

ENV ROCKY_BIND=0.0.0.0:7777
VOLUME ["/root/.rocky"]
EXPOSE 7777

ENTRYPOINT ["rocky"]
CMD ["view"]
