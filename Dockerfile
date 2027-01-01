FROM rust:1.96-bookworm AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src ./src
COPY web ./web
COPY docs/clients.md ./docs/clients.md
# A cached target directory can contain newer mtimes than a restored checkout.
# Rebuild this package (including embedded web assets), keeping dependencies.
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target,sharing=locked \
    cargo clean --release --package locus && \
    cargo build --locked --release --bins && mkdir /out && cp target/release/locus target/release/locusd /out/

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates libssl3 \
    && rm -rf /var/lib/apt/lists/* \
    && install -d -o 10001 -g 10001 -m 0700 /vault /config
COPY --from=build /out/ /usr/local/bin/
COPY LICENSE web/licenses/* /usr/share/doc/locus/
USER 10001:10001
ENV LOCUS_CONFIG=/config LOCUS_DATABASE=/vault/locus.db LOCUS_BIND=0.0.0.0:8443
EXPOSE 8443
ENTRYPOINT ["locusd"]
CMD ["serve"]
