#!/bin/bash
# self-test: offline
# Make the release archive of one platform (REL-02, #190).
#   package.sh V PLATFORM BIN ASSETS_DIR OUT_DIR
#       writes OUT_DIR/slicefs-V-PLATFORM.tar.gz and prints its path (the only line on stdout)
#   package.sh --self-test
# V is the tag (vX.Y.Z[-pre]). PLATFORM is one of linux-x86_64-musl,
# linux-aarch64-musl, linux-x86_64-gnu, linux-aarch64-gnu, macos-universal.
# ASSETS_DIR is the output of assets.sh (slicefs.1, completions/, man/).
# The archive has one top folder slicefs-V-PLATFORM/ with: slicefs (mode
# 0755), README.md, LICENSE-MIT, LICENSE-APACHE (from the repo root),
# slicefs.1, completions/slicefs.bash, completions/_slicefs,
# completions/slicefs.fish, man/*.1. check-archive.sh checks the same list.
# It runs on macOS (bash 3.2, BSD tar) and on Linux (GNU tar): no tar option
# that only one of them has.
set -euo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
. "$HERE/common.sh"

self_test() {
  local tmp; tmp=$(new_tmpdir)
  trap "rm -rf '$tmp'" EXIT
  local self="$HERE/package.sh" fx="$HERE/testdata/package"
  mkdir "$tmp/out" "$tmp/out2" "$tmp/out3"
  cp "$fx/slicefs" "$tmp/bin"
  chmod 700 "$tmp/bin"
  echo "package.sh self-test"
  st_run "package the fixtures" 0 "$BASH" "$self" v0.1.0 linux-x86_64-musl "$tmp/bin" "$fx/assets" "$tmp/out"
  st_line "prints the archive path" "$(cd "$tmp/out" && pwd)/slicefs-v0.1.0-linux-x86_64-musl.tar.gz"
  st_run "check-archive.sh accepts it" 0 "$BASH" "$HERE/check-archive.sh" \
    "$tmp/out/slicefs-v0.1.0-linux-x86_64-musl.tar.gz" linux-x86_64-musl v0.1.0
  st_has "archive ok" "ARCHIVE ok"
  st_run "a pre-release tag and macos-universal" 0 "$BASH" "$self" v0.2.0-rc.1 macos-universal "$tmp/bin" "$fx/assets" "$tmp/out2"
  st_run "check-archive.sh accepts it" 0 "$BASH" "$HERE/check-archive.sh" \
    "$tmp/out2/slicefs-v0.2.0-rc.1-macos-universal.tar.gz" macos-universal v0.2.0-rc.1
  st_run "an unknown platform" 1 "$BASH" "$self" v0.1.0 linux-riscv64-musl "$tmp/bin" "$fx/assets" "$tmp/out3"
  st_has "names the platform" "linux-riscv64-musl"
  st_run "a bad version form" 1 "$BASH" "$self" 0.1.0 linux-x86_64-musl "$tmp/bin" "$fx/assets" "$tmp/out3"
  mkdir -p "$tmp/noman/completions"
  cp "$fx/assets/completions/"* "$tmp/noman/completions/"
  cp "$fx/assets/slicefs.1" "$tmp/noman/"
  st_run "assets with no man/ pages" 1 "$BASH" "$self" v0.1.0 linux-x86_64-musl "$tmp/bin" "$tmp/noman" "$tmp/out3"
  st_has "names man/" "man/"
  mkdir -p "$tmp/no1/completions" "$tmp/no1/man"
  cp "$fx/assets/completions/"* "$tmp/no1/completions/"
  cp "$fx/assets/man/"* "$tmp/no1/man/"
  st_run "assets with no slicefs.1" 1 "$BASH" "$self" v0.1.0 linux-x86_64-musl "$tmp/bin" "$tmp/no1" "$tmp/out3"
  st_has "names slicefs.1" "slicefs.1"
  cp "$fx/slicefs" "$tmp/noexec"
  chmod 644 "$tmp/noexec"
  st_run "a binary that is not executable" 1 "$BASH" "$self" v0.1.0 linux-x86_64-musl "$tmp/noexec" "$fx/assets" "$tmp/out3"
  st_run "no archive was left for the failed cases" 0 test -z "$(ls -A "$tmp/out3")"
  st_done
}

PLATFORMS="linux-x86_64-musl linux-aarch64-musl linux-x86_64-gnu linux-aarch64-gnu macos-universal"
VERSION_RE='^v[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?$'

package() {
  local v="$1" platform="$2" bin="$3" assets="$4" out="$5" p ok=0 f
  printf '%s\n' "$v" | grep -Eq "$VERSION_RE" || die "bad version (want vX.Y.Z or vX.Y.Z-pre): '$v'"
  for p in $PLATFORMS; do [ "$p" = "$platform" ] && ok=1; done
  [ "$ok" = 1 ] || die "unknown platform: $platform (known: $PLATFORMS)"
  [ -f "$bin" ] && [ -x "$bin" ] || die "not an executable file: $bin"
  for f in slicefs.1 completions/slicefs.bash completions/_slicefs completions/slicefs.fish; do
    [ -s "$assets/$f" ] || die "missing or empty asset: $assets/$f"
  done
  ls "$assets/man/"*.1 >/dev/null 2>&1 || die "no page in $assets/man/"
  for f in README.md LICENSE-MIT LICENSE-APACHE; do
    [ -f "$REPO_ROOT/$f" ] || die "missing file of the repo root: $f"
  done
  [ -d "$out" ] || die "no output folder: $out"
  out="$(cd "$out" && pwd)"

  local name="slicefs-$v-$platform" stage
  stage=$(new_tmpdir)
  trap "rm -rf '$stage'" EXIT
  local top="$stage/$name"
  mkdir -p "$top/completions" "$top/man"
  cp "$bin" "$top/slicefs"
  cp "$REPO_ROOT/README.md" "$REPO_ROOT/LICENSE-MIT" "$REPO_ROOT/LICENSE-APACHE" "$top/"
  cp "$assets/slicefs.1" "$top/"
  cp "$assets/completions/slicefs.bash" "$assets/completions/_slicefs" "$assets/completions/slicefs.fish" "$top/completions/"
  cp "$assets/man/"*.1 "$top/man/"
  # Fixed modes, whatever the umask and the modes of the inputs were.
  find "$top" -type d -exec chmod 755 {} +
  find "$top" -type f -exec chmod 644 {} +
  chmod 755 "$top/slicefs"
  # COPYFILE_DISABLE: BSD tar on macOS adds no ._* files.
  (cd "$stage" && COPYFILE_DISABLE=1 tar -czf "$out/$name.tar.gz" "$name")
  echo "$out/$name.tar.gz"
}

case "${1:-}" in
  --self-test) self_test ;;
  *) [ $# = 5 ] || die "usage: package.sh V PLATFORM BIN ASSETS_DIR OUT_DIR | --self-test"; package "$@" ;;
esac
