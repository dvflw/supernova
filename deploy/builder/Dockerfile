# The image every build MicroVM boots from: Buildah plus the scripts that
# Supernova runs in it (see src/microvm.rs). Published as
# ghcr.io/dvflw/supernova:builder by .github/workflows/image.yml.
FROM mirror.gcr.io/library/alpine:3.22@sha256:49340b346798875b5592e5d420241f2f9cfba5f47e62ebb1446a1b34734e898f

RUN apk add --no-cache buildah netavark aardvark-dns curl tar gzip ca-certificates

COPY sn-build sn-start sn-poll /usr/local/bin/

# Nothing runs until Supernova calls sn-start; the MicroVM is deleted after
# each build.
CMD ["sleep", "infinity"]
