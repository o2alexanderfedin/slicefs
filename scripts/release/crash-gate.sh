#!/bin/bash
# self-test: offline
# The crash test gate of a release (owner rule 2026-12-10): crash.yml is not
# needed before a merge, but it must pass on develop before the real release.
#   crash-gate.sh BRANCH SHA
#     The newest completed run of crash.yml on BRANCH must have the conclusion
#     success, and its head commit must be in SHA (SHA is that commit or a
#     later one: GitHub compare status "identical" or "ahead").
#   crash-gate.sh --self-test
# Env: ENFORCE (true in a release run: a failed check exits 1; any other value:
# the script prints a note and exits 0), REPO or GITHUB_REPOSITORY (owner/name),
# GH (default gh). The job token needs "actions: read" for the run list.
# Only manual and push runs on BRANCH count: the nightly run starts from the
# copy of crash.yml on main, so GitHub lists it under main.
# Last line: "CRASH ok run=<id> sha=<head> branch=<BRANCH>" or "CRASH note: <why>".
set -euo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
. "$HERE/common.sh"

self_test() {
  local tmp; tmp=$(new_tmpdir)
  trap "rm -rf '$tmp'" EXIT
  local self="$HERE/crash-gate.sh" sha=2222222222222222222222222222222222222222 old=1111111111111111111111111111111111111111
  cat > "$tmp/gh" <<'STUB'
#!/bin/bash
[ -z "${STUB_DOWN:-}" ] || { echo "gh: Internal Server Error (HTTP 500)" >&2; exit 1; }
case "$1 $2" in
  "run list") cat "$STUB_RUNS" ;;
  "api repos/"*) printf '{"status":"%s"}\n' "$STUB_COMPARE" ;;
  *) echo "gh stub: unexpected: $*" >&2; exit 99 ;;
esac
STUB
  chmod +x "$tmp/gh"
  runs() { printf '[{"databaseId":42,"conclusion":"%s","headSha":"%s"}]\n' "$1" "$old" > "$tmp/runs.json"; }
  cg() { # ENFORCE COMPARE [VAR=VALUE...]
    local e="$1" c="$2"; shift 2
    env GH="$tmp/gh" REPO=selftest/selftest STUB_RUNS="$tmp/runs.json" STUB_COMPARE="$c" ENFORCE="$e" "$@" \
      "$BASH" "$self" develop "$sha"
  }
  echo "crash-gate.sh self-test"
  runs success
  st_run "a passed run in the release commit" 0 cg true ahead
  st_has "last line" "CRASH ok run=42 sha=$old branch=develop"
  st_run "a passed run on the release commit" 0 cg true identical
  st_run "a passed run that is not in the release commit" 1 cg true diverged
  st_has "says so" "not in $sha"
  st_run "a passed run on a later commit" 1 cg true behind
  runs failure
  st_run "a failed run" 1 cg true ahead
  st_has "names the run" "run 42"
  st_run "a failed run, not a release" 0 cg false ahead
  st_has "a note" "CRASH note:"
  echo '[]' > "$tmp/runs.json"
  st_run "no completed run" 1 cg true ahead
  st_has "says so" "no completed crash.yml run"
  runs success
  st_run "gh fails" 1 cg true ahead STUB_DOWN=1
  st_run "gh fails, not a release" 0 cg false ahead STUB_DOWN=1
  st_has "a note" "CRASH note:"
  st_run "a bad SHA" 1 env GH="$tmp/gh" REPO=selftest/selftest ENFORCE=true "$BASH" "$self" develop 1234
  st_done
}

# A failed check: exit 1 in a release run, else a note.
miss() {
  if [ "${ENFORCE:-}" = true ]; then die "$*"; fi
  echo "CRASH note: $* (not a release run: no stop)"
  exit 0
}

gate() {
  local branch="$1" sha="$2" gh="${GH:-gh}" repo runs id conclusion head status
  printf '%s\n' "$sha" | grep -Eq '^[0-9a-f]{40}$' || die "SHA must be 40 hex digits: '$sha'"
  printf '%s\n' "$branch" | grep -Eq '^[A-Za-z0-9._/-]+$' || die "bad branch name: '$branch'"
  repo=$(repo_name)
  runs=$("$gh" run list --repo "$repo" --workflow crash.yml --branch "$branch" --status completed --limit 1 \
    --json databaseId,conclusion,headSha 2>&1 </dev/null) || miss "cannot read the crash.yml runs on $branch: $runs"
  [ "$(printf '%s\n' "$runs" | jq 'length')" -ge 1 ] || miss "no completed crash.yml run on $branch"
  id=$(printf '%s\n' "$runs" | jq -r '.[0].databaseId')
  conclusion=$(printf '%s\n' "$runs" | jq -r '.[0].conclusion')
  head=$(printf '%s\n' "$runs" | jq -r '.[0].headSha')
  [ "$conclusion" = success ] || miss "the newest completed crash.yml run on $branch (run $id, $head) has the conclusion '$conclusion'"
  status=$("$gh" api "repos/$repo/compare/$head...$sha" 2>&1 </dev/null) \
    || miss "cannot compare $head with $sha: $status"
  status=$(printf '%s\n' "$status" | jq -r .status) || miss "no status in the compare answer"
  case "$status" in
    identical|ahead) ;;
    *) miss "the crash.yml run $id tested $head, which is not in $sha (compare: $status)" ;;
  esac
  echo "CRASH ok run=$id sha=$head branch=$branch"
}

case "${1:-}" in
  --self-test) self_test ;;
  -*|'') die "usage: crash-gate.sh BRANCH SHA | --self-test" ;;
  *) [ $# = 2 ] || die "usage: crash-gate.sh BRANCH SHA"; gate "$1" "$2" ;;
esac
