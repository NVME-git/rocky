# syntax=docker/dockerfile:1
FROM rust:1-bookworm AS builder

WORKDIR /usr/src/rocky
COPY Cargo.toml Cargo.lock ./
# Pre-build dependencies in a cached layer before copying application source
RUN mkdir -p src && echo 'fn main() {}' > src/main.rs \
    && cargo build --release --locked \
    && rm -rf src

COPY src ./src
COPY skills ./skills
RUN touch src/main.rs && cargo build --release --locked && strip target/release/rocky

FROM debian:bookworm-slim

RUN apt-get update && apt-get install -y --no-install-recommends \
    ca-certificates \
    curl \
    git \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --create-home --shell /bin/sh rocky

COPY --from=builder /usr/src/rocky/target/release/rocky /usr/local/bin/rocky

USER rocky
WORKDIR /home/rocky

ENV ROCKY_BIND=0.0.0.0:7777
ENV ROCKY_HOME=/home/rocky/.rocky
VOLUME ["/home/rocky/.rocky"]
EXPOSE 7777

HEALTHCHECK --interval=30s --timeout=3s --start-period=5s --retries=3 \
    CMD curl -sf -o /dev/null http://127.0.0.1:7777/ || [ "$?" -eq 22 ]

ENTRYPOINT ["rocky"]
CMD ["view"]
