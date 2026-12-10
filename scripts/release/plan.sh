#!/bin/bash
# self-test: offline
# The one positive mode decision of release.yml (CONTEXT [Mode decision]).
# Env in: EVENT, MODE, REF, IN_VERSION. Out (to $GITHUB_OUTPUT, else stdout):
#   release=true|false   true only for workflow_dispatch + mode release + refs/heads/main
#   full=true|false      true for workflow_dispatch (the dispatch runs are the full runs)
#   version=vX.Y.Z       IN_VERSION, or in a dry run v + the slicefs-cli version
#   mode=release|dry-run|pr
# Usage: plan.sh | plan.sh --self-test
set -euo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
. "$HERE/common.sh"

self_test() {
  local tmp; tmp=$(new_tmpdir)
  trap "rm -rf '$tmp'" EXIT
  make_fixture_ws "$tmp/ws" 0.1.0
  local self="$HERE/plan.sh"
  run_plan() { # DESC RC EVENT MODE REF VERSION
    st_run "$1" "$2" env -u GITHUB_OUTPUT WORKSPACE_DIR="$tmp/ws" EVENT="$3" MODE="$4" REF="$5" IN_VERSION="$6" "$BASH" "$self"
  }
  echo "plan.sh self-test"
  run_plan "release from main" 0 workflow_dispatch release refs/heads/main v1.2.3
  st_line "release=true" "release=true"
  st_line "full=true" "full=true"
  st_line "version" "version=v1.2.3"
  st_line "mode=release" "mode=release"
  run_plan "release from develop stops" 1 workflow_dispatch release refs/heads/develop v1.2.3
  run_plan "release from main-x stops" 1 workflow_dispatch release refs/heads/main-x v1.2.3
  run_plan "release with no version stops" 1 workflow_dispatch release refs/heads/main ""
  run_plan "dry run, no version" 0 workflow_dispatch dry-run refs/heads/feature/x ""
  st_line "release=false" "release=false"
  st_line "full=true" "full=true"
  st_line "version from the workspace" "version=v0.1.0"
  st_line "mode=dry-run" "mode=dry-run"
  run_plan "dry run on main" 0 workflow_dispatch dry-run refs/heads/main v3.0.0
  st_line "release=false on main in dry-run" "release=false"
  run_plan "empty mode on dispatch is a dry run" 0 workflow_dispatch "" refs/heads/feature/x ""
  st_line "mode=dry-run" "mode=dry-run"
  run_plan "pull_request" 0 pull_request "" refs/pull/1/merge ""
  st_line "release=false" "release=false"
  st_line "full=false" "full=false"
  st_line "mode=pr" "mode=pr"
  run_plan "push with mode release on main" 0 push release refs/heads/main ""
  st_line "release=false for push" "release=false"
  st_line "mode=pr for push" "mode=pr"
  run_plan "mode Release" 1 workflow_dispatch Release refs/heads/main v1.2.3
  run_plan "mode yes" 1 workflow_dispatch yes refs/heads/main v1.2.3
  run_plan "version 2.0.0" 1 workflow_dispatch dry-run refs/heads/x 2.0.0
  run_plan "version v2.0" 1 workflow_dispatch dry-run refs/heads/x v2.0
  run_plan "version with a shell word" 1 workflow_dispatch dry-run refs/heads/x 'v1.2.3;id'
  # The GITHUB_OUTPUT file gets the same lines.
  : > "$tmp/out"
  st_run "writes GITHUB_OUTPUT" 0 env GITHUB_OUTPUT="$tmp/out" WORKSPACE_DIR="$tmp/ws" EVENT=workflow_dispatch MODE=dry-run REF=refs/heads/x IN_VERSION=v1.0.0 "$BASH" "$self"
  ST_OUT=$(cat "$tmp/out")
  st_line "file has release=false" "release=false"
  st_line "file has version" "version=v1.0.0"
  st_done
}

decide() {
  local event="${EVENT:-}" mode="${MODE:-}" ref="${REF:-}" in_version="${IN_VERSION:-}"
  local re='^v[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?$'
  case "$mode" in
    ''|dry-run|release) ;;
    *) die "mode must be dry-run or release" ;;
  esac
  local release=false full=false out_mode=pr
  if [ "$mode" = release ]; then
    [ "$ref" = refs/heads/main ] || die "mode release is allowed from refs/heads/main only, not from '$ref'"
    # A push or pull_request event has no mode input; if one is set, it still writes nothing.
    [ "$event" = workflow_dispatch ] && release=true
  fi
  if [ "$event" = workflow_dispatch ]; then
    full=true
    out_mode=dry-run
    [ "$release" = true ] && out_mode=release
  fi
  [ "$release" != true ] || [ "$full" = true ] || die "internal error: release without full"
  local version="$in_version"
  if [ -n "$version" ]; then
    printf '%s\n' "$version" | grep -Eq "$re" || die "bad version (want vX.Y.Z or vX.Y.Z-pre): '$version'"
  elif [ "$release" = true ]; then
    die "a release needs the input version"
  else
    version="v$(cli_version)"
  fi
  {
    echo "release=$release"
    echo "full=$full"
    echo "version=$version"
    echo "mode=$out_mode"
  } >> "${GITHUB_OUTPUT:-/dev/stdout}"
}

case "${1:-}" in
  --self-test) self_test ;;
  '') decide ;;
  *) die "usage: plan.sh | plan.sh --self-test" ;;
esac
