# Image server Rakayeet: binary Rust + file game (client).
# Build dari ROOT repo:  docker build -f server/Dockerfile -t rakayeet .

# ---- tahap 1: compile ----
FROM rust:1-slim-bookworm AS build
WORKDIR /src/server

# Dependensi dulu (lapisan ini di-cache selama Cargo.toml/Cargo.lock tidak berubah).
COPY server/Cargo.toml server/Cargo.lock ./
RUN mkdir src && echo "fn main() {}" > src/main.rs && touch src/lib.rs \
    && cargo build --release --locked \
    && rm -rf src

COPY server/ ./
RUN touch src/main.rs src/lib.rs && cargo build --release --locked

# ---- tahap 2: runtime kecil ----
FROM debian:bookworm-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 10001 --home /app rakayeet

WORKDIR /app
COPY --from=build /src/server/target/release/rakayeet-server /app/rakayeet-server
# Hanya file yang memang dikirim ke pemain (lihat PUBLIC_FILES di server/src/http.rs).
COPY rakayeet.html admin.html model.js manifest.webmanifest fx_bolt.png fx_wind.glb bite.mp3 hit1.mp3 hit2.mp3 lose.mp3 win.mp3 /app/client/

ENV CLIENT_DIR=/app/client \
    PORT=8765 \
    RUST_LOG=info
USER rakayeet
EXPOSE 8765
CMD ["/app/rakayeet-server"]
