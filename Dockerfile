FROM rust:1.96-trixie AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src ./src
COPY web ./web
COPY docs/clients.md docs/privacy.md docs/terms.md docs/start.md docs/contact.md docs/cli.md ./docs/
# A cached target directory can contain newer mtimes than a restored checkout.
# Rebuild this package (including embedded web assets), keeping dependencies.
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target,sharing=locked \
    cargo clean --release --package locus && \
    cargo build --locked --release --bins && mkdir /out && cp target/release/locus target/release/locusd /out/ && \
    install -d -m 0700 /out/config /out/vault

FROM gcr.io/distroless/cc-debian13:nonroot
COPY --from=build /out/locus /out/locusd /usr/local/bin/
COPY --from=build --chown=10001:10001 /out/config /config
COPY --from=build --chown=10001:10001 /out/vault /vault
COPY LICENSE web/licenses/* /usr/share/doc/locus/
USER 10001:10001
ENV LOCUS_CONFIG=/config LOCUS_DATABASE=/vault/locus.db LOCUS_BIND=0.0.0.0:8443
EXPOSE 8443
ENTRYPOINT ["/usr/local/bin/locusd"]
CMD ["serve"]
