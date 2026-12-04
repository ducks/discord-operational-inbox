FROM rust:1.94.1-bookworm AS build
WORKDIR /build
COPY Cargo.toml Cargo.lock ./
COPY src ./src
COPY templates ./templates
COPY static ./static
COPY config ./config
COPY fixtures ./fixtures
COPY migrations ./migrations
RUN cargo build --locked --release

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates curl && rm -rf /var/lib/apt/lists/* && useradd --uid 10001 --create-home inbox
WORKDIR /app
COPY --from=build /build/target/release/discord-operational-inbox /usr/local/bin/inbox
COPY config/example.toml /app/config/local.toml
RUN mkdir /app/data && chown -R inbox:inbox /app
USER 10001:10001
EXPOSE 3000
VOLUME ["/app/data"]
HEALTHCHECK --interval=30s --timeout=3s CMD curl -fsS http://127.0.0.1:3000/healthz || exit 1
ENTRYPOINT ["inbox"]
CMD ["--config", "/app/config/local.toml", "serve"]
