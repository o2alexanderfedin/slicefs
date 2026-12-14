#!/bin/bash
# self-test: offline
# Make the Linux packages from the glibc release archives (REL-06, #193).
#   packages.sh V IN_DIR OUT_DIR
#       prints the path of each package file, one per line, then
#       "PACKAGES ok version=V files=N"
#   packages.sh --self-test
# V is the tag (vX.Y.Z[-pre]). IN_DIR has one folder per gnu leg of
# release-linux.yml, as actions/download-artifact writes them:
#   IN_DIR/pkg-linux-<arch>-gnu/slicefs-V-linux-<arch>-gnu.tar.gz
#   IN_DIR/pkg-linux-<arch>-gnu/min-glibc-linux-<arch>-gnu.txt
# OUT_DIR gets four files: slicefs-V-linux-<x86_64|aarch64>.<deb|rpm>.
# No musl package (D-04, D-10). No second compile: the packages
# hold the binary, the man pages (gzipped here) and the shell completions of
# the archive. The config is packaging/nfpm.yaml.
# nfpm: the NFPM env var, else the pinned Linux release of nfpm for the host
# arch, downloaded to a temporary folder and checked against the pinned
# sha256 before it is extracted. NFPM_URL_BASE changes the download folder
# (the self-test uses it). CARGO_TOML changes the file that gives the
# description and the field that rpm requires (the self-test uses it).
set -euo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
. "$HERE/common.sh"

NFPM_VERSION=2.49.0
NFPM_SHA256_X86_64=2afaa5ffb5e3493402e31e7c67a5a1fb42133e3f66fc315ca0051934125561c7 # nfpm_2.49.0_Linux_x86_64.tar.gz
NFPM_SHA256_ARM64=d4eee71839e92c68cbd3b101640bad32d2856fc551acae0635be9118e48c9d9c  # nfpm_2.49.0_Linux_arm64.tar.gz
NFPM_URL_DEFAULT="https://github.com/goreleaser/nfpm/releases/download/v$NFPM_VERSION"

# Package metadata (owner answer Q-6 of plan 51-01). No field has an email address.
PKG_MAINTAINER_VALUE=o2alexanderfedin
PKG_HOMEPAGE_VALUE=https://github.com/o2alexanderfedin/slicefs

ARCHES="x86_64 aarch64"
FORMATS="deb rpm"
VERSION_RE='^v[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?$'

self_test() {
  local tmp; tmp=$(new_tmpdir)
  trap "rm -rf '$tmp'" EXIT
  local self="$HERE/packages.sh" fx="$HERE/testdata/packages" a v o
  echo "packages.sh self-test"
  cp "$HERE/testdata/package/slicefs" "$tmp/bin"
  chmod 755 "$tmp/bin"
  # Fixture inputs: the archives of both gnu platforms, min-glibc 2.34 and 2.35.
  for v in v1.2.3 v1.2.3-rc.1; do
    for a in x86_64 aarch64; do
      mkdir -p "$tmp/in-$v/pkg-linux-$a-gnu"
      "$BASH" "$HERE/package.sh" "$v" "linux-$a-gnu" "$tmp/bin" "$HERE/testdata/package/assets" \
        "$tmp/in-$v/pkg-linux-$a-gnu" >/dev/null
    done
    echo 2.34 > "$tmp/in-$v/pkg-linux-x86_64-gnu/min-glibc-linux-x86_64-gnu.txt"
    echo 2.35 > "$tmp/in-$v/pkg-linux-aarch64-gnu/min-glibc-linux-aarch64-gnu.txt"
  done
  run() { # LOG CMD...: packages.sh with the stub nfpm and the fixture Cargo.toml
    local log="$1"; shift
    env NFPM="$fx/nfpm" STUB_LOG="$log" CARGO_TOML="$fx/Cargo.toml" "$BASH" "$self" "$@"
  }
  st_run "package the fixtures with the stub nfpm" 0 run "$tmp/log" v1.2.3 "$tmp/in-v1.2.3" "$tmp/out"
  o="$(cd "$tmp/out" && pwd)"
  for a in x86_64 aarch64; do
    st_line "prints the $a deb path" "$o/slicefs-v1.2.3-linux-$a.deb"
    st_line "prints the $a rpm path" "$o/slicefs-v1.2.3-linux-$a.rpm"
  done
  st_line "last line" "PACKAGES ok version=v1.2.3 files=4"
  st_run "exactly the four files" 0 test "$(ls "$tmp/out" | tr '\n' ' ')" = \
    "slicefs-v1.2.3-linux-aarch64.deb slicefs-v1.2.3-linux-aarch64.rpm slicefs-v1.2.3-linux-x86_64.deb slicefs-v1.2.3-linux-x86_64.rpm "
  st_run "amd64 first, arm64 last" 0 sh -c "head -n 1 '$tmp/log' | grep -q ' ARCH=amd64 ' && tail -n 1 '$tmp/log' | grep -q ' ARCH=arm64 '"
  st_run "read the stub log" 0 cat "$tmp/log"
  st_has "x86_64 deb: amd64, VERSION without v, its own min glibc" \
    "fmt=deb target=slicefs-v1.2.3-linux-x86_64.deb ARCH=amd64 VERSION=1.2.3 MIN_GLIBC=2.34 "
  st_has "x86_64 rpm" "fmt=rpm target=slicefs-v1.2.3-linux-x86_64.rpm ARCH=amd64 VERSION=1.2.3 MIN_GLIBC=2.34 "
  st_has "aarch64 deb: arm64, its own min glibc" \
    "fmt=deb target=slicefs-v1.2.3-linux-aarch64.deb ARCH=arm64 VERSION=1.2.3 MIN_GLIBC=2.35 "
  st_has "aarch64 rpm" "fmt=rpm target=slicefs-v1.2.3-linux-aarch64.rpm ARCH=arm64 VERSION=1.2.3 MIN_GLIBC=2.35 "
  st_has "the man pages are gzipped, slicefs.1 with them" "MAN=slicefs-mount.1.gz slicefs-stats.1.gz slicefs.1.gz "
  st_has "maintainer and homepage (Q-6)" \
    "MAINTAINER=o2alexanderfedin HOMEPAGE=https://github.com/o2alexanderfedin/slicefs "
  st_has "description from [package] of the fixture Cargo.toml" \
    "DESCRIPTION=Fixture description of the CLI — for the self-test MAN="
  st_has "the field that rpm requires, from [package]" 'CFG=license: "Fixture-1.0 OR Other-2.0"'
  st_hasnt "not the authors key" "Fixture Author"
  st_hasnt "not a key of another section" "not this one"
  st_run "a pre-release tag" 0 run "$tmp/log-rc" v1.2.3-rc.1 "$tmp/in-v1.2.3-rc.1" "$tmp/out-rc"
  st_line "last line" "PACKAGES ok version=v1.2.3-rc.1 files=4"
  st_run "read the stub log" 0 cat "$tmp/log-rc"
  st_has "VERSION keeps the pre-release part" "target=slicefs-v1.2.3-rc.1-linux-aarch64.rpm ARCH=arm64 VERSION=1.2.3-rc.1 "
  # Refusals.
  cp -R "$tmp/in-v1.2.3" "$tmp/no-arc"
  rm "$tmp/no-arc/pkg-linux-aarch64-gnu/slicefs-v1.2.3-linux-aarch64-gnu.tar.gz"
  st_run "no aarch64 archive" 1 run "$tmp/log-x" v1.2.3 "$tmp/no-arc" "$tmp/out-x"
  st_has "names it" "slicefs-v1.2.3-linux-aarch64-gnu.tar.gz"
  cp -R "$tmp/in-v1.2.3" "$tmp/no-glibc"
  rm "$tmp/no-glibc/pkg-linux-x86_64-gnu/min-glibc-linux-x86_64-gnu.txt"
  st_run "no min-glibc file" 1 run "$tmp/log-x" v1.2.3 "$tmp/no-glibc" "$tmp/out-x"
  st_has "names it" "min-glibc-linux-x86_64-gnu.txt"
  st_run "a version with no v" 1 run "$tmp/log-x" 1.2.3 "$tmp/in-v1.2.3" "$tmp/out-x"
  st_run "a version with a shell character" 1 run "$tmp/log-x" 'v1.2.3;id' "$tmp/in-v1.2.3" "$tmp/out-x"
  sed 's/^description = "Fixture/description = "mail a@b about the fixture/' "$fx/Cargo.toml" > "$tmp/at.toml"
  st_run "a description with an @" 1 env NFPM="$fx/nfpm" STUB_LOG="$tmp/log-x" CARGO_TOML="$tmp/at.toml" \
    "$BASH" "$self" v1.2.3 "$tmp/in-v1.2.3" "$tmp/out-x"
  st_has "says why" "no email address"
  # The pin check: a tarball with another sha256 is refused (no NFPM set).
  mkdir "$tmp/fake"
  echo "not nfpm" > "$tmp/fake/nfpm"
  for a in x86_64 arm64; do (cd "$tmp/fake" && tar -czf "nfpm_${NFPM_VERSION}_Linux_$a.tar.gz" nfpm); done
  st_run "a download that is not the pinned nfpm" 1 env -u NFPM NFPM_URL_BASE="file://$tmp/fake" \
    CARGO_TOML="$fx/Cargo.toml" "$BASH" "$self" v1.2.3 "$tmp/in-v1.2.3" "$tmp/out-x"
  st_has "refused" "refused"
  st_run "the failed cases wrote no package" 0 test -z "$(ls -A "$tmp/out-x" 2>/dev/null)"
  st_done
}

# The value of KEY in the [package] section of the toml file $1.
cargo_package_key() {
  awk -v key="$2" '
    /^\[/ { sec = $0; next }
    sec == "[package]" && $0 ~ "^" key "[ \t]*=" {
      v = $0; sub(/^[^=]*=[ \t]*"/, "", v); sub(/"[ \t]*$/, "", v); print v; exit
    }' "$1"
}

# The path of an nfpm binary: NFPM, else the pinned download (checked) in
# the new folder $1.
get_nfpm() {
  if [ -n "${NFPM:-}" ]; then echo "$NFPM"; return; fi
  local dir="$1" file want
  case "$(uname -m)" in
    x86_64|amd64) file="nfpm_${NFPM_VERSION}_Linux_x86_64.tar.gz"; want="$NFPM_SHA256_X86_64" ;;
    aarch64|arm64) file="nfpm_${NFPM_VERSION}_Linux_arm64.tar.gz"; want="$NFPM_SHA256_ARM64" ;;
    *) die "no pinned nfpm for the host arch $(uname -m); set NFPM" ;;
  esac
  need curl
  mkdir "$dir"
  curl -fsSL -o "$dir/$file" "${NFPM_URL_BASE:-$NFPM_URL_DEFAULT}/$file" </dev/null \
    || die "download failed: ${NFPM_URL_BASE:-$NFPM_URL_DEFAULT}/$file"
  local got; got=$(sha256_of "$dir/$file")
  [ "$got" = "$want" ] || die "sha256 of $file is $got, the pin is $want: refused"
  [ "$(uname -s)" = Linux ] || die "the pinned nfpm is a Linux binary; run on Linux or set NFPM"
  tar -xzf "$dir/$file" -C "$dir" nfpm
  echo "$dir/nfpm"
}

packages() {
  local v="$1" in="$2" out="$3" a f g d top fmt pkg goarch n=0
  printf '%s\n' "$v" | grep -Eq "$VERSION_RE" || die "bad version (want vX.Y.Z or vX.Y.Z-pre): '$v'"
  [ -d "$in" ] || die "no such folder: $in"
  for a in $ARCHES; do
    d="$in/pkg-linux-$a-gnu"
    for f in "$d/slicefs-$v-linux-$a-gnu.tar.gz" "$d/min-glibc-linux-$a-gnu.txt"; do
      [ -f "$f" ] || die "missing input: $f"
    done
    grep -Eqx '[0-9]+\.[0-9]+' "$d/min-glibc-linux-$a-gnu.txt" \
      || die "bad value in $d/min-glibc-linux-$a-gnu.txt: $(cat "$d/min-glibc-linux-$a-gnu.txt")"
  done

  # Metadata from the [package] section of the CLI crate (Q-6).
  local toml="${CARGO_TOML:-$REPO_ROOT/crates/slicefs-cli/Cargo.toml}" desc rpmf
  [ -f "$toml" ] || die "no such file: $toml"
  desc=$(cargo_package_key "$toml" description)
  rpmf=$(cargo_package_key "$toml" license)
  [ -n "$desc" ] || die "no description in [package] of $toml"
  printf '%s\n' "$rpmf" | grep -Eqx '[A-Za-z0-9 .()+-]+' || die "bad or no license value in [package] of $toml: '$rpmf'"
  case "$desc$PKG_MAINTAINER_VALUE$PKG_HOMEPAGE_VALUE" in
    *@*) die "a metadata value has '@'; the packages carry no email address" ;;
  esac

  mkdir -p "$out"
  out="$(cd "$out" && pwd)"
  local stage; stage=$(new_tmpdir)
  trap "rm -rf '$stage'" EXIT
  sed "s/__PKG_RPM_FIELD__/$rpmf/" "$HERE/packaging/nfpm.yaml" > "$stage/nfpm.yaml"
  local nfpm; nfpm=$(get_nfpm "$stage/nfpm-download")

  for a in $ARCHES; do
    d="$in/pkg-linux-$a-gnu"
    g=$(cat "$d/min-glibc-linux-$a-gnu.txt")
    mkdir "$stage/$a"
    tar -xzf "$d/slicefs-$v-linux-$a-gnu.tar.gz" -C "$stage/$a"
    top="$stage/$a/slicefs-$v-linux-$a-gnu"
    for f in slicefs slicefs.1 completions/slicefs.bash completions/_slicefs completions/slicefs.fish; do
      [ -s "$top/$f" ] || die "the archive of $a has no $f"
    done
    ls "$top/man/"*.1 >/dev/null 2>&1 || die "the archive of $a has no man/*.1"
    mv "$top/slicefs.1" "$top/man/"
    gzip -9n "$top/man/"*.1
    case "$a" in x86_64) goarch=amd64 ;; aarch64) goarch=arm64 ;; esac
    for fmt in $FORMATS; do
      pkg="$out/slicefs-$v-linux-$a.$fmt"
      env ARCH="$goarch" VERSION="${v#v}" SRC="$top" MIN_GLIBC="$g" \
        PKG_MAINTAINER="$PKG_MAINTAINER_VALUE" PKG_HOMEPAGE="$PKG_HOMEPAGE_VALUE" PKG_DESCRIPTION="$desc" \
        "$nfpm" package -f "$stage/nfpm.yaml" -p "$fmt" -t "$pkg" </dev/null >&2 \
        || die "nfpm failed for $(basename "$pkg")"
      [ -s "$pkg" ] || die "nfpm wrote no $pkg"
      echo "$pkg"
      n=$((n + 1))
    done
  done
  echo "PACKAGES ok version=$v files=$n"
}

case "${1:-}" in
  --self-test) self_test ;;
  *) [ $# = 3 ] || die "usage: packages.sh V IN_DIR OUT_DIR | --self-test"; packages "$@" ;;
esac
