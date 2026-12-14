#!/bin/bash
# self-test: offline
# The Homebrew formula of a release (REL-06, #192). The formula lives in the
# slicefs repository (Formula/slicefs.rb, D-03); a user taps the repository by
# its full URL and installs the fully qualified name.
#   formula.sh make VERSION SUMS [--base-url URL]
#       print the formula to stdout. VERSION is the tag (vX.Y.Z[-pre]). SUMS is
#       a SHA256SUMS file ("<sha256>  <name>" lines); it must have exactly one
#       valid line for each of the three archives of the formula:
#       slicefs-V-macos-universal.tar.gz, slicefs-V-linux-x86_64-gnu.tar.gz and
#       slicefs-V-linux-aarch64-gnu.tar.gz (D-04: glibc archives on Linux).
#       Default URL: https://github.com/o2alexanderfedin/slicefs/releases/download/VERSION
#   formula.sh --self-test
set -euo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
. "$HERE/common.sh"

GH_REPO_URL="https://github.com/o2alexanderfedin/slicefs"
VERSION_RE='^v[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?$'
# The base URL goes into Ruby strings: no quote, backslash, space or "#".
BASE_RE='^(https|file)://[A-Za-z0-9._~/%+:@-]+$'

self_test() {
  local self="$HERE/formula.sh" fx="$HERE/testdata/formula"
  echo "formula.sh self-test"
  st_run "make from the fixture sums" 0 "$BASH" "$self" make v1.2.3 "$fx/SHA256SUMS"
  ST_COUNT=$((ST_COUNT + 1))
  if [ "$ST_OUT" = "$(cat "$fx/slicefs-v1.2.3.rb")" ]; then
    echo "  ok: the golden formula text"
  else
    st_fail "the golden formula text"
    diff <(printf '%s\n' "$ST_OUT") "$fx/slicefs-v1.2.3.rb" | sed 's/^/      | /' | head -n 20 || true
  fi
  st_done
}

# sum_of SUMS NAME: the sha256 of NAME in SUMS. Exit 1 when the line is
# missing, doubled or not "<64 lowercase hex>  NAME".
sum_of() {
  local sums="$1" name="$2" n hex
  n=$(awk -v n="$name" '$2 == n || $2 == "*" n' "$sums" | wc -l | tr -d ' ')
  [ "$n" != 0 ] || die "no line for $name in $sums"
  [ "$n" = 1 ] || die "$n lines for $name in $sums (want exactly one)"
  hex=$(awk -v n="$name" '$2 == n || $2 == "*" n {print $1; exit}' "$sums")
  printf '%s\n' "$hex" | grep -Eqx '[0-9a-f]{64}' || die "bad sha256 for $name in $sums: '$hex'"
  awk -v n="$name" 'NF != 2 && ($NF == n || $NF == "*" n) {bad = 1} END {exit bad}' "$sums" \
    || die "bad line for $name in $sums (want '<sha256>  $name')"
  echo "$hex"
}

make_formula() {
  local v="$1" sums="$2" base="$3"
  printf '%s\n' "$v" | grep -Eq "$VERSION_RE" || die "bad version (want vX.Y.Z or vX.Y.Z-pre): '$v'"
  [ -f "$sums" ] || die "no sums file: $sums"
  [ -n "$base" ] || base="$GH_REPO_URL/releases/download/$v"
  base="${base%/}"
  printf '%s\n' "$base" | grep -Eq "$BASE_RE" || die "bad base URL (https:// or file://, no quotes or spaces): '$base'"
  # No version line: Homebrew reads the version from the archive name
  # (brew audit --strict calls an explicit one redundant; brew test checks it).
  local mac x86 arm
  mac=$(sum_of "$sums" "slicefs-$v-macos-universal.tar.gz")
  x86=$(sum_of "$sums" "slicefs-$v-linux-x86_64-gnu.tar.gz")
  arm=$(sum_of "$sums" "slicefs-$v-linux-aarch64-gnu.tar.gz")
  cat <<EOF
# Homebrew formula of SliceFS $v, made by scripts/release/formula.sh
# from the SHA256SUMS file of the release. Do not edit: make it again.
# Install: brew tap o2alexanderfedin/slicefs $GH_REPO_URL
#          brew install o2alexanderfedin/slicefs/slicefs

# Homebrew formulae cannot depend on a cask. The macOS binary loads
# libfuse-t.dylib from /usr/local/lib, where the FUSE-T installer puts it.
class FuseTRequirement < Requirement
  fatal true

  satisfy(build_env: false) { File.exist?("/usr/local/lib/libfuse-t.dylib") }

  def message
    <<~EOS
      SliceFS needs FUSE-T on macOS. Install it first:
        brew install --cask macos-fuse-t/cask/fuse-t
    EOS
  end
end

class Slicefs < Formula
  desc "Deduplicating file system, mounted with FUSE"
  homepage "$GH_REPO_URL"

  # One universal archive for both macOS architectures.
  on_macos do
    depends_on FuseTRequirement

    on_arm do
      url "$base/slicefs-$v-macos-universal.tar.gz"
      sha256 "$mac"
    end
    on_intel do
      url "$base/slicefs-$v-macos-universal.tar.gz"
      sha256 "$mac"
    end
  end

  on_linux do
    on_intel do
      url "$base/slicefs-$v-linux-x86_64-gnu.tar.gz"
      sha256 "$x86"
    end
    on_arm do
      url "$base/slicefs-$v-linux-aarch64-gnu.tar.gz"
      sha256 "$arm"
    end
  end

  def install
    bin.install "slicefs"
    man1.install "slicefs.1"
    man1.install Dir["man/*.1"]
    bash_completion.install "completions/slicefs.bash" => "slicefs"
    zsh_completion.install "completions/_slicefs"
    fish_completion.install "completions/slicefs.fish"
  end

  def caveats
    on_linux do
      <<~EOS
        SliceFS mounts with FUSE 3. Install the fuse3 package of your
        distribution: it gives the fusermount3 tool.
        This build needs a minimum glibc version. The release notes give it:
          $GH_REPO_URL/releases/tag/$v
      EOS
    end
  end

  test do
    assert_match "slicefs #{version}", shell_output("#{bin}/slicefs --version")
  end
end
EOF
}

case "${1:-}" in
  --self-test) self_test ;;
  make)
    shift
    base=""
    case $# in
      2) ;;
      4) [ "$3" = --base-url ] || die "usage: formula.sh make VERSION SUMS [--base-url URL]"; base="$4" ;;
      *) die "usage: formula.sh make VERSION SUMS [--base-url URL]" ;;
    esac
    [ $# = 2 ] || [ -n "$base" ] || die "empty base URL"
    make_formula "$1" "$2" "$base"
    ;;
  *) die "usage: formula.sh make VERSION SUMS [--base-url URL] | --self-test" ;;
esac
