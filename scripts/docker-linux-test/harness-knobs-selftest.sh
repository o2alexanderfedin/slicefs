#!/bin/bash
# Self-check of the docker command of `run.sh harness` (Phase 73, plan 73-01).
# It needs no Docker and no cargo: a stub named `docker` is first on PATH. The
# stub writes the arguments of a `docker run` (one per line) to a file and exits 0.
# The check runs `run.sh harness s7_budget_baseline` in several cases and reads that file.
# Run it by hand:  bash scripts/docker-linux-test/harness-knobs-selftest.sh
# Last line on success: SELFTEST harness-knobs ok cases=<n>. On a failed check it
# prints SELFTEST harness-knobs FAIL: <case>: <what> and exits 1.
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
T=$(mktemp -d "${TMPDIR:-/tmp}/harness-knobs.XXXXXX")
trap 'rm -rf "$T"' EXIT
mkdir "$T/bin"
cat > "$T/bin/docker" <<'EOF'
#!/bin/bash
if [ "${1:-}" = run ]; then printf '%s\n' "$@" > "$STUB_OUT"; fi
exit 0
EOF
chmod +x "$T/bin/docker"

CASES=0
fail() { echo "SELFTEST harness-knobs FAIL: $1: $2"; exit 1; }

# run_case <out-file> [VAR=value ...]: runs run.sh harness with only the named
# HARNESS_* variables set; prints the exit code of run.sh.
run_case() {
  local out=$1; shift
  rm -f "$out"
  local rc=0
  env -u HARNESS_WRITE_BPS -u HARNESS_THROTTLE_DEV -u HARNESS_TMPDIR_VOL \
    STUB_OUT="$out" PATH="$T/bin:$PATH" "$@" \
    "$HERE/run.sh" harness s7_budget_baseline >/dev/null 2>"$T/stderr" || rc=$?
  echo "$rc"
}

# has_pair <file> <a> <b>: the tokens a and b are adjacent in the file.
has_pair() {
  awk -v a="$2" -v b="$3" 'prev == a && $0 == b { f = 1 } { prev = $0 } END { exit !f }' "$1"
}
# index_of <file> <token>: line number of the first line equal to token, or 0.
index_of() {
  awk -v t="$2" '$0 == t { print NR; f = 1; exit } END { if (!f) print 0 }' "$1"
}
# strip_pairs <file> <a> <b> ...: the argv without the adjacent pairs a b (one
# pair per two arguments), one token per line.
strip_pairs() {
  local f=$1; shift
  awk -v pairs="$*" '
    BEGIN { n = split(pairs, p, " ") }
    { tok[NR] = $0 }
    END {
      for (i = 1; i <= NR; i++) {
        skip = 0
        for (j = 1; j < n; j += 2) if (tok[i] == p[j] && tok[i+1] == p[j+1]) { skip = 1; break }
        if (skip) { i++; continue }
        print tok[i]
      }
    }' "$f"
}

# ---- case A: all knobs unset
A=$T/argv-a
rc=$(run_case "$A")
[ "$rc" = 0 ] || fail A "run.sh exit $rc, want 0"
[ -s "$A" ] || fail A "docker run was not called"
# Every S7 variable passed with -e is on the positive list (a removed variable fails here).
prev=""
while IFS= read -r tok; do
  if [ "$prev" = -e ]; then
    case "$tok" in
      S7_FILE_MIB|S7_WRITE_MIB|S7_COMMIT_SECS|S7_SERIALIZE|S7_FLUSHER|S7_THREADS) ;;
      S7_*) fail A "unexpected S7 variable passed with -e: $tok" ;;
    esac
  fi
  prev=$tok
done < "$A"
has_pair "$A" -e S7_THREADS || fail A "the pair -e S7_THREADS is missing"
[ "$(index_of "$A" slicefs-fusetest)" -gt 0 ] || fail A "no image name slicefs-fusetest"
[ "$(tail -n 2 "$A" | head -n 1)" = harness ] || fail A "second last token is not harness"
[ "$(tail -n 1 "$A")" = s7_budget_baseline ] || fail A "last token is not s7_budget_baseline"
grep -qx -- '--device-write-bps' "$A" && fail A "--device-write-bps is present"
grep -q '^TMPDIR=' "$A" && fail A "a TMPDIR= token is present"
grep -q '/s7tmp' "$A" && fail A "a /s7tmp token is present"
CASES=$((CASES + 1))

echo "SELFTEST harness-knobs ok cases=$CASES"
