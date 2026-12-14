# === BUILD STAGE ===
FROM rust:1.91-alpine AS builder

LABEL org.opencontainers.image.source="https://github.com/Bastien-Antigravity/log-server"

# Install build dependencies including protoc and git
RUN apk add --no-cache \
    build-base \
    git \
    musl-dev \
    capnproto \
    protobuf-dev \
    protoc

WORKDIR /log-server

# Copy source code
COPY . .

# Build the application against locked Cargo.lock (with bounded download retry)
RUN set -eu; \
    retry() { n=0; until "$@"; do n=$((n + 1)); [ "$n" -ge 4 ] && return 1; echo "Download failed (attempt $n/4), retrying in $((n * 5))s..." >&2; sleep $((n * 5)); done; }; \
    retry cargo fetch --locked && \
    cargo build --release --locked

# === RUNTIME STAGE ===
FROM alpine:3.20

LABEL org.opencontainers.image.source="https://github.com/Bastien-Antigravity/log-server"

# Install runtime dependencies including protoc
RUN apk add --no-cache \
    ca-certificates \
    tzdata 

WORKDIR /log-server

# Copy the binary and VERSION.txt from the build stage with executable permissions
COPY --from=builder --chmod=755 /log-server/target/release/log-server /log-server/log-server
COPY --from=builder /log-server/VERSION.txt /log-server/VERSION.txt

# Set the entrypoint
ENTRYPOINT ["/log-server/log-server"]
