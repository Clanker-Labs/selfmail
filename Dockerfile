# Queries are checked at run time and migrations are compiled into the binary,
# so the build needs no database and the image needs only the binary.
FROM rust:1.90-slim AS build
WORKDIR /app
RUN apt-get update && apt-get install -y --no-install-recommends pkg-config libssl-dev \
    && rm -rf /var/lib/apt/lists/*
# Cache dependencies separately from source so a code change doesn't re-fetch
# the whole crate graph.
COPY Cargo.toml Cargo.lock* ./
RUN mkdir src && echo "fn main() {}" > src/main.rs && cargo build --release 2>/dev/null || true
COPY . .
RUN touch src/main.rs && cargo build --release

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates curl \
    && rm -rf /var/lib/apt/lists/*
COPY --from=build /app/target/release/selfmail /usr/local/bin/selfmail
WORKDIR /app
ENV SELFMAIL_PORT=8110
EXPOSE 8110 8111 2525
HEALTHCHECK --interval=30s --timeout=4s --start-period=8s \
  CMD curl -fsS http://127.0.0.1:8110/health || exit 1
CMD ["selfmail"]
