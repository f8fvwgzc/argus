# ---- build -----------------------------------------------------------------
# Debian 13: the LadybugDB headers need C++20 <format> (GCC 13 or later).
FROM rust:1-trixie AS build
# Pin the LadybugDB library the `lbug` crate downloads; without a version it
# asks for the latest release, which may not match the crate.
ENV LBUG_VERSION=0.22.3
WORKDIR /src
COPY Cargo.toml Cargo.lock rustfmt.toml ./
COPY vendor ./vendor
COPY crates ./crates
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    cargo build --release -p argus-cli && cp target/release/argus /usr/local/bin/argus
# Install the full-text extension into the image, so a container needs no
# network for it. A failure here is not fatal: search falls back to substring.
RUN argus --db /tmp/setup/graph.lbug setup || echo "full-text extension not installed at build time"
RUN mkdir -p /root/.lbdb

# ---- run -------------------------------------------------------------------
FROM debian:trixie-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates && rm -rf /var/lib/apt/lists/*
COPY --from=build /usr/local/bin/argus /usr/local/bin/argus
# The name before 0.1.0 keeps working (it prints a one-line notice on stderr).
RUN ln -s argus /usr/local/bin/lge
COPY --from=build /root/.lbdb /root/.lbdb
# The data folder is given, so nothing is ever moved inside the container.
# Old LGE_* variables (an older compose file) are read too.
ENV ARGUS_HOME=/data \
    ARGUS_HOST=0.0.0.0 \
    ARGUS_PORT=8787
VOLUME /data
EXPOSE 8787
HEALTHCHECK --interval=30s --timeout=3s --start-period=5s CMD ["argus", "--version"]
ENTRYPOINT ["argus", "serve"]
