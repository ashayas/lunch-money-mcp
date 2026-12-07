FROM --platform=linux/amd64 rust:1-bookworm AS build
WORKDIR /app
COPY Cargo.toml Cargo.lock ./
COPY src ./src
RUN cargo build --release --features native --bin lunch-money-mcp

FROM --platform=linux/amd64 debian:bookworm-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --uid 10001 --create-home --shell /usr/sbin/nologin mcp
COPY --from=build /app/target/release/lunch-money-mcp /usr/local/bin/lunch-money-mcp
USER mcp
ENV PORT=8080
EXPOSE 8080
CMD ["lunch-money-mcp"]
