# syntax=mirror.gcr.io/docker/dockerfile:1

# Base images come through mirror.gcr.io, Google's cache of Docker Hub, so a
# Docker Hub outage or rate limit doesn't stop the build.

# Frontend assets (public/build).
FROM mirror.gcr.io/library/node:22-bookworm-slim@sha256:bb1bfa8eeb0ecbb463fc52f1b689d147b73f53cc57ab6cf0d22eb27504e27070 AS assets
WORKDIR /src
COPY package.json package-lock.json ./
RUN npm ci
COPY . .
RUN npm run build

# The release binary, with the migrations compiled in.
FROM mirror.gcr.io/library/rust:1-bookworm@sha256:e8e9a26557403bec5a37ba8b0c3f57ec0992f984ade7dee820071ab418a86b85 AS binary
WORKDIR /src
COPY . .
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    cargo build --release --locked && cp target/release/supernova /supernova

FROM mirror.gcr.io/library/debian:bookworm-slim@sha256:e67eeead736ff7bbe258ef088bff683635c561b1fcfefad0806c1df4ab49ce0e
# openssh-client reaches build machines (src/machines/ssh.rs).
# postgresql-client-17 (pg_dump and pg_restore for backups) must match the
# server's major version, so it comes from the PostgreSQL project's own apt
# repository rather than Debian's (15).
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl \
    && install -d /usr/share/postgresql-common/pgdg \
    && curl -fsSo /usr/share/postgresql-common/pgdg/apt.postgresql.org.asc https://www.postgresql.org/media/keys/ACCC4CF8.asc \
    && echo "deb [signed-by=/usr/share/postgresql-common/pgdg/apt.postgresql.org.asc] https://apt.postgresql.org/pub/repos/apt bookworm-pgdg main" \
        > /etc/apt/sources.list.d/pgdg.list \
    && apt-get update \
    && apt-get install -y --no-install-recommends openssh-client postgresql-client-17 \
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
