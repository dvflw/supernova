# The image every build MicroVM boots from: Buildah plus the scripts that
# Supernova runs in it (see src/microvm.rs). Published as
# ghcr.io/dvflw/supernova:builder by .github/workflows/image.yml.
# Trivy scans Next.js images before they deploy (sn-build). Pinned by digest;
# Dependabot updates it.
FROM mirror.gcr.io/aquasec/trivy:0.77.0@sha256:6c905f47039ccead7e05e9c452b9a880e02d5a410d7eb6b70fa71fd9f7f54a36 AS trivy

FROM mirror.gcr.io/library/alpine:3.22@sha256:49340b346798875b5592e5d420241f2f9cfba5f47e62ebb1446a1b34734e898f

RUN apk add --no-cache buildah netavark aardvark-dns curl tar gzip zstd socat ca-certificates

COPY --from=trivy /usr/local/bin/trivy /usr/local/bin/trivy
COPY sn-build sn-start sn-poll /usr/local/bin/

# Nothing runs until Supernova calls sn-start; the MicroVM is deleted after
# each build.
CMD ["sleep", "infinity"]
