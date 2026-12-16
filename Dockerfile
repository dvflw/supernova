# syntax=mirror.gcr.io/docker/dockerfile:1

# Base images come through mirror.gcr.io, Google's cache of Docker Hub, so a
# Docker Hub outage or rate limit doesn't stop the build.

# Frontend assets (public/build).
FROM mirror.gcr.io/library/node:22-bookworm-slim AS assets
WORKDIR /src
COPY package.json package-lock.json ./
RUN npm ci
COPY . .
RUN npm run build

# The release binary, with the migrations compiled in.
FROM mirror.gcr.io/library/rust:1-bookworm AS binary
WORKDIR /src
COPY . .
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    cargo build --release --locked && cp target/release/supernova /supernova

FROM mirror.gcr.io/library/debian:bookworm-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 10001 --home /app supernova
WORKDIR /app
COPY --from=binary /supernova /usr/local/bin/supernova
# The BuildKit client; the builder container sends site builds to buildkitd.
COPY --from=mirror.gcr.io/moby/buildkit:v0.35.2 /usr/bin/buildctl /usr/local/bin/buildctl
COPY --from=assets /src/public ./public
COPY resources/views ./resources/views
RUN mkdir -p storage/app storage/logs && chown -R supernova storage
USER supernova
# Set by the image workflow; the dashboard shows them in the sidebar. Declared
# late so a new commit doesn't invalidate the cached layers above.
ARG SUPERNOVA_COMMIT=""
ARG SUPERNOVA_BUILT_AT=""
ENV APP_ENV=production APP_DEBUG=false SERVER_HOST=0.0.0.0 SERVER_PORT=8000 APP_BASE_PATH=/app \
    SUPERNOVA_COMMIT=$SUPERNOVA_COMMIT SUPERNOVA_BUILT_AT=$SUPERNOVA_BUILT_AT
EXPOSE 8000
HEALTHCHECK --interval=15s --timeout=3s --start-period=20s CMD curl -fsS http://127.0.0.1:8000/up || exit 1
CMD ["supernova"]
