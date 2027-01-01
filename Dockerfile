# One image: the server and the web app. See docker-compose.yml.

# ---- the web app
FROM node:24-trixie-slim AS web
WORKDIR /build
COPY app/package.json app/pnpm-lock.yaml ./
# The version of pnpm is `packageManager` in package.json.
RUN npm install -g "$(node -p 'require("./package.json").packageManager')" && pnpm install --frozen-lockfile
COPY app/index.html app/tsconfig.json app/svelte.config.js app/vite.config.ts ./
COPY app/public ./public
COPY app/src ./src
RUN pnpm build

# ---- the server
# The same version as in rust-toolchain.toml. `app/tests/versions.test.mjs` compares them.
FROM rust:1.101.0-slim-trixie AS server
WORKDIR /build
# Each compiler process can need 1 GB. Two fit in the 4 GB that Docker Desktop has by default.
ARG CARGO_BUILD_JOBS=2
ENV CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS} CARGO_PROFILE_RELEASE_STRIP=symbols
# The dependencies are a layer of their own, so that a change in the code does not build them again.
# The desktop app is part of the Cargo workspace, and Cargo.lock covers it. Cargo only needs its manifest and an
# empty source file to accept the workspace: `-p margin-server` never builds it, so Tauri's libraries are not needed.
# The same goes for the command line tool in cli.
COPY Cargo.toml Cargo.lock ./
COPY server/Cargo.toml server/
COPY notebook/Cargo.toml notebook/
COPY cli/Cargo.toml cli/
COPY app/src-tauri/Cargo.toml app/src-tauri/
RUN mkdir -p server/src notebook/src cli/src app/src-tauri/src \
    && echo 'fn main() {}' | tee server/src/main.rs > cli/src/main.rs \
    && touch notebook/src/lib.rs app/src-tauri/src/lib.rs \
    && cargo build --release --locked -p margin-server
COPY notebook notebook
COPY server server
# Cargo looks at the time of the files, and the copied ones can be older than the empty ones.
RUN touch notebook/src/lib.rs server/src/main.rs && cargo build --release --locked -p margin-server

# ---- the image that runs
FROM debian:trixie-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/*
COPY --from=server /build/target/release/margin-server /usr/local/bin/margin-server
COPY --from=web /build/dist /app/web
COPY --chmod=755 docker/entrypoint.sh /app/entrypoint.sh
ENV MARGIN_BIND=0.0.0.0:7878 MARGIN_DATA_DIR=/data MARGIN_WEB_DIR=/app/web
RUN mkdir /data
VOLUME /data
EXPOSE 7878
HEALTHCHECK --interval=30s --timeout=5s --start-period=40s --start-interval=2s --retries=3 CMD ["margin-server", "healthcheck"]
# The entry point starts as root only to give the data folder to PUID:PGID. The server never runs as root.
ENTRYPOINT ["/app/entrypoint.sh"]
