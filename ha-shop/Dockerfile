# Supervisor sets BUILD_ARCH and BUILD_VERSION and only sends this directory.
# Use the published static server, not a Rust build or a private registry.
ARG BUILD_ARCH=amd64
FROM scratch AS archive-amd64
ARG BUILD_VERSION
ADD https://github.com/KittyCAD/ha-shop/releases/download/v${BUILD_VERSION}/ha-shop-x86_64-unknown-linux-musl.tar.gz /release/
ADD https://github.com/KittyCAD/ha-shop/releases/download/v${BUILD_VERSION}/ha-shop-x86_64-unknown-linux-musl.tar.gz.sha256 /release/

FROM scratch AS archive-aarch64
ARG BUILD_VERSION
ADD https://github.com/KittyCAD/ha-shop/releases/download/v${BUILD_VERSION}/ha-shop-aarch64-unknown-linux-musl.tar.gz /release/
ADD https://github.com/KittyCAD/ha-shop/releases/download/v${BUILD_VERSION}/ha-shop-aarch64-unknown-linux-musl.tar.gz.sha256 /release/

FROM archive-${BUILD_ARCH} AS selected

FROM debian:bookworm-slim
RUN --mount=from=selected,source=/release,target=/release \
    cd /release \
    && sha256sum --strict --check *.tar.gz.sha256 \
    && tar -xzOf *.tar.gz shop-server > /usr/local/bin/shop-server \
    && chmod 0755 /usr/local/bin/shop-server \
    && apt-get update \
    && apt-get install --no-install-recommends -y ca-certificates gosu \
    && rm -rf /var/lib/apt/lists/* \
    && groupadd --gid 10001 shop \
    && useradd --uid 10001 --gid shop --no-create-home --shell /usr/sbin/nologin shop \
    && install -d -o shop -g shop /data

COPY --chmod=0755 docker-entrypoint.sh /usr/local/bin/docker-entrypoint.sh
ENV SHOP_BIND=0.0.0.0:8080 \
    SHOP_DATABASE=/data/shop.sqlite3
WORKDIR /data
EXPOSE 8080
ENTRYPOINT ["/usr/local/bin/docker-entrypoint.sh"]
