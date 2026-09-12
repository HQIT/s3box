# syntax=docker/dockerfile:1
# 国内构建：cargo 用中科大 sparse；apt 用阿里。海外可覆盖 ARG。
ARG RUST_IMAGE=rust:1-bookworm
ARG DEBIAN_IMAGE=debian:bookworm-slim

FROM ${RUST_IMAGE} AS build
ARG APT_MIRROR=mirrors.aliyun.com
ARG CARGO_REGISTRY=sparse+https://mirrors.ustc.edu.cn/crates.io-index/
RUN if [ -f /etc/apt/sources.list.d/debian.sources ]; then \
      sed -i "s|deb.debian.org|${APT_MIRROR}|g" /etc/apt/sources.list.d/debian.sources; \
    elif [ -f /etc/apt/sources.list ]; then \
      sed -i "s|deb.debian.org|${APT_MIRROR}|g" /etc/apt/sources.list; \
    fi \
    && mkdir -p /usr/local/cargo \
    && printf '[source.crates-io]\nreplace-with = "mirror"\n[source.mirror]\nregistry = "%s"\n' "${CARGO_REGISTRY}" \
        > /usr/local/cargo/config.toml
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src ./src
RUN cargo build --release

FROM ${DEBIAN_IMAGE}
ARG APT_MIRROR=mirrors.aliyun.com
RUN if [ -f /etc/apt/sources.list.d/debian.sources ]; then \
      sed -i "s|deb.debian.org|${APT_MIRROR}|g" /etc/apt/sources.list.d/debian.sources; \
    elif [ -f /etc/apt/sources.list ]; then \
      sed -i "s|deb.debian.org|${APT_MIRROR}|g" /etc/apt/sources.list; \
    fi \
    && apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/*
COPY --from=build /src/target/release/s3box /usr/local/bin/s3box
ENV S3BOX_BIND=0.0.0.0:9000 \
    S3BOX_DATA_DIR=/data \
    S3BOX_ACCESS_KEY=s3box \
    S3BOX_SECRET_KEY=s3boxsecret
VOLUME ["/data"]
EXPOSE 9000
ENTRYPOINT ["s3box"]
