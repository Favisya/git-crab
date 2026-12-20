# Match the compiler version in rust-toolchain.toml.
FROM rust:1.100.0-slim-trixie@sha256:24516ae4487ab804e3db145c93f7240e58e225587ab9b7c62ea31a218727bf67 AS rust-build
WORKDIR /src

FROM rust-build AS build
COPY . .
RUN --mount=type=cache,id=forge-cargo-registry,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,id=forge-release-target,target=/src/target,sharing=locked \
    cargo clean --release --package forge-server \
    && cargo build --release --locked -p forge-server \
    && install -m 0755 target/release/forge-server /usr/local/bin/ \
    && sh deploy/rust-notices.sh

RUN cp --parents Cargo.lock frontend/vendor/gitlab/LICENSE /usr/share/doc/gitcrab/ \
    && if [ -f frontend/package-lock.json ]; then cp --parents frontend/package-lock.json /usr/share/doc/gitcrab/; fi

# Keep relative links between bundled asset notices and their licenses intact.
RUN install -d /usr/share/doc/gitcrab \
    && cp --parents LICENSE docs/GitLab-LICENSE web/gitlab-ui/THIRD_PARTY.txt \
        web/*/*LICENSE* web/*/*NOTICE* web/*/SOURCES.md \
        src/v4/templates/*-LICENSE src/v4/templates/SOURCES.md /usr/share/doc/gitcrab/ \
    && chmod -R a+rX /usr/share/doc/gitcrab/

FROM rust-build AS ce-web-build
COPY Cargo.toml Cargo.lock build.rs ./
COPY src/main.rs src/main.rs
COPY interop/ce-web/ interop/ce-web/
RUN --mount=type=cache,id=forge-cargo-registry,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,id=forge-release-target,target=/src/target,sharing=locked \
    cargo build --release --locked -p forge-ce-web \
    && install -m 0755 target/release/forge-ce-web /usr/local/bin/

FROM debian:trixie-slim AS ce-web
COPY --from=ce-web-build /usr/local/bin/forge-ce-web /usr/local/bin/forge-ce-web
USER 10001:10001
ENTRYPOINT ["forge-ce-web"]

FROM debian:trixie-slim AS runtime
LABEL org.opencontainers.image.title="GitCrab" \
      org.opencontainers.image.description="GitCrab, a self-hosted Git server" \
      org.opencontainers.image.source="https://github.com/git-rust/git-crab" \
      org.opencontainers.image.licenses="MIT"
RUN apt-get update && apt-get install -y --no-install-recommends git curl ca-certificates postgresql-client-17 util-linux \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 10001 --home /var/lib/forge forge \
    && install -d -o forge -g forge -m 0700 /var/lib/forge/repositories
USER forge
ENV FORGE_REPOS=/var/lib/forge/repositories
ENTRYPOINT ["gitcrab"]
CMD ["serve","--listen","0.0.0.0:3030"]

FROM runtime AS native
USER root
COPY --from=build /usr/local/bin/forge-server /usr/local/bin/gitcrab
RUN ln -s gitcrab /usr/local/bin/forge-server
COPY --from=ce-web-build /usr/local/bin/forge-ce-web /usr/local/bin/forge-ce-web
COPY --from=build /usr/share/doc/gitcrab/ /usr/share/doc/gitcrab/
USER forge
