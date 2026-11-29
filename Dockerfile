# crate-server — version history of the project folders + Crate Collab.
# Build:  docker build -t crate-server .
FROM rust:1-slim-bookworm AS build
WORKDIR /src
COPY . .
RUN cargo build --release -p crate-server

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates wget \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 1000 --home /data crate \
    && mkdir -p /data /projects /collab && chown crate /data /collab
COPY --from=build /src/target/release/crate-server /usr/local/bin/crate-server
COPY src /app/web
ENV CRATE_PROJECTS=/projects \
    CRATE_DATA=/data \
    CRATE_PORT=7878 \
    CRATE_WEB_DIR=/app/web \
    CRATE_RESCAN_MINUTES=5
USER crate
VOLUME ["/data"]
EXPOSE 7878
HEALTHCHECK --interval=30s --timeout=5s --start-period=10s \
  CMD wget -qO- http://127.0.0.1:7878/api/health || exit 1
ENTRYPOINT ["/usr/local/bin/crate-server"]
