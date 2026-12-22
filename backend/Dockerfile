# Multi-stage minimal binary image for the Lead Management Platform backend.
# Single image supports APP_MODE=all | api | worker.

FROM rust:1.100-alpine AS builder
WORKDIR /app

RUN apk add --no-cache musl-dev pkgconfig cmake make perl g++

# Cache dependencies first
COPY Cargo.toml Cargo.lock* ./
RUN mkdir -p src && echo "fn main() {}" > src/main.rs \
    && cargo build --release --locked 2>/dev/null || cargo build --release \
    && rm -rf src

# Build actual application (including embedded migrations)
COPY migrations ./migrations
COPY src ./src
RUN touch src/main.rs && cargo build --release

FROM alpine:3.22 AS runtime
RUN apk add --no-cache ca-certificates tzdata \
    && addgroup -S app && adduser -S -G app -H -s /sbin/nologin app

WORKDIR /app
COPY --from=builder /app/target/release/lead-platform /usr/local/bin/lead-platform
COPY --from=builder /app/migrations /app/migrations

USER app
ENV HOST=0.0.0.0 PORT=8080 APP_MODE=all
EXPOSE 8080

STOPSIGNAL SIGTERM
ENTRYPOINT ["/usr/local/bin/lead-platform"]
