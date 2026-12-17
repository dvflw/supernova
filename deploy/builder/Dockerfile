# The image every build MicroVM boots from: Buildah plus the scripts that
# Supernova runs in it (see src/microvm.rs). Published as
# ghcr.io/dvflw/supernova:builder by .github/workflows/image.yml.
FROM mirror.gcr.io/library/alpine:3.25@sha256:deacde40308b959536d03736c06b3d40e090189155a25fe244ec5c606cf9dc2e

RUN apk add --no-cache buildah netavark aardvark-dns curl tar gzip ca-certificates

COPY sn-build sn-start sn-poll /usr/local/bin/

# Nothing runs until Supernova calls sn-start; the MicroVM is deleted after
# each build.
CMD ["sleep", "infinity"]
