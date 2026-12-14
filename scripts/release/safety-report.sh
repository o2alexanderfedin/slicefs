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
  st_has "unsafe row" "| unsafe count | pass | linux files=34 tokens=135; macos files=34 tokens=135 |"
  st_has "model row" "| model (loom) | pass | chunk-store passed=1; slicefs passed=10 |"
  st_has "miri row" "| miri | pass | chunk-store passed=29 ignored=0; metadata passed=18 ignored=1 |"
  st_has "tsan row" "| tsan | pass | targets=10 passed=114 reports=0 |"
  st_has "deadlock row" "| deadlock | pass | long_run max_inflight=8; serialize_off_target ok |"
  st_has "kani row" "| kani | pass | harnesses=9 |"
  st_has "coverage row" "| coverage | pass | floor=95.00 workspace=95.20 |"
  st_has "coverage per crate" "chunk-store=96.22"
  st_has "toolchain stable" "| stable | 1.100.0 |"
  st_has "toolchain nightly" "| nightly | nightly-2026-02-11 |"
  st_has "toolchain kani" "| kani | 0.68.0 |"
  st_has "coverage tools" "cargo-llvm-cov 0.9.2"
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
  copy_logs srctext
  printf '<pre>        format!(&quot;{}/root/{}&quot;, prefix, name)</pre>\n' >> "$tmp/srctext/safety-coverage/coverage/html/index.html"
  st_run "source text {}/root/{} in the HTML is no home path" 0 run v1.2.3 "$tmp/srctext" "$tmp/out-srctext"
  copy_logs htmlroot
  printf '<pre>/root/src/crates/a.rs</pre>\n' >> "$tmp/htmlroot/safety-coverage/coverage/html/index.html"
  st_run "a /root/ path in the HTML" 1 run v1.2.3 "$tmp/htmlroot" "$tmp/out-htmlroot"
  copy_logs linkroot
  printf 'note: link arguments -L/root/x/lib\n' >> "$tmp/linkroot/safety-tsan/safety-tsan.log"
  st_run "a /root/ path after a letter in a log" 1 run v1.2.3 "$tmp/linkroot" "$tmp/out-linkroot"
  st_has "names it" "-L/root/x/lib"
  copy_logs htmlname
  mkdir -p "$tmp/htmlname/safety-coverage/coverage/html/coverage/home/u"
  printf '<html></html>\n' > "$tmp/htmlname/safety-coverage/coverage/html/coverage/home/u/a.rs.html"
  st_run "a home path as an HTML folder name" 1 run v1.2.3 "$tmp/htmlname" "$tmp/out-htmlname"
  st_has "names the file" "coverage/home/u"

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
  replace_in "$tmp/nocount/safety-kani/safety-kani.log" "KANI ok harnesses=9" "KANI ok harnesses="
  st_run "a count that cannot be read" 1 run v1.2.3 "$tmp/nocount" "$tmp/out-nocount"
  copy_logs nolcov
  rm -f "$tmp/nolcov/safety-coverage/coverage/lcov.info"
  st_run "no lcov file" 1 run v1.2.3 "$tmp/nolcov" "$tmp/out-nolcov"
  st_has "names lcov" "lcov.info"
  st_run "a bad version" 1 run 1.2.3 "$tmp/ok" "$tmp/out-badv"
  st_run "no arguments" 1 run
  st_done
}

# ---- the report ----

FAILS=""
fail() { FAILS="$FAILS
  $1"; }
ROWS=""
row() { ROWS="$ROWS| $1 | $2 | $3 |
"; }

# log_of TOOL: the log file of artifact safety-TOOL, or nothing.
log_of() {
  [ -d "$LOGS/safety-$1" ] || return 0
  find "$LOGS/safety-$1" -type f -name "safety-$1.log" | head -n 1
}

# has LOG REGEX: LOG has a line that matches the extended REGEX.
has() { grep -Eq -- "$2" "$1"; }

# result OK: "pass" or "fail".
result() { if [ "$1" = 1 ]; then echo pass; else echo fail; fi; }

tool_clippy() { # OS (linux | macos)
  local os="$1" log ok=0 counts
  log=$(log_of "clippy-$os")
  [ -n "$log" ] || { fail "clippy-$os: no log (artifact safety-clippy-$os)"; row "clippy ($os)" fail "no log"; return; }
  counts=$(sed -n -E 's/^CLIPPY (os=[^ ]+ toolchain=[^ ]+) result=ok$/\1/p' "$log" | head -n 1)
  if [ -n "$counts" ]; then ok=1; else fail "clippy-$os: no final line 'CLIPPY ... result=ok'"; fi
  row "clippy ($os)" "$(result $ok)" "${counts:-none}"
}

tool_unsafe() {
  local os log line counts="" ok=1
  for os in linux macos; do
    log=$(log_of "clippy-$os")
    [ -n "$log" ] || { ok=0; continue; }   # the clippy row names the missing log
    line=$(sed -n -E 's/^UNSAFE (files=[0-9]+ tokens=[0-9]+) result=ok$/\1/p' "$log" | head -n 1)
    if [ -z "$line" ]; then fail "unsafe ($os): no line 'UNSAFE files=N tokens=N result=ok'"; ok=0; continue; fi
    counts="${counts:+$counts; }$os $line"
  done
  row "unsafe count" "$(result $ok)" "${counts:-none}"
}

tool_model() {
  local log counts ok=0
  log=$(log_of model)
  [ -n "$log" ] || { fail "model: no log (artifact safety-model)"; row "model (loom)" fail "no log"; return; }
  counts=$(sed -n -E 's/^MODEL crate=([^ ]+) passed=([0-9]+)$/\1 passed=\2/p' "$log" | awk 'BEGIN { ORS = "" } { if (NR > 1) print "; "; print }')
  if ! has "$log" '^MODEL ok$'; then fail "model: no final line 'MODEL ok'"
  elif [ -z "$counts" ]; then fail "model: no count line 'MODEL crate=<c> passed=<n>'"
  else ok=1; fi
  row "model (loom)" "$(result $ok)" "${counts:-none}"
}

tool_miri() {
  local log counts ok=0 n all
  log=$(log_of miri)
  [ -n "$log" ] || { fail "miri: no log (artifact safety-miri)"; row miri fail "no log"; return; }
  counts=$(sed -n -E 's/^MIRI crate=([^ ]+) passed=([0-9]+) ignored=([0-9]+) secs=[0-9]+$/\1 passed=\2 ignored=\3/p' "$log" | awk 'BEGIN { ORS = "" } { if (NR > 1) print "; "; print }')
  all=$(grep -cE '^MIRI crate=[^ ]+ passed=' "$log" || true)
  n=$(grep -cE '^MIRI crate=[^ ]+ passed=[0-9]+ ignored=[0-9]+ secs=[0-9]+$' "$log" || true)
  if ! has "$log" '^MIRI ok$'; then fail "miri: no final line 'MIRI ok'"
  elif [ "$n" = 0 ] || [ "$n" != "$all" ]; then fail "miri: a count line 'MIRI crate=<c> passed=<n> ignored=<n> secs=<n>' cannot be read"
  else ok=1; fi
  row miri "$(result $ok)" "${counts:-none}"
}

tool_tsan() {
  local log counts ok=0 all n
  log=$(log_of tsan)
  [ -n "$log" ] || { fail "tsan: no log (artifact safety-tsan)"; row tsan fail "no log"; return; }
  all=$(grep -cE '^TSAN target=' "$log" || true)
  n=$(grep -cE '^TSAN target=[^ ]+ result=ok reports=0 secs=[0-9]+ passed=[0-9]+ exit=0$' "$log" || true)
  counts=$(sed -n -E 's/^TSAN target=[^ ]+ result=ok reports=([0-9]+) secs=[0-9]+ passed=([0-9]+) exit=0$/\2 \1/p' "$log" \
    | awk '{ p += $1; r += $2; n++ } END { if (n) printf "targets=%d passed=%d reports=%d", n, p, r }')
  if ! has "$log" '^TSAN ok$'; then fail "tsan: no final line 'TSAN ok'"
  elif [ "$all" = 0 ] || [ "$n" != "$all" ]; then fail "tsan: a line 'TSAN target=...' is not ok or cannot be read"
  else ok=1; fi
  row tsan "$(result $ok)" "${counts:-none}"
}

tool_deadlock() {
  local log ok=0 inflight
  log=$(log_of deadlock)
  [ -n "$log" ] || { fail "deadlock: no log (artifact safety-deadlock)"; row deadlock fail "no log"; return; }
  inflight=$(sed -n -E 's/^DEADLOCK long_run=ok max_inflight=([0-9]+) secs=[0-9]+$/\1/p' "$log" | head -n 1)
  if ! has "$log" '^DEADLOCK ok$'; then fail "deadlock: no final line 'DEADLOCK ok'"
  elif [ -z "$inflight" ]; then fail "deadlock: no line 'DEADLOCK long_run=ok max_inflight=<n> secs=<n>'"
  elif ! has "$log" '^DEADLOCK serialize_off_target=ok secs=[0-9]+$'; then fail "deadlock: no line 'DEADLOCK serialize_off_target=ok'"
  else ok=1; fi
  row deadlock "$(result $ok)" "long_run max_inflight=${inflight:-none}; serialize_off_target $([ "$ok" = 1 ] && echo ok || echo none)"
}

tool_kani() {
  local log ok=0 n
  log=$(log_of kani)
  [ -n "$log" ] || { fail "kani: no log (artifact safety-kani)"; row kani fail "no log"; return; }
  n=$(sed -n -E 's/^KANI ok harnesses=([0-9]+)$/\1/p' "$log" | head -n 1)
  if [ -n "$n" ]; then ok=1; else fail "kani: no final line 'KANI ok harnesses=<n>'"; fi
  row kani "$(result $ok)" "harnesses=${n:-none}"
}

tool_coverage() {
  local log ok=0 floor ws dir
  log=$(log_of coverage)
  [ -n "$log" ] || { fail "coverage: no log (artifact safety-coverage)"; row coverage fail "no log"; return; }
  floor=$(sed -n -E 's/^COVERAGE floor=([0-9.]+) result=ok$/\1/p' "$log" | head -n 1)
  ws=$(sed -n -E 's/^COVERAGE tests workspace=([0-9.]+)( .*)?$/\1/p' "$log" | head -n 1)
  dir=$(dirname "$log")/coverage
  if [ -z "$floor" ]; then fail "coverage: no final line 'COVERAGE floor=<f> result=ok'"
  elif [ -z "$ws" ]; then fail "coverage: no line 'COVERAGE tests workspace=<x> ...'"
  else ok=1; fi
  [ -f "$dir/lcov.info" ] || { fail "coverage: no coverage/lcov.info in artifact safety-coverage"; ok=0; }
  [ -f "$dir/html/index.html" ] || { fail "coverage: no coverage/html/index.html in artifact safety-coverage"; ok=0; }
  row coverage "$(result $ok)" "floor=${floor:-none} workspace=${ws:-none}"
}

# The summary lines of each log, for the details part of the report.
summary_lines() {
  local t log
  for t in $TOOLS; do
    log=$(log_of "$t")
    [ -n "$log" ] || continue
    printf '### %s\n\n```text\n' "$t"
    grep -E '^(TOOLCHAINS|CLIPPY|UNSAFE|MODEL|MIRI|TSAN|DEADLOCK|KANI|COVERAGE) |^coverage: cargo-llvm-cov ' "$log" || true
    printf '```\n\n'
  done
}

# The skip attributes in crates/: "kind<TAB>file<TAB>line<TAB>reason", sorted.
skip_attrs() {
  (cd "$SRC" && grep -rnE --include='*.rs' --exclude-dir=target '^[[:space:]]*#\[(cfg_attr\(miri, ignore|ignore)' crates </dev/null || true) \
    | LC_ALL=C sort -t: -k1,1 -k2,2n \
    | awk '{
        file = $0; sub(/:.*/, "", file)
        rest = substr($0, length(file) + 2); ln = rest; sub(/:.*/, "", ln)
        text = substr(rest, length(ln) + 2)
        kind = (text ~ /cfg_attr\(miri/) ? "miri" : "ignore"
        reason = "no reason in the attribute"
        if (match(text, /ignore = ".*"/)) reason = substr(text, RSTART + 10, RLENGTH - 11)
        gsub(/\|/, "\\&#124;", reason)
        printf "%s\t%s\t%s\t%s\n", kind, file, ln, reason
      }'
}

# Lines (not comments) that name a skip attribute: the list above must have all of them.
skip_mentions() { # PATTERN
  (cd "$SRC" && grep -rnE --include='*.rs' --exclude-dir=target "$1" crates </dev/null || true) \
    | awk '{ t = $0; sub(/^[^:]*:[^:]*:/, "", t); if (t !~ /^[[:space:]]*\/\//) n++ } END { print n + 0 }'
}

# The TSan skip list of tsan.sh: "filter<TAB>reason".
tsan_skips() {
  awk '
    /^DEFAULT_LIB_SKIP="/ { on = 1; found = 1; sub(/^DEFAULT_LIB_SKIP="/, "") }
    on {
      line = $0; last = 0
      if (line ~ /"[[:space:]]*$/) { sub(/"[[:space:]]*$/, "", line); last = 1 }
      if (line ~ /^[[:space:]]*#/) { r = line; sub(/^[[:space:]]*#[[:space:]]*/, "", r); reason = (reason == "" ? r : reason " " r) }
      else if (line !~ /^[[:space:]]*$/) { gsub(/^[[:space:]]+|[[:space:]]+$/, "", line); printf "%s\t%s\n", line, (reason == "" ? "no reason line" : reason); reason = "" }
      if (last) exit
    }
    END { if (!found) exit 3 }' "$SRC/scripts/safety/tsan.sh"
}

# A home or user path. The check of the logs, the report and all file names
# uses HOME_PATH_RE. The coverage HTML pages hold the source text, which can
# have such a word inside code, for example format!("{}/root/{}"); there the
# check uses HTML_HOME_PATH_RE, which matches only at the start of a path.
HOME_PATH_RE='/home/|/Users/|/root/'
HTML_HOME_PATH_RE='(^|[^[:alnum:]_.}-])/(home|Users|root)/'

# The sed program that replaces runner and home paths.
esc_ere() { printf '%s' "$1" | sed -e 's/[][\.*^$+?(){}|]/\\&/g'; }
SCRUB=()
scrub_setup() {
  if [ -n "${GITHUB_WORKSPACE:-}" ] && [ "$GITHUB_WORKSPACE" != / ]; then
    SCRUB+=(-e "s|$(esc_ere "$GITHUB_WORKSPACE")|<repo>|g")
  fi
  SCRUB+=(-e 's#/(home|Users)/runner/work/[^/[:space:]]+/[^/[:space:]]+#<repo>#g')
  SCRUB+=(-e 's#/(home|Users)/runner#<home>#g')
  if [ -n "${HOME:-}" ] && [ "$HOME" != / ]; then
    SCRUB+=(-e "s|$(esc_ere "$HOME")|<home>|g")
  fi
}
scrub_tree() { # DIR: every text file in DIR
  local f
  find "$1" -type f | while IFS= read -r f; do
    grep -Iq . "$f" 2>/dev/null || continue
    sed -E "${SCRUB[@]}" "$f" > "$f.scrub" && mv "$f.scrub" "$f"
  done
}

make_report() {
  local version="$1" commit="$2" tc stable nightly kani covtools ignore t
  local attrs miri_rows ign_rows miri_n ign_n tsan_list tsan_n
  tool_clippy linux; tool_clippy macos; tool_unsafe; tool_model; tool_miri
  tool_tsan; tool_deadlock; tool_kani; tool_coverage

  # Toolchains: every TOOLCHAINS line of every log must be the same.
  tc=$(for t in $TOOLS; do l=$(log_of "$t"); [ -n "$l" ] && grep -E '^TOOLCHAINS ' "$l"; done | LC_ALL=C sort -u || true)
  if [ -z "$tc" ]; then fail "toolchains: no TOOLCHAINS line in any log"
  elif [ "$(printf '%s\n' "$tc" | wc -l | tr -d ' ')" != 1 ]; then fail "toolchains: the TOOLCHAINS lines differ: $(printf '%s' "$tc" | tr '\n' ';')"; fi
  tc=$(printf '%s\n' "$tc" | head -n 1)
  stable=$(printf '%s\n' "$tc" | sed -n -E 's/.* stable=([^ ]+).*/\1/p')
  nightly=$(printf '%s\n' "$tc" | sed -n -E 's/.* nightly=([^ ]+).*/\1/p')
  kani=$(printf '%s\n' "$tc" | sed -n -E 's/.* kani=([^ ]+).*/\1/p')
  covtools=""
  l=$(log_of coverage)
  [ -z "$l" ] || covtools=$(sed -n -E 's/^coverage: (cargo-llvm-cov .*)$/\1/p' "$l" | head -n 1)
  [ -n "$l" ] && [ -z "$covtools" ] && fail "coverage: no line 'coverage: cargo-llvm-cov ...' (the tool versions)"

  # The skip list.
  attrs=$(skip_attrs)
  miri_rows=$(printf '%s\n' "$attrs" | awk -F'\t' '$1 == "miri" { printf "| %s | %s | %s |\n", $2, $3, $4 }')
  ign_rows=$(printf '%s\n' "$attrs" | awk -F'\t' '$1 == "ignore" { printf "| %s | %s | %s |\n", $2, $3, $4 }')
  miri_n=$(printf '%s' "$miri_rows" | grep -c '^|' || true)
  ign_n=$(printf '%s' "$ign_rows" | grep -c '^|' || true)
  [ "$miri_n" = "$(skip_mentions 'cfg_attr\(miri, ignore')" ] \
    || fail "skip list: a line with cfg_attr(miri, ignore is not in the list (an attribute that does not start its line?)"
  [ "$ign_n" = "$(skip_mentions '#\[ignore')" ] \
    || fail "skip list: a line with #[ignore is not in the list (an attribute that does not start its line?)"
  [ -f "$SRC/scripts/safety/tsan.sh" ] || die "no scripts/safety/tsan.sh in $SRC"
  tsan_list=$(tsan_skips) || fail "tsan: no DEFAULT_LIB_SKIP list in scripts/safety/tsan.sh"
  tsan_n=$(printf '%s' "$tsan_list" | grep -c . || true)
  ignore=$(sed -n "s/^IGNORE='\(.*\)'\$/\1/p" "$SRC/scripts/docker-linux-test/coverage.sh" | head -n 1)
  [ -n "$ignore" ] || fail "coverage: no IGNORE pattern in scripts/docker-linux-test/coverage.sh"

  cat <<EOF
# Safety report $version

Commit: \`$commit\`.

This report comes from the logs of the jobs of the Safety workflow
(\`.github/workflows/safety.yml\`) of the release run. A tool has the result
"pass" only when its log has the last "ok" line of its script. The full logs,
the coverage report (HTML and lcov) and the review of each \`unsafe\` block are
in \`safety-reports-$version.tar.gz\`.

## Results

| Tool | Result | Counts |
|---|---|---|
$ROWS
## Toolchains

| Toolchain | Version |
|---|---|
| stable | $stable |
| nightly | $nightly |
| kani | $kani |
| coverage tools | $covtools |

## Summary lines of each job

$(summary_lines)

## Skipped and ignored tests

These lists come from the source tree of the commit above.

### Tests that Miri does not run: \`cfg_attr(miri, ignore)\` ($miri_n)

| File | Line | Reason |
|---|---|---|
$miri_rows

### Ignored tests: \`#[ignore]\` ($ign_n)

An ignored test runs only by hand.

| File | Line | Reason |
|---|---|---|
$ign_rows

### TSan skip list ($tsan_n)

EOF
  if [ "$tsan_n" = 0 ]; then
    echo "None: the list DEFAULT_LIB_SKIP in \`scripts/safety/tsan.sh\` is empty."
  else
    printf '| Test filter | Reason |\n|---|---|\n'
    printf '%s\n' "$tsan_list" | awk -F'\t' '{ printf "| %s | %s |\n", $1, $2 }'
  fi
  cat <<EOF

### Coverage

The coverage numbers do not count the files whose path matches
\`$ignore\` (tests, benchmarks, vendored code and examples).
EOF
}

main() {
  [ $# -eq 3 ] || die "usage: safety-report.sh VERSION LOGS_DIR OUT_DIR | --self-test"
  local version="$1" out="$3" commit tmpd pack bad names t
  printf '%s\n' "$version" | grep -Eq '^v[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?$' || die "bad version (want vX.Y.Z or vX.Y.Z-pre): '$version'"
  [ -d "$2" ] || die "no logs folder: $2"
  LOGS="$(cd "$2" && pwd)"
  SRC="${SRC_DIR:-$REPO_ROOT}"
  [ -f "$SRC/docs/design/unsafe-review.md" ] || die "no docs/design/unsafe-review.md in $SRC"
  commit="${GITHUB_SHA:-$(git -C "$SRC" rev-parse HEAD 2>/dev/null || echo unknown)}"

  tmpd=$(new_tmpdir)
  trap "rm -rf '$tmpd'" EXIT
  pack="$tmpd/safety-reports-$version"
  mkdir -p "$pack/logs" "$pack/coverage"
  # Not in a subshell: make_report collects the failures in FAILS.
  make_report "$version" "$commit" > "$pack/SAFETY-REPORT.md"
  if [ -n "$FAILS" ]; then
    echo "SAFETY-REPORT FAILED:$FAILS" >&2
    exit 1
  fi
  for t in $TOOLS; do cp "$(log_of "$t")" "$pack/logs/safety-$t.log"; done
  cp "$LOGS/safety-coverage/coverage/lcov.info" "$pack/coverage/lcov.info"
  cp -R "$LOGS/safety-coverage/coverage/html" "$pack/coverage/html"
  cp "$SRC/docs/design/unsafe-review.md" "$pack/unsafe-review.md"

  scrub_setup
  scrub_tree "$pack"
  bad=$( { grep -rnE "$HOME_PATH_RE" --exclude-dir=html "$pack" || true; grep -rnE "$HTML_HOME_PATH_RE" "$pack/coverage/html" || true; } \
    | sed "s|^$tmpd/||" | cut -c 1-300 | head -n 20)
  names=$(cd "$tmpd" && find "safety-reports-$version" | grep -E "$HOME_PATH_RE" | head -n 20 || true)
  if [ -n "$bad$names" ]; then
    echo "SAFETY-REPORT FAILED: a home or user path is left after the scrub:" >&2
    [ -z "$bad" ] || printf '%s\n' "$bad" >&2
    [ -z "$names" ] || printf 'file name: %s\n' "$names" >&2
    exit 1
  fi

  mkdir -p "$out"
  COPYFILE_DISABLE=1 tar -czf "$tmpd/safety-reports-$version.tar.gz" -C "$tmpd" "safety-reports-$version"
  cp "$pack/SAFETY-REPORT.md" "$out/SAFETY-REPORT.md"
  mv "$tmpd/safety-reports-$version.tar.gz" "$out/safety-reports-$version.tar.gz"
  echo "SAFETY-REPORT ok version=$version tools=$(echo $TOOLS | wc -w | tr -d ' ') out=$out"
}

case "${1:-}" in
  --self-test) self_test ;;
  *) main "$@" ;;
esac
