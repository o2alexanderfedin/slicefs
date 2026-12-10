#!/bin/bash
# self-test: offline
# SAFETY-REPORT.md and safety-reports-VERSION.tar.gz from the logs of the
# Safety jobs (REL-04, #186).
#   safety-report.sh VERSION LOGS_DIR OUT_DIR
#     LOGS_DIR has one folder per artifact safety-<job> of safety.yml (8 of them).
#     Writes OUT_DIR/SAFETY-REPORT.md and OUT_DIR/safety-reports-VERSION.tar.gz.
#   safety-report.sh --self-test
# A tool is "pass" only when its log has the final ok line. A missing log, a
# missing ok line or a count that cannot be read stops the script (exit 1).
# Before the pack, the runner and home paths are replaced with <repo> and
# <home>; the script stops when a /home/, /Users/ or /root/ path is left.
# Env: SRC_DIR (the source tree for the skip list; default: the repo),
#      GITHUB_WORKSPACE and HOME (replaced in the logs when set).
set -euo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
. "$HERE/common.sh"

TOOLS="clippy-linux clippy-macos model miri tsan deadlock kani coverage"

# A small source tree with the skip attributes, the TSan skip list, the
# coverage ignore pattern and the unsafe review (made at run time, so no
# fixture .rs file is in the repo).
make_fixture_src() {
  local d="$1"
  mkdir -p "$d/crates/demo/src" "$d/scripts/safety" "$d/scripts/docker-linux-test" "$d/docs/design"
  cat > "$d/crates/demo/src/lib.rs" <<'EOF'
/// A long test is `#[ignore]` and runs by hand (a doc line, not an attribute).
#[test]
#[cfg_attr(miri, ignore = "Miri cannot open a file with O_DIRECT")]
fn opens_direct() {}

#[test]
#[ignore = "needs an S3 server"]
fn s3_put() {}

#[test]
#[ignore]
fn bare() {}
EOF
  cat > "$d/scripts/safety/tsan.sh" <<'EOF'
DEFAULT_LIB_SKIP="
# a false positive in the test helper of the old store
old_store::helper_race
"
EOF
  printf '%s\n' "IGNORE='/(tests|benches|benchmarks|vendor|examples)/'" > "$d/scripts/docker-linux-test/coverage.sh"
  printf '# Unsafe review\n\n- count: crates/demo/src/lib.rs 1\n' > "$d/docs/design/unsafe-review.md"
}

# copy_logs NAME: a copy of the fixture logs in $tmp/NAME.
copy_logs() { rm -rf "$tmp/$1"; cp -R "$HERE/testdata/safety/logs" "$tmp/$1"; }

# replace_in FILE FROM TO: FILE with each line FROM replaced by TO (no sed -i).
replace_in() {
  awk -v from="$2" -v to="$3" '$0 == from { print to; next } { print }' "$1" > "$1.new" && mv "$1.new" "$1"
}

self_test() {
  tmp=$(new_tmpdir)
  trap "rm -rf '$tmp'" EXIT
  local self="$HERE/safety-report.sh" src="$tmp/src"
  make_fixture_src "$src"
  echo "safety-report.sh self-test"
  # The child gets a fixed HOME and no GITHUB_WORKSPACE, so the run on a dev
  # Mac, in Docker (HOME=/root) and on a runner gives the same result.
  run() { env -u GITHUB_WORKSPACE HOME=/home/st-user SRC_DIR="$src" "$BASH" "$self" "$@"; }
  listing() { tar -tzf "$1"; }
  contents() { local d; d=$(new_tmpdir); tar -xzf "$1" -C "$d"; cat "$d"/*/SAFETY-REPORT.md; grep -rh . "$d" || true; rm -rf "$d"; }

  copy_logs ok
  st_run "all tools ok" 0 run v1.2.3 "$tmp/ok" "$tmp/out-ok"
  st_run "the report" 0 cat "$tmp/out-ok/SAFETY-REPORT.md"
  st_has "title" "# Safety report v1.2.3"
  st_has "clippy linux row" "| clippy (linux) | pass |"
  st_has "clippy macos row" "| clippy (macos) | pass |"
  st_has "unsafe row" "| unsafe count | pass | linux files=21 tokens=212; macos files=21 tokens=212 |"
  st_has "model row" "| model (loom) | pass | chunk-store passed=4; slicefs passed=6 |"
  st_has "miri row" "| miri | pass | chunk-store passed=12 ignored=1; metadata passed=80 ignored=4 |"
  st_has "tsan row" "| tsan | pass | targets=3 passed=15 reports=0 |"
  st_has "deadlock row" "| deadlock | pass | long_run max_inflight=8; serialize_off_target ok |"
  st_has "kani row" "| kani | pass | harnesses=2 |"
  st_has "coverage row" "| coverage | pass | floor=90 workspace=95.10 |"
  st_has "coverage per crate" "chunk-store=96.00"
  st_has "toolchain stable" "| stable | 1.100.0 |"
  st_has "toolchain nightly" "| nightly | nightly-2026-02-11 |"
  st_has "toolchain kani" "| kani | 0.68.0 |"
  st_has "coverage tools" "cargo-llvm-cov 0.6.21"
  st_has "miri skip with reason" "| crates/demo/src/lib.rs | 3 | Miri cannot open a file with O_DIRECT |"
  st_has "ignore with reason" "| crates/demo/src/lib.rs | 7 | needs an S3 server |"
  st_has "bare ignore" "| crates/demo/src/lib.rs | 11 | no reason in the attribute |"
  st_hasnt "a doc line is no attribute" "| crates/demo/src/lib.rs | 1 |"
  st_has "tsan skip entry" "| old_store::helper_race | a false positive in the test helper of the old store |"
  st_has "coverage ignore pattern" '/(tests|benches|benchmarks|vendor|examples)/'
  st_run "the tarball" 0 listing "$tmp/out-ok/safety-reports-v1.2.3.tar.gz"
  st_has "report in the tarball" "safety-reports-v1.2.3/SAFETY-REPORT.md"
  st_has "unsafe review in the tarball" "safety-reports-v1.2.3/unsafe-review.md"
  st_has "a log in the tarball" "safety-reports-v1.2.3/logs/safety-kani.log"
  st_has "the clippy macos log" "safety-reports-v1.2.3/logs/safety-clippy-macos.log"
  st_has "lcov in the tarball" "safety-reports-v1.2.3/coverage/lcov.info"
  st_has "html in the tarball" "safety-reports-v1.2.3/coverage/html/index.html"

  # Home and runner paths are replaced.
  copy_logs home
  printf 'warning: unused at /home/runner/work/slicefs/slicefs/crates/x/src/a.rs:3\n' >> "$tmp/home/safety-model/safety-model.log"
  printf 'note: /Users/runner/work/slicefs/slicefs/crates/x/src/b.rs\n' >> "$tmp/home/safety-clippy-macos/safety-clippy-macos.log"
  printf 'Installed to /home/st-user/.cargo/bin/kani\n' >> "$tmp/home/safety-kani/safety-kani.log"
  printf 'cache at /home/runner/.cache/x\n' >> "$tmp/home/safety-tsan/safety-tsan.log"
  st_run "home paths are replaced" 0 run v1.2.3 "$tmp/home" "$tmp/out-home"
  st_run "the tarball text" 0 contents "$tmp/out-home/safety-reports-v1.2.3.tar.gz"
  st_hasnt "no /home/ in the tarball" "/home/"
  st_hasnt "no /Users/ in the tarball" "/Users/"
  st_has "workspace path" "<repo>/crates/x/src/a.rs:3"
  st_has "macOS workspace path" "<repo>/crates/x/src/b.rs"
  st_has "HOME path" "<home>/.cargo/bin/kani"
  st_has "runner home path" "<home>/.cache/x"
  st_run "the report text" 0 cat "$tmp/out-home/SAFETY-REPORT.md"
  st_hasnt "no /home/ in the report" "/home/"

  # A path that the scrub cannot replace stops the script.
  copy_logs root
  printf 'opened /root/x\n' >> "$tmp/root/safety-model/safety-model.log"
  st_run "a /root/ path is left" 1 run v1.2.3 "$tmp/root" "$tmp/out-root"
  st_has "names the path" "/root/x"
  st_run "no files for a failed run" 1 test -e "$tmp/out-root/SAFETY-REPORT.md"

  # Missing and failed tools.
  copy_logs nokani
  rm -rf "$tmp/nokani/safety-kani"
  st_run "a missing kani log" 1 run v1.2.3 "$tmp/nokani" "$tmp/out-nokani"
  st_has "names kani" "kani"
  copy_logs nomiriok
  replace_in "$tmp/nomiriok/safety-miri/safety-miri.log" "MIRI ok" "MIRI FAILED crate=metadata: cargo exit 101"
  st_run "a miri log with no MIRI ok" 1 run v1.2.3 "$tmp/nomiriok" "$tmp/out-nomiriok"
  st_has "names miri" "miri"
  copy_logs noclippy
  replace_in "$tmp/noclippy/safety-clippy-macos/safety-clippy-macos.log" "CLIPPY os=Darwin toolchain=1.100.0 result=ok" "error: could not compile"
  st_run "a clippy macos log with no ok line" 1 run v1.2.3 "$tmp/noclippy" "$tmp/out-noclippy"
  st_has "names clippy macos" "clippy-macos"
  copy_logs tc
  replace_in "$tmp/tc/safety-tsan/safety-tsan.log" "TOOLCHAINS stable=1.100.0 nightly=nightly-2026-02-11 kani=0.68.0" "TOOLCHAINS stable=1.100.0 nightly=nightly-2026-03-01 kani=0.68.0"
  st_run "two different TOOLCHAINS lines" 1 run v1.2.3 "$tmp/tc" "$tmp/out-tc"
  st_has "says so" "TOOLCHAINS"
  copy_logs nocount
  replace_in "$tmp/nocount/safety-kani/safety-kani.log" "KANI ok harnesses=2" "KANI ok harnesses="
  st_run "a count that cannot be read" 1 run v1.2.3 "$tmp/nocount" "$tmp/out-nocount"
  copy_logs nolcov
  rm -f "$tmp/nolcov/safety-coverage/coverage/lcov.info"
  st_run "no lcov file" 1 run v1.2.3 "$tmp/nolcov" "$tmp/out-nolcov"
  st_has "names lcov" "lcov.info"
  st_run "a bad version" 1 run 1.2.3 "$tmp/ok" "$tmp/out-badv"
  st_run "no arguments" 1 run
  st_done
}

case "${1:-}" in
  --self-test) self_test ;;
  *) die "not done" ;;
esac
