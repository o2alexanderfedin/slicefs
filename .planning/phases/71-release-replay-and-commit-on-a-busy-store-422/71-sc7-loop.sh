#!/usr/bin/env bash
# SC7 loop runner (Plan 71-02, D-22, #842).
#
# Usage: 71-sc7-loop.sh RUNS PAR [FILTER]
#   RUNS    number of runs of the slicefs lib test binary
#   PAR     number of runs at the same time (xargs -P)
#   FILTER  libtest filter, default `patient_wait_tests::` (the whole module)
# Env SC7_SKIP: an optional libtest `--skip` filter (for a mutation run).
# Env SC7_TOTAL_CAP: the cap of the whole loop in seconds (default 9000, a test of the cap).
#
# Bounds: each run has a real-time cap of 600 s, the whole loop a cap of
# 150 min (at the cap the runner kills its children and prints `SC7 capped`).
# Each run has its own TMPDIR below one `mktemp -d` folder; the runner deletes
# that folder. It writes no other file. The output replaces the repo, the temp
# folder and the home folder with <repo>, <tmp> and <home>.
#
# Last line: `SC7 runs=<n> failed_runs=<k> g839_failures=<g> other_failures=<o> load=<start>/<end>`.
# Exit 1 if g839_failures or other_failures is above 0, or at the cap.
set -u -o pipefail

RUNS=${1:?usage: 71-sc7-loop.sh RUNS PAR [FILTER]}
PAR=${2:?usage: 71-sc7-loop.sh RUNS PAR [FILTER]}
FILTER=${3:-patient_wait_tests::}
SKIP=${SC7_SKIP:-}
RUN_CAP=600
TOTAL_CAP=${SC7_TOTAL_CAP:-$((150 * 60))}
CARGO=${CARGO:-$HOME/.cargo/bin/cargo}

here=$(cd "$(dirname "$0")" && pwd)
repo=$(git -C "$here" rev-parse --show-toplevel)
cd "$repo" || exit 2
work=$(mktemp -d "${TMPDIR:-/tmp}/sc7.XXXXXX") || exit 2
trap 'rm -rf "$work"' EXIT

load1() { uptime | sed -E 's/.*load averages?: *//' | awk '{ gsub(",", "", $1); print $1 }'; }
clean() { sed -e "s#/private$work#<tmp>#g" -e "s#$work#<tmp>#g" -e "s#$repo#<repo>#g" -e "s#$HOME#<home>#g"; }

load_start=$(load1)

# Build once; find the lib test executable in the JSON of cargo.
if ! "$CARGO" test -p slicefs --lib --no-run --message-format=json > "$work/build.json" 2> "$work/build.err"; then
  clean < "$work/build.err" | tail -20
  echo "SC7 build failed"
  exit 2
fi
bin=$(python3 -I -c '
import json, sys
for line in open(sys.argv[1]):
    try:
        m = json.loads(line)
    except ValueError:
        continue
    t = m.get("target") or {}
    if m.get("reason") == "compiler-artifact" and t.get("name") == "slicefs" and "lib" in t.get("kind", []) and m.get("profile", {}).get("test") and m.get("executable"):
        print(m["executable"])
' "$work/build.json" | tail -1)
if [ -z "$bin" ] || [ ! -x "$bin" ]; then
  echo "SC7 no lib test executable in the cargo output"
  exit 2
fi

if command -v timeout > /dev/null 2>&1; then
  cap="timeout $RUN_CAP"
else
  cap="perl -e 'alarm shift; exec @ARGV' $RUN_CAP"
fi

# One run: its own TMPDIR, its output and exit code in the work folder.
cat > "$work/run.sh" << EOF
#!/usr/bin/env bash
n=\$1
mkdir -p "$work/t\$n"
if [ -n "$SKIP" ]; then
  TMPDIR="$work/t\$n" $cap "$bin" "$FILTER" --skip "$SKIP" > "$work/out.\$n" 2>&1
else
  TMPDIR="$work/t\$n" $cap "$bin" "$FILTER" > "$work/out.\$n" 2>&1
fi
echo \$? > "$work/rc.\$n"
rm -rf "$work/t\$n"
EOF

set -m
xargs -P "$PAR" -n 1 bash "$work/run.sh" < <(seq 1 "$RUNS") &
xpid=$!
set +m
start=$(date +%s)
capped=0
while kill -0 "$xpid" 2> /dev/null; do
  if [ $(($(date +%s) - start)) -ge "$TOTAL_CAP" ]; then
    kill -TERM -- "-$xpid" 2> /dev/null
    sleep 2
    kill -KILL -- "-$xpid" 2> /dev/null
    capped=1
    break
  fi
  sleep 5
done
wait "$xpid" 2> /dev/null

runs=0 failed=0 g839=0 other=0
for n in $(seq 1 "$RUNS"); do
  [ -f "$work/rc.$n" ] || continue
  runs=$((runs + 1))
  rc=$(cat "$work/rc.$n")
  names=$(grep -E '^test .* \.\.\. FAILED$' "$work/out.$n" | sed -E 's/^test (.*) \.\.\. FAILED$/\1/')
  if [ "$rc" = 0 ] && [ -z "$names" ]; then
    echo "RUN $n: ok"
    continue
  fi
  failed=$((failed + 1))
  if [ -z "$names" ]; then
    echo "RUN $n: FAILED (exit $rc, no test result: run cap or crash)"
    other=$((other + 1))
  else
    echo "RUN $n: FAILED $(echo "$names" | tr '\n' ' ')"
    g=$(echo "$names" | grep -c 'g839_')
    t=$(echo "$names" | grep -c .)
    g839=$((g839 + g))
    other=$((other + t - g))
  fi
  # The panic text of each failing test: the first `failures:` block.
  awk '/^failures:$/ { n++; if (n == 2) exit } n == 1' "$work/out.$n" | clean | sed 's/^/    /'
  tail -5 "$work/out.$n" | clean | sed 's/^/    /'
done

[ "$capped" = 1 ] && echo "SC7 capped"
echo "SC7 runs=$runs failed_runs=$failed g839_failures=$g839 other_failures=$other load=$load_start/$(load1)"
[ "$g839" = 0 ] && [ "$other" = 0 ] && [ "$capped" = 0 ] && [ "$runs" = "$RUNS" ]
