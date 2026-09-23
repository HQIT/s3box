FROM rust:1-bookworm AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src ./src
RUN mkdir -p /usr/local/cargo/config.toml.d .cargo \
 && printf '%s\n' \
      '[source.crates-io]' \
      'replace-with = "rsproxy-sparse"' \
      '[source.rsproxy-sparse]' \
      'registry = "sparse+https://rsproxy.cn/index/"' \
      > /usr/local/cargo/config.toml
RUN cargo build --release --locked

FROM python:3.12-slim-bookworm
COPY --from=build /src/target/release/s3box /usr/local/bin/s3box
COPY deploy/browse.py /opt/s3box/browse.py
COPY deploy/entrypoint.sh /opt/s3box/entrypoint.sh
RUN chmod +x /opt/s3box/entrypoint.sh /usr/local/bin/s3box
EXPOSE 9000 9011
VOLUME ["/data"]
ENTRYPOINT ["/opt/s3box/entrypoint.sh"]
