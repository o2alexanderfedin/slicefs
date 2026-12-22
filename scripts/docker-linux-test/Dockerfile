# Pinned to RUST_STABLE in .github/workflows/safety.yml, so that the coverage gate and
# the ci.yml Linux job do not change with a new Rust release. Change both together.
FROM rust:1.100.0-bookworm
RUN apt-get update -q && apt-get install -y -q libfuse-dev fuse pkg-config attr jq && rm -rf /var/lib/apt/lists/*
# Coverage (Phase 21.2, TSAFE-05, mode `coverage` of run.sh): llvm-tools for the
# image toolchain and cargo-llvm-cov from its release tarball, pinned to one
# version. LLVM_COV_SHA256 is the SHA-256 of that tarball (the same value as the
# digest GitHub shows for the release asset); change both together.
RUN rustup component add llvm-tools-preview
# The channel of vendor/fuser/rust-toolchain, so that mode test and all of run.sh download no toolchain.
RUN rustup toolchain install 1.85 --profile minimal
ARG LLVM_COV_VERSION=0.9.2
ARG LLVM_COV_SHA256=1e0ed5c64f11e9217f7b9d7c776b3125eab26f27d49313919c909881a2fc7cff
RUN curl -fsSL --retry 5 --retry-delay 5 --retry-all-errors -o /tmp/llvm-cov.tar.gz \
      "https://github.com/taiki-e/cargo-llvm-cov/releases/download/v${LLVM_COV_VERSION}/cargo-llvm-cov-x86_64-unknown-linux-gnu.tar.gz" \
 && echo "${LLVM_COV_SHA256}  /tmp/llvm-cov.tar.gz" | sha256sum -c - \
 && tar -xzf /tmp/llvm-cov.tar.gz -C /usr/local/cargo/bin cargo-llvm-cov \
 && rm /tmp/llvm-cov.tar.gz
# cargo-nextest from its release tarball, pinned the same way: coverage runs the
# test binaries through it (cargo llvm-cov show-env, then cargo nextest run), so
# the binaries run at the same time and not one after another.
# NEXTEST_SHA256 is the SHA-256 of that tarball; change both together.
ARG NEXTEST_VERSION=0.9.152
ARG NEXTEST_SHA256=d039b43c3e0958441b6ad0a39c8884d018b3d2e8fb9928f209074b1100b5e17a
RUN curl -fsSL --retry 5 --retry-delay 5 --retry-all-errors -o /tmp/nextest.tar.gz \
      "https://github.com/nextest-rs/nextest/releases/download/cargo-nextest-${NEXTEST_VERSION}/cargo-nextest-${NEXTEST_VERSION}-x86_64-unknown-linux-gnu.tar.gz" \
 && echo "${NEXTEST_SHA256}  /tmp/nextest.tar.gz" | sha256sum -c - \
 && tar -xzf /tmp/nextest.tar.gz -C /usr/local/cargo/bin cargo-nextest \
 && rm /tmp/nextest.tar.gz
# slicecache (a build cache) from its release tarball, pinned the same way. run.sh switches it on.
# SLICECACHE_SHA256 is the SHA-256 of that tarball; change both together.
ARG SLICECACHE_VERSION=0.2.0
ARG SLICECACHE_SHA256=fc58a9f99c9c9faf3346cb3a33cb663d648db8ed21ab2277cabc49989da2762d
RUN curl -fsSL --retry 5 --retry-delay 5 --retry-all-errors -o /tmp/slicecache.tar.gz \
      "https://github.com/o2alexanderfedin/slicecache/releases/download/v${SLICECACHE_VERSION}/slicecache-x86_64-unknown-linux-gnu.tar.gz" \
 && echo "${SLICECACHE_SHA256}  /tmp/slicecache.tar.gz" | sha256sum -c - \
 && mkdir /opt/slicecache && tar -xzf /tmp/slicecache.tar.gz -C /opt/slicecache --strip-components=1 \
 && rm /tmp/slicecache.tar.gz
WORKDIR /src
