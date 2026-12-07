# Compile on the builder's own CPU, then copy a linux/amd64 binary into the
# runtime image. Cloudflare Containers require amd64, and compiling Rust
# inside qemu crashes on some Apple Silicon Docker setups.
FROM --platform=$BUILDPLATFORM rust:1-bookworm AS build
RUN apt-get update \
    && apt-get install -y --no-install-recommends gcc-x86-64-linux-gnu libc6-dev-amd64-cross \
    && rm -rf /var/lib/apt/lists/*
RUN rustup target add x86_64-unknown-linux-gnu
ENV CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER=x86_64-linux-gnu-gcc \
    CC_x86_64_unknown_linux_gnu=x86_64-linux-gnu-gcc \
    CXX_x86_64_unknown_linux_gnu=x86_64-linux-gnu-g++
WORKDIR /app
COPY Cargo.toml Cargo.lock ./
COPY src ./src
RUN cargo build --release --features native --bin lunch-money-mcp --target x86_64-unknown-linux-gnu

FROM --platform=linux/amd64 debian:bookworm-slim
COPY --from=build /etc/ssl/certs/ca-certificates.crt /etc/ssl/certs/ca-certificates.crt
COPY --from=build /app/target/x86_64-unknown-linux-gnu/release/lunch-money-mcp /usr/local/bin/lunch-money-mcp
USER 10001
ENV SSL_CERT_FILE=/etc/ssl/certs/ca-certificates.crt \
    SSL_CERT_DIR=/etc/ssl/certs \
    PORT=8080
EXPOSE 8080
CMD ["lunch-money-mcp"]
