# The SliceFS release image (REL-06, #194): Debian slim, fuse3 (fusermount3)
# and the glibc release binary of one architecture. scripts/release/image.sh
# builds it from a release archive: the build context holds <arch>/slicefs.
# The base is pinned by the digest of its multi-arch index (debian:trixie-slim).
# Run a mount with: --device /dev/fuse --cap-add SYS_ADMIN.
FROM debian:trixie-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0
ARG TARGETARCH
ARG VERSION
ARG ARCHIVE_SHA256
RUN apt-get update \
 && apt-get install -y --no-install-recommends fuse3 \
 && rm -rf /var/lib/apt/lists/*
COPY ${TARGETARCH}/slicefs /usr/bin/slicefs
LABEL org.opencontainers.image.source="https://github.com/o2alexanderfedin/slicefs" \
      org.opencontainers.image.version="${VERSION}" \
      org.opencontainers.image.description="SliceFS FUSE binary on Debian slim: mounts, seeds and manages SliceFS volumes" \
      io.github.o2alexanderfedin.slicefs.archive-sha256="${ARCHIVE_SHA256}"
ENTRYPOINT ["slicefs"]
CMD ["--help"]
