FROM rust:1.100.1-bookworm AS build

RUN apt-get update \
    && apt-get install --no-install-recommends -y cmake pkg-config \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /src
COPY Cargo.toml Cargo.lock build.rs ./
COPY src ./src
COPY migrations ./migrations
COPY web ./web
RUN cargo build --locked --release --bin shop-server

FROM debian:bookworm-slim

ARG BUILD_VERSION=dev
LABEL org.opencontainers.image.title="Shop" \
      io.hass.name="Shop" \
      org.opencontainers.image.source="https://github.com/KittyCAD/ha-shop" \
      org.opencontainers.image.licenses="MIT" \
      io.hass.version="${BUILD_VERSION}" \
      io.hass.type="app" \
      io.hass.arch="aarch64|amd64"

RUN apt-get update \
    && apt-get install --no-install-recommends -y ca-certificates gosu \
    && rm -rf /var/lib/apt/lists/* \
    && groupadd --gid 10001 shop \
    && useradd --uid 10001 --gid shop --no-create-home --shell /usr/sbin/nologin shop \
    && install -d -o shop -g shop /data

COPY --from=build /src/target/release/shop-server /usr/local/bin/shop-server
COPY ha-shop/docker-entrypoint.sh /usr/local/bin/docker-entrypoint.sh

ENV SHOP_BIND=0.0.0.0:8080 \
    SHOP_DATABASE=/data/shop.sqlite3

WORKDIR /data
EXPOSE 8080
ENTRYPOINT ["/usr/local/bin/docker-entrypoint.sh"]
