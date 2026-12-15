FROM rust:1-slim-trixie AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src ./src
RUN --mount=type=cache,id=forge-cargo-registry,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,id=forge-ce-web-release-target,target=/src/target,sharing=locked \
    cargo build --release --locked \
    && install -m 0755 target/release/forge-ce-web /usr/local/bin/forge-ce-web

FROM debian:trixie-slim
COPY --from=build /usr/local/bin/forge-ce-web /usr/local/bin/forge-ce-web
USER 10001:10001
ENTRYPOINT ["forge-ce-web"]
