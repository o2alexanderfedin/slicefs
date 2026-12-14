#!/bin/bash
# self-test: offline
# Dispatch a DRY RUN of release.yml on a branch and prove that it wrote no
# release, no draft and no tag (CONTEXT [Release rule]). It runs on the
# owner's machine with the owner's gh.
#   dry-run.sh BRANCH [--version V] [--expect success|failure] [--failed-job NAME]
#   dry-run.sh BRANCH --resume RUN_ID [--expect ...] [--failed-job NAME]
#   dry-run.sh --self-test
# --resume judges a run that was started already (for example after this script
# died on a network error): it dispatches nothing and needs the *.before.txt
# files of that run in DRY_RUN_OUT.
# Env: DRY_RUN_OUT (evidence folder, default a new temp dir), DRY_RUN_POLL_S
# (default 60), DRY_RUN_WAIT_MIN (default 120), FIND_POLL_S (5), FIND_WAIT_S
# (180), RETRY_S (20; pause between the 5 tries of a failed read call), REPO (owner/name), GH and GIT (replace the tools; the self-test puts
# stubs there). The only call that starts anything is `gh workflow run` with
# `-f mode=dry-run`. This script never uses mode release, never dispatches on
# main, and never writes a release or a tag.
set -euo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
. "$HERE/common.sh"

self_test() {
  local tmp; tmp=$(new_tmpdir)
  trap "rm -rf '$tmp'" EXIT
  local self="$HERE/dry-run.sh" n=0 sha=1111111111111111111111111111111111111111
  for t in gh git; do
    printf '#!/bin/bash\nexec "%s" "%s" "$@"\n' "$BASH" "$HERE/testdata/dry-run/$t-stub.sh" > "$tmp/$t"
    chmod +x "$tmp/$t"
  done
  # mkcase NAME: a fixture folder in which every snapshot is the same and the run is good.
  mkcase() {
    local d="$tmp/$1"; mkdir -p "$d/out"
    echo '[]' > "$d/release-list.before"; echo '[]' > "$d/release-list.after"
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
    rm -f "$d/dispatched"; : > "$d/log"
    env GH="$tmp/gh" GIT="$tmp/git" STUB_DIR="$d" STUB_LOG="$d/log" REPO=selftest/selftest \
      DRY_RUN_OUT="$d/out" DRY_RUN_POLL_S=0 DRY_RUN_WAIT_MIN="${DRY_RUN_WAIT_MIN:-1}" FIND_POLL_S=0 FIND_WAIT_S=1 \
      "$BASH" "$self" "$@"
  }
  dr_resume() { # CASEDIR RUN_ID: like dr, but attach to a run and keep the dispatched marker
    local d="$1" id="$2"
    : > "$d/log"; : > "$d/dispatched"
    env GH="$tmp/gh" GIT="$tmp/git" STUB_DIR="$d" STUB_LOG="$d/log" REPO=selftest/selftest \
      DRY_RUN_OUT="$d/out" DRY_RUN_POLL_S=0 DRY_RUN_WAIT_MIN=1 FIND_POLL_S=0 FIND_WAIT_S=1 RETRY_S=0 \
      "$BASH" "$self" feature/x --resume "$id"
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

  d=$(mkcase transient)
  echo 2 > "$d/fail-view"
  RETRY_S=0 st_run "two transient gh failures while waiting" 0 dr "$d" feature/x
  st_has "still the ok line" "DRYRUN ok run=2"
  d=$(mkcase transient-many)
  echo 99 > "$d/fail-view"
  RETRY_S=0 st_run "gh keeps failing" 1 dr "$d" feature/x
  st_has "says so" "DRYRUN FAILED"
  d=$(mkcase resume)
  echo "$sha" > "$d/local-head"
  cp "$d/release-list.before" "$d/out/releases.before.txt"; : > "$d/out/releases.before.txt"
  : > "$d/out/api-releases.before.txt"; cp "$d/tags.before" "$d/out/tags.before.txt"
  : > "$d/dispatched"
  st_run "resume attaches to a run, no dispatch" 0 dr_resume "$d" 2
  st_has "ok line for run 2" "DRYRUN ok run=2 sha=$sha conclusion=success"
  if ! grep -q '^gh workflow run' "$d/log"; then ST_COUNT=$((ST_COUNT + 1)); echo "  ok: resume does not dispatch"; else ST_COUNT=$((ST_COUNT + 1)); st_fail "resume dispatched"; fi
  d=$(mkcase resume-nobefore)
  st_run "resume with no before files" 1 dr_resume "$d" 2
  d=$(mkcase draft)
  printf '77\tv9.9.9\ttrue\n' > "$d/api-releases.after"
  st_run "a draft appears" 1 dr "$d" feature/x
  st_has "says what changed" "DRYRUN FAILED: releases or tags changed"
  d=$(mkcase release)
  echo '[{"tagName":"v9.9.9","isDraft":false,"isPrerelease":false,"name":"x","createdAt":"2026-12-10T00:00:00Z"}]' > "$d/release-list.after"
  st_run "a release appears" 1 dr "$d" feature/x
  d=$(mkcase tag)
  printf 'bbbb\trefs/tags/v9.9.9\n' >> "$d/tags.after"
  st_run "a new tag appears" 1 dr "$d" feature/x
  st_has "says what changed" "DRYRUN FAILED: releases or tags changed"
  d=$(mkcase tagjob)
  sed -i.bak 's/"tag","conclusion":"skipped"/"tag","conclusion":"success"/' "$d/run-view.json"
  st_run "job tag ran" 1 dr "$d" feature/x
  st_has "names the job" "write job tag"
  d=$(mkcase imagepush)
  sed -i.bak 's/{"name":"tag","conclusion":"skipped"}/{"name":"tag","conclusion":"skipped"},{"name":"image-push","conclusion":"success"}/' "$d/run-view.json"
  st_run "job image-push ran" 1 dr "$d" feature/x
  st_has "names the job" "write job image-push"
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

GH="${GH:-gh}"
GIT="${GIT:-git}"

fail() { echo "DRYRUN FAILED: $*" >&2; exit 1; }

# A read call of gh, tried up to 5 times: a hosted run of 45 min sees a transient
# HTTP 5xx now and then, and that must not end the evidence run.
gh_read() {
  local k=1 out
  while :; do
    if out=$("$GH" "$@" </dev/null); then [ -z "$out" ] || printf '%s\n' "$out"; return 0; fi
    [ "$k" -lt 5 ] || return 1
    k=$((k + 1))
    sleep "${RETRY_S:-20}"
  done
}

# The three lists that must not change: releases (gh), the releases API
# (sees drafts with the owner's token), and the tags of origin.
snapshot() { # SUFFIX
  local sfx="$1" repo="$2" out="$3"
  gh_read release list --limit 1000 --json tagName,isDraft,isPrerelease,name,createdAt \
    | jq -S -c 'sort_by(.tagName)[]' > "$out/releases.$sfx.txt"
  gh_read api "repos/$repo/releases" --paginate --jq '.[] | [.id, .tag_name, .draft] | @tsv' \
    | sort > "$out/api-releases.$sfx.txt"
  "$GIT" ls-remote --tags origin </dev/null | sort > "$out/tags.$sfx.txt"
}

run_dry_run() {
  [ $# -ge 1 ] || die "usage: dry-run.sh BRANCH [--version V] [--expect success|failure] [--failed-job NAME]"
  local branch="${1#refs/heads/}" version="" expect=success failed_job="" resume=""
  shift
  while [ $# -gt 0 ]; do
    case "$1" in
      --version) [ $# -ge 2 ] || die "--version needs a value"; version="$2"; shift 2 ;;
      --expect) [ $# -ge 2 ] || die "--expect needs a value"; expect="$2"; shift 2 ;;
      --resume) [ $# -ge 2 ] || die "--resume needs a run id"; resume="$2"; shift 2 ;;
      --failed-job) [ $# -ge 2 ] || die "--failed-job needs a value"; failed_job="$2"; shift 2 ;;
      *) die "unknown argument: $1" ;;
    esac
  done
  case "$branch" in
    main|ci/*|'') fail "refusing branch '$branch' (never main, never ci/*)" ;;
  esac
  case "$expect" in success|failure) ;; *) die "--expect is success or failure" ;; esac
  if [ -n "$version" ]; then
    printf '%s\n' "$version" | grep -Eq '^v[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?$' || die "bad version: $version"
  fi
  need jq
  local repo out head remote_head
  repo=$(repo_name)
  out="${DRY_RUN_OUT:-$(new_tmpdir)}"
  mkdir -p "$out"

  local id="" known head=""
  if [ -n "$resume" ]; then
    case "$resume" in *[!0-9]*|'') die "--resume needs a numeric run id" ;; esac
    [ -z "$version" ] || die "--version has no meaning with --resume"
    for f in releases api-releases tags; do
      [ -f "$out/$f.before.txt" ] || fail "no $out/$f.before.txt: cannot judge run $resume without the lists from before the dispatch"
    done
    id="$resume"
  else
    # 1. the branch must be pushed: the run uses the pushed copy.
    head=$("$GIT" rev-parse "refs/heads/$branch" </dev/null) || fail "no local branch $branch"
    remote_head=$("$GIT" ls-remote origin "refs/heads/$branch" </dev/null | awk '{print $1}')
    [ -n "$remote_head" ] && [ "$remote_head" = "$head" ] || fail "origin/$branch is not the local head of $branch: push first"

    # 2. snapshot before, and the ids of the runs that exist now.
    snapshot before "$repo" "$out"
    known=$(gh_read run list --workflow release.yml --branch "$branch" --event workflow_dispatch --limit 100 --json databaseId \
      | jq -c '[.[].databaseId]')

    # 3. the one call that starts anything. Never mode=release.
    local ver_args=()
    [ -z "$version" ] || ver_args=(-f "version=$version")
    "$GH" workflow run release.yml --ref "$branch" -f mode=dry-run ${ver_args[@]+"${ver_args[@]}"} </dev/null

    # 4. find the new run: a new id with the head sha, at most FIND_WAIT_S s.
    local find_poll="${FIND_POLL_S:-5}" find_wait="${FIND_WAIT_S:-180}" t0
    t0=$(date +%s)
    while :; do
      id=$(gh_read run list --workflow release.yml --branch "$branch" --event workflow_dispatch --limit 30 --json databaseId,headSha \
        | jq -r --argjson known "$known" --arg sha "$head" \
            '[.[] | select(.headSha == $sha and (.databaseId as $i | $known | index($i) | not))] | sort_by(.databaseId) | last | .databaseId // empty')
      [ -z "$id" ] || break
      [ $(( $(date +%s) - t0 )) -lt "$find_wait" ] || fail "no new run of release.yml for $head after ${find_wait}s"
      sleep "$find_poll"
    done
  fi
  echo "DRYRUN dispatched run=$id sha=${head:-unknown} branch=$branch" >&2

  # 5. wait until completed, bounded.
  local poll="${DRY_RUN_POLL_S:-60}" wait_min="${DRY_RUN_WAIT_MIN:-120}" status t0
  t0=$(date +%s)
  while :; do
    gh_read run view "$id" --json status,conclusion,headSha,createdAt,updatedAt,jobs > "$out/run.json" || fail "gh run view $id keeps failing"
    status=$(jq -r '.status' "$out/run.json")
    [ "$status" != completed ] || break
    [ $(( $(date +%s) - t0 )) -lt $(( wait_min * 60 )) ] || fail "run $id not completed after ${wait_min} min (status $status)"
    sleep "$poll"
  done

  head=$(jq -r '.headSha' "$out/run.json")
  # 6. snapshot after; the three lists must be equal.
  snapshot after "$repo" "$out"
  local same=1 f
  for f in releases api-releases tags; do
    cmp -s "$out/$f.before.txt" "$out/$f.after.txt" || { same=0; diff "$out/$f.before.txt" "$out/$f.after.txt" >&2 || true; }
  done
  [ "$same" = 1 ] || fail "releases or tags changed (run $id; files in $out)"

  # 7. the write jobs: every job named draft, tag, publish or image-push is skipped;
  # at least one exists.
  local nwrite nbad
  nwrite=$(jq '[.jobs[] | select(.name == "draft" or .name == "tag" or .name == "publish" or .name == "image-push")] | length' "$out/run.json")
  [ "$nwrite" -ge 1 ] || fail "run $id has no job named draft, tag, publish or image-push: cannot show that the write jobs were skipped"
  nbad=$(jq -r '[.jobs[] | select((.name == "draft" or .name == "tag" or .name == "publish" or .name == "image-push") and .conclusion != "skipped")] | map("write job \(.name) is \(.conclusion)") | join("; ")' "$out/run.json")
  [ -z "$nbad" ] || fail "$nbad (run $id)"

  # 8. the conclusion, and the named failed job.
  local conclusion
  conclusion=$(jq -r '.conclusion' "$out/run.json")
  [ "$conclusion" = "$expect" ] || fail "run $id ended with '$conclusion', expected '$expect'"
  if [ -n "$failed_job" ]; then
    [ "$(jq --arg n "$failed_job" '[.jobs[] | select(.name == $n and .conclusion == "failure")] | length' "$out/run.json")" -ge 1 ] \
      || fail "no job named '$failed_job' failed in run $id"
  fi
  jq -r '.jobs[] | "DRYRUN job \(.name): \(.conclusion) \(.startedAt // "") \(.completedAt // "")"' "$out/run.json"

  # 9. the evidence line.
  echo "DRYRUN ok run=$id sha=$head conclusion=$conclusion releases=unchanged tags=unchanged write-jobs=skipped out=$out"
}

case "${1:-}" in
  --self-test) self_test ;;
  *) run_dry_run "$@" ;;
esac
