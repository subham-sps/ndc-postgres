# Multi-stage Dockerfile for building ndc-postgres
# This provides an alternative to the Nix-based build for environments where Nix is not available

# Stage 1: Build the application
FROM rust:1.83-bookworm AS builder

# Install required dependencies
RUN apt-get update && apt-get install -y \
    pkg-config \
    libssl-dev \
    protobuf-compiler \
    && rm -rf /var/lib/apt/lists/*

# Set working directory
WORKDIR /app

# Copy the entire project
COPY . .

# Build the release binary
RUN cargo build --release --bin ndc-postgres

# Stage 2: Create the runtime image
FROM debian:bookworm-slim

# Install runtime dependencies
RUN apt-get update && apt-get install -y \
    ca-certificates \
    libssl3 \
    && rm -rf /var/lib/apt/lists/*

# Copy the binary from the builder stage
COPY --from=builder /app/target/release/ndc-postgres /bin/ndc-postgres

# Set environment variables
ENV HASURA_CONFIGURATION_DIRECTORY=/etc/connector

# Expose the default port
EXPOSE 8080

# Set the entrypoint
ENTRYPOINT ["/bin/ndc-postgres"]

# Default command
CMD ["serve"]

# Add healthcheck
HEALTHCHECK --start-interval=1s --interval=5s --timeout=10s --retries=3 \
    CMD ["/bin/ndc-postgres", "check-health"]

