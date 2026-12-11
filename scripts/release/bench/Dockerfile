# The image of the release benchmark (scripts/release/bench.sh): a clean
# Debian 12 with no Rust and no libfuse, only the tools that the shipped binary
# and scripts/docker-linux-test/dedup-probe.sh and pool-bench.sh need at run
# time (fusermount3, mountpoint, ps, python3 for the pool-bench clients).
FROM debian:bookworm-slim
RUN apt-get update \
 && apt-get install -y --no-install-recommends fuse3 attr perl util-linux procps python3 \
 && rm -rf /var/lib/apt/lists/*
