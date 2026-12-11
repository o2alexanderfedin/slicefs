#!/bin/bash
# self-test: none (a release build; every leg runs it)
# Build the release binary slicefs for one Rust target, with the release
# features (features.txt). Only the binary: no dev-dependency enters it.
#   build.sh TARGET    the build log goes to stderr; stdout is one line, the path of the binary
# Env: CARGO_TARGET_DIR (default: target/ of the repo), RUST_STABLE (default:
# the pin of safety.yml, read by scripts/safety/toolchains.sh).
# A *-linux-musl target needs musl-gcc (Debian and Ubuntu: musl-tools): ring
# and zstd build C code, and cc-rs looks for a musl compiler with an arch
# prefix that Ubuntu does not have.
set -euo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
. "$HERE/common.sh"

[ $# = 1 ] || die "usage: build.sh TARGET"
target="$1"

. "$REPO_ROOT/scripts/safety/toolchains.sh" >&2
need rustup
need cargo
need_toolchain "$RUST_STABLE" >&2
rustup target add --toolchain "$RUST_STABLE" "$target" </dev/null >&2

case "$target" in
  *-linux-musl)
    need musl-gcc
    cc_var="CC_$(printf '%s' "$target" | tr '-' '_')"
    export "$cc_var=musl-gcc"
    echo "build.sh: $cc_var=musl-gcc" >&2
    ;;
esac

features=$(release_features)
[ -n "$features" ] || die "no feature list in scripts/release/features.txt"

cd "$REPO_ROOT"
cargo +"$RUST_STABLE" build --release --locked -p slicefs-cli --bin slicefs \
  --target "$target" --features "$features" </dev/null >&2

dir="${CARGO_TARGET_DIR:-$REPO_ROOT/target}"
case "$dir" in /*) ;; *) dir="$REPO_ROOT/$dir" ;; esac
bin="$dir/$target/release/slicefs"
[ -x "$bin" ] || die "no binary at $bin"
echo "$bin"
