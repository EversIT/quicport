# Server and client in one image:
#   docker run ... ghcr.io/eversit/quicport                      -> quicport-server
#   docker run ... --entrypoint quicport ghcr.io/eversit/quicport --server ... --token ...
FROM docker.io/library/rust:1-bookworm AS build
WORKDIR /src
COPY . .
RUN cargo build --release --locked --bin quicport-server --bin quicport

FROM docker.io/library/debian:bookworm-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --no-create-home --uid 10001 quicport
COPY --from=build /src/target/release/quicport-server /src/target/release/quicport /usr/local/bin/
USER quicport
WORKDIR /etc/quicport
# 8080: public HTTP ingress (behind Caddy), 8444/udp: QUIC control plane
EXPOSE 8080 8444/udp
ENTRYPOINT ["quicport-server"]
CMD ["--config", "/etc/quicport/quicport.toml"]
