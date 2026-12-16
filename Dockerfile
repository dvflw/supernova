# syntax=docker/dockerfile:1

# Frontend assets (public/build).
FROM node:22-bookworm-slim AS assets
WORKDIR /src
COPY package.json package-lock.json ./
RUN npm ci
COPY . .
RUN npm run build

# The release binary, with the migrations compiled in.
FROM rust:1-bookworm AS binary
WORKDIR /src
COPY . .
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    cargo build --release --locked && cp target/release/supernova /supernova

FROM debian:bookworm-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 10001 --home /app supernova
WORKDIR /app
COPY --from=binary /supernova /usr/local/bin/supernova
COPY --from=assets /src/public ./public
COPY resources/views ./resources/views
RUN mkdir -p storage/app storage/logs && chown -R supernova storage
USER supernova
ENV APP_ENV=production APP_DEBUG=false SERVER_HOST=0.0.0.0 SERVER_PORT=8000 APP_BASE_PATH=/app
EXPOSE 8000
HEALTHCHECK --interval=15s --timeout=3s --start-period=20s CMD curl -fsS http://127.0.0.1:8000/up || exit 1
CMD ["supernova"]
