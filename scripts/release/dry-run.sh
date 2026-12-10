#!/bin/bash
# self-test: offline
# Dispatch a DRY RUN of release.yml on a branch and prove that it wrote no
# release, no draft and no tag (CONTEXT [Release rule]). It runs on the
# owner's machine with the owner's gh.
#   dry-run.sh BRANCH [--version V] [--expect success|failure] [--failed-job NAME]
#   dry-run.sh --self-test
# Env: DRY_RUN_OUT (evidence folder, default a new temp dir), DRY_RUN_POLL_S
# (default 60), DRY_RUN_WAIT_MIN (default 120), FIND_POLL_S (5), FIND_WAIT_S
# (180), REPO (owner/name), GH and GIT (replace the tools; the self-test puts
# stubs there). The only call that starts anything is `gh workflow run` with
# `-f mode=dry-run`. This script never uses mode release, never dispatches on
# main, and never writes a release or a tag.
set -euo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
. "$HERE/common.sh"

self_test() {
  local tmp; tmp=$(new_tmpdir)
  trap 'rm -rf "$tmp"' EXIT
  local self="$HERE/dry-run.sh" n=0 sha=1111111111111111111111111111111111111111
  for t in gh git; do
    printf '#!/bin/bash\nexec "%s" "%s" "$@"\n' "$BASH" "$HERE/testdata/dry-run/$t-stub.sh" > "$tmp/$t"
    chmod +x "$tmp/$t"
  done
  # mkcase NAME: a fixture folder in which every snapshot is the same and the run is good.
  mkcase() {
    local d="$tmp/$1"; mkdir -p "$d/out"
    : > "$d/release-list.before"; : > "$d/release-list.after"
    : > "$d/api-releases.before"; : > "$d/api-releases.after"
    printf 'aaaa\trefs/tags/v2.0.0\n' > "$d/tags.before"; cp "$d/tags.before" "$d/tags.after"
    echo "$sha" > "$d/local-head"
    printf '%s\trefs/heads/feature/x\n' "$sha" > "$d/remote-head"
    printf '[{"databaseId":1,"headSha":"%s"}]\n' "$sha" > "$d/run-list.before"
    printf '[{"databaseId":2,"headSha":"%s"},{"databaseId":1,"headSha":"%s"}]\n' "$sha" "$sha" > "$d/run-list.after"
    printf '{"status":"completed","conclusion":"success","headSha":"%s","jobs":[{"name":"plan","conclusion":"success"},{"name":"tag","conclusion":"skipped"}]}\n' "$sha" > "$d/run-view.json"
    : > "$d/log"
    echo "$d"
  }
  dr() { # CASEDIR ARGS...  (env from CASEDIR; extra env in DR_ENV)
    local d="$1"; shift
    env GH="$tmp/gh" GIT="$tmp/git" STUB_DIR="$d" STUB_LOG="$d/log" REPO=selftest/selftest \
      DRY_RUN_OUT="$d/out" DRY_RUN_POLL_S=0 DRY_RUN_WAIT_MIN="${DRY_RUN_WAIT_MIN:-1}" FIND_POLL_S=0 FIND_WAIT_S=1 \
      "$BASH" "$self" "$@"
  }
  echo "dry-run.sh self-test"
  local d
  d=$(mkcase good)
  st_run "same snapshots, write jobs skipped" 0 dr "$d" feature/x
  st_has "DRYRUN ok line" "DRYRUN ok run=2 sha=$sha conclusion=success releases=unchanged tags=unchanged write-jobs=skipped"
  # The log has one write-like call: the dispatch, with mode=dry-run.
  if grep -E '^gh (workflow run|run list|run view|release list|api repos/selftest/selftest/releases|repo view)' "$d/log" >/dev/null \
     && [ "$(grep -c -v -E '^(gh (workflow run|run list|run view|release list|api repos/selftest/selftest/releases --paginate|repo view)|git (rev-parse|ls-remote))' "$d/log")" = 0 ] \
     && [ "$(grep -c '^gh workflow run' "$d/log")" = 1 ] \
     && grep -q '^gh workflow run release.yml --ref feature/x -f mode=dry-run$' "$d/log" \
     && ! grep -q 'mode=release' "$d/log"; then
    ST_COUNT=$((ST_COUNT + 1)); echo "  ok: the stub log has read calls and one dispatch with mode=dry-run"
  else
    ST_COUNT=$((ST_COUNT + 1)); st_fail "the stub log has an unexpected call"; sed 's/^/      | /' "$d/log"
  fi
  d=$(mkcase version)
  st_run "with --version" 0 dr "$d" feature/x --version v0.1.1
  if grep -q '^gh workflow run release.yml --ref feature/x -f mode=dry-run -f version=v0.1.1$' "$d/log"; then
    ST_COUNT=$((ST_COUNT + 1)); echo "  ok: version is passed with -f version="
  else
    ST_COUNT=$((ST_COUNT + 1)); st_fail "version is not passed"
  fi
  d=$(mkcase badversion)
  st_run "a bad version is refused before any gh call" 1 dr "$d" feature/x --version 1.2
  [ ! -s "$d/log" ] && { ST_COUNT=$((ST_COUNT + 1)); echo "  ok: no tool call"; } || { ST_COUNT=$((ST_COUNT + 1)); st_fail "tool call before the refusal"; }

  d=$(mkcase draft)
  printf '77\tv9.9.9\ttrue\n' > "$d/api-releases.after"
  st_run "a draft appears" 1 dr "$d" feature/x
  st_has "says what changed" "DRYRUN FAILED: releases or tags changed"
  d=$(mkcase release)
  echo '{"tagName":"v9.9.9","isDraft":false}' > "$d/release-list.after"
  st_run "a release appears" 1 dr "$d" feature/x
  d=$(mkcase tag)
  printf 'bbbb\trefs/tags/v9.9.9\n' >> "$d/tags.after"
  st_run "a new tag appears" 1 dr "$d" feature/x
  st_has "says what changed" "DRYRUN FAILED: releases or tags changed"
  d=$(mkcase tagjob)
  sed -i.bak 's/"tag","conclusion":"skipped"/"tag","conclusion":"success"/' "$d/run-view.json"
  st_run "job tag ran" 1 dr "$d" feature/x
  st_has "names the job" "write job tag"
  d=$(mkcase nowrite)
  sed -i.bak 's/,{"name":"tag","conclusion":"skipped"}//' "$d/run-view.json"
  st_run "no write job in the run" 1 dr "$d" feature/x
  d=$(mkcase running)
  sed -i.bak 's/"completed"/"in_progress"/; s/"conclusion":"success","headSha"/"conclusion":"","headSha"/' "$d/run-view.json"
  DRY_RUN_WAIT_MIN=0 st_run "run not completed" 1 dr "$d" feature/x
  st_has "says not completed" "DRYRUN FAILED: run 2 not completed"
  d=$(mkcase failed)
  sed -i.bak 's/"conclusion":"success","headSha"/"conclusion":"failure","headSha"/; s/{"name":"plan","conclusion":"success"}/{"name":"plan","conclusion":"success"},{"name":"check","conclusion":"failure"}/' "$d/run-view.json"
  st_run "run failed, success expected" 1 dr "$d" feature/x
  st_run "run failed, failure expected, job check failed" 0 dr "$d" feature/x --expect failure --failed-job check
  st_run "run failed, failure expected, other job named" 1 dr "$d" feature/x --expect failure --failed-job tests
  d=$(mkcase norun)
  : > "$d/run-list.after"; echo '[]' > "$d/run-list.after"
  st_run "the run does not appear" 1 dr "$d" feature/x
  st_has "says so" "DRYRUN FAILED: no new run"
  d=$(mkcase unpushed)
  echo 2222222222222222222222222222222222222222 > "$d/local-head"
  st_run "local head differs from origin" 1 dr "$d" feature/x
  st_has "says push first" "push first"
  d=$(mkcase main)
  st_run "branch main" 1 dr "$d" main
  [ ! -s "$d/log" ] && { ST_COUNT=$((ST_COUNT + 1)); echo "  ok: no tool call for main"; } || { ST_COUNT=$((ST_COUNT + 1)); st_fail "tool call for main"; }
  d=$(mkcase ci)
  st_run "branch ci/x" 1 dr "$d" ci/x
  [ ! -s "$d/log" ] && { ST_COUNT=$((ST_COUNT + 1)); echo "  ok: no tool call for ci/x"; } || { ST_COUNT=$((ST_COUNT + 1)); st_fail "tool call for ci/x"; }
  d=$(mkcase mainref)
  st_run "branch refs/heads/main" 1 dr "$d" refs/heads/main
  st_done
}

case "${1:-}" in
  --self-test) self_test ;;
  *) die "not done" ;;
esac
