#!/bin/bash
# self-test: none (sourced library; the scripts that source it test its functions)
# Shared helpers of scripts/release/*.sh. Use: . "$(dirname "${BASH_SOURCE[0]}")/common.sh"
# The scripts run under /bin/bash 3.2 with BSD tools (macOS) and under bash 5
# with GNU tools (Linux). Rules: no mapfile, no declare -A, no ${x,,}, no
# sed -i, no readlink -f, no stat -c, no date -d, no grep -P; expand a
# maybe-empty array as ${a[@]+"${a[@]}"}; hash with sha256_of.

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"

# cargo is not on the default PATH of a dev Mac.
case ":$PATH:" in
  *":$HOME/.cargo/bin:"*) ;;
  *) [ -d "$HOME/.cargo/bin" ] && PATH="$HOME/.cargo/bin:$PATH" ;;
esac

die() { echo "$(basename "$0"): $*" >&2; exit 1; }

need() { command -v "$1" >/dev/null 2>&1 || die "missing tool: $1"; }

# The hex digest of file $1, nothing else.
sha256_of() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$1" | awk '{print $1}'
  else
    shasum -a 256 "$1" | awk '{print $1}'
  fi
}

# A new empty temporary directory. The caller removes it.
new_tmpdir() { mktemp -d "${TMPDIR:-/tmp}/slicefs-release.XXXXXX"; }

# make_fixture_ws DIR VERSION [OTHER_VERSION]: a cargo workspace of two crates,
# slicefs-cli (VERSION) and other (OTHER_VERSION, default VERSION). Self-tests
# use it, so they never read the real workspace.
make_fixture_ws() {
  local dir="$1" v1="$2" v2="${3:-$2}"
  mkdir -p "$dir/crates/slicefs-cli/src" "$dir/crates/other/src"
  printf '[workspace]\nmembers = ["crates/slicefs-cli", "crates/other"]\nresolver = "2"\n' > "$dir/Cargo.toml"
  printf '[package]\nname = "slicefs-cli"\nversion = "%s"\nedition = "2021"\n' "$v1" > "$dir/crates/slicefs-cli/Cargo.toml"
  printf '[package]\nname = "other"\nversion = "%s"\nedition = "2021"\n' "$v2" > "$dir/crates/other/Cargo.toml"
  : > "$dir/crates/slicefs-cli/src/lib.rs"
  : > "$dir/crates/other/src/lib.rs"
}

# Self-test helpers. st_run DESC WANT_RC CMD...: run CMD, keep its output in
# ST_OUT, count a failure when the exit code is not WANT_RC. st_line DESC
# LINE: ST_OUT has the line LINE. st_has DESC TEXT: ST_OUT contains TEXT.
# st_done: print the result, exit 1 when any case failed.
ST_FAILS=0
ST_COUNT=0
ST_OUT=""
st_fail() { ST_FAILS=$((ST_FAILS + 1)); echo "  FAIL: $1"; }
st_run() {
  local desc="$1" want="$2" rc=0
  shift 2
  ST_COUNT=$((ST_COUNT + 1))
  if ST_OUT=$("$@" 2>&1 </dev/null); then rc=0; else rc=$?; fi
  if [ "$rc" = "$want" ]; then
    echo "  ok: $desc"
  else
    st_fail "$desc (exit $rc, want $want)"
    printf '%s\n' "$ST_OUT" | sed 's/^/      | /' | head -n 12
  fi
}
st_line() {
  ST_COUNT=$((ST_COUNT + 1))
  if printf '%s\n' "$ST_OUT" | grep -Fxq -- "$2"; then echo "  ok: $1"; else st_fail "$1 (no line: $2)"; fi
}
st_has() {
  ST_COUNT=$((ST_COUNT + 1))
  if printf '%s\n' "$ST_OUT" | grep -Fq -- "$2"; then echo "  ok: $1"; else st_fail "$1 (no text: $2)"; fi
}
st_hasnt() {
  ST_COUNT=$((ST_COUNT + 1))
  if printf '%s\n' "$ST_OUT" | grep -Fq -- "$2"; then st_fail "$1 (unexpected text: $2)"; else echo "  ok: $1"; fi
}
st_done() {
  if [ "$ST_FAILS" -ne 0 ]; then
    echo "SELFTEST FAILED: $(basename "$0") $ST_FAILS of $ST_COUNT cases"
    exit 1
  fi
  echo "SELFTEST $(basename "$0") ok cases=$ST_COUNT"
}

# The cargo workspace to read: WORKSPACE_DIR, else the repo (self-tests set it to a fixture).
workspace_dir() { echo "${WORKSPACE_DIR:-$REPO_ROOT}"; }

# "name version" of every workspace member, one per line.
workspace_versions() {
  need cargo; need jq
  cargo metadata --no-deps --format-version 1 --locked --manifest-path "$(workspace_dir)/Cargo.toml" </dev/null \
    | jq -r '.packages[] | "\(.name) \(.version)"'
}

# The version of the crate slicefs-cli (what `slicefs --version` prints).
cli_version() {
  local v
  v=$(workspace_versions | awk '$1 == "slicefs-cli" {print $2}')
  [ -n "$v" ] || die "no crate slicefs-cli in $(workspace_dir)"
  echo "$v"
}

# The cargo feature list of the release binaries: the first line of
# features.txt that is not a comment.
release_features() {
  grep -v -e '^#' -e '^[[:space:]]*$' "$REPO_ROOT/scripts/release/features.txt" | head -n 1
}

# owner/name of the GitHub repository: REPO, GITHUB_REPOSITORY, else gh.
repo_name() {
  if [ -n "${REPO:-}" ]; then echo "$REPO"
  elif [ -n "${GITHUB_REPOSITORY:-}" ]; then echo "$GITHUB_REPOSITORY"
  else ${GH:-gh} repo view --json nameWithOwner --jq .nameWithOwner </dev/null
  fi
}
