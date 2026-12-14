#!/bin/bash
# self-test: offline
# The version gate of release.yml (REL-03, #184).
#   check-version.sh tag V          V has the form vX.Y.Z[-pre]; every workspace member has V without the v
#   check-version.sh members        every workspace member has one and the same version
#   check-version.sh binary V BIN   BIN --version prints exactly "slicefs <V without v>"
#   check-version.sh free V         no tag V on origin, and no published release V
#   check-version.sh --self-test
# Env: WORKSPACE_DIR (default: the repo), GIT and GH (default git and gh),
# REPO or GITHUB_REPOSITORY (owner/name; only for `free`).
set -euo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
. "$HERE/common.sh"

self_test() {
  local tmp; tmp=$(new_tmpdir)
  trap "rm -rf '$tmp'" EXIT
  make_fixture_ws "$tmp/ok" 0.1.0
  make_fixture_ws "$tmp/mixed" 0.1.0 0.1.1
  local self="$HERE/check-version.sh"
  cv() { env WORKSPACE_DIR="$1" "$BASH" "$self" "${@:2}"; }
  echo "check-version.sh self-test"
  st_run "tag v0.1.0 matches" 0 cv "$tmp/ok" tag v0.1.0
  st_run "tag v0.1.1 does not match" 1 cv "$tmp/ok" tag v0.1.1
  st_has "names the tag version" "0.1.1"
  st_has "names the crate version" "0.1.0"
  st_run "tag with a bad form" 1 cv "$tmp/ok" tag 0.1.0
  st_run "tag with a bad form (two parts)" 1 cv "$tmp/ok" tag v0.1
  st_run "members, one version" 0 cv "$tmp/ok" members
  st_run "members, two versions" 1 cv "$tmp/mixed" members
  st_run "tag when members differ" 1 cv "$tmp/mixed" tag v0.1.0
  printf '#!/bin/bash\necho "slicefs 0.1.1"\n' > "$tmp/bin-bad"
  printf '#!/bin/bash\necho "slicefs 0.1.0"\n' > "$tmp/bin-good"
  printf '#!/bin/bash\necho "slicefs 0.1.0 extra"\n' > "$tmp/bin-extra"
  chmod +x "$tmp/bin-bad" "$tmp/bin-good" "$tmp/bin-extra"
  st_run "binary prints the other version" 1 cv "$tmp/ok" binary v0.1.0 "$tmp/bin-bad"
  st_run "binary prints the version" 0 cv "$tmp/ok" binary v0.1.0 "$tmp/bin-good"
  st_run "binary prints more than the version" 1 cv "$tmp/ok" binary v0.1.0 "$tmp/bin-extra"
  # Stubs for git and gh: the real tools are never called.
  printf 'abc123\trefs/tags/v1.0.0\n' > "$tmp/tags"
  printf 'v2.0.0\n' > "$tmp/releases"
  cat > "$tmp/git" <<'STUB'
#!/bin/bash
[ "$1" = ls-remote ] || { echo "git stub: unexpected: $*" >&2; exit 99; }
[ -z "${STUB_GIT_DOWN:-}" ] || { echo "fatal: unable to access the remote" >&2; exit 128; }
tag="${@: -1}"
if grep -F "$tag" "$STUB_TAGS"; then exit 0; fi
exit 2
STUB
  cat > "$tmp/gh" <<'STUB'
#!/bin/bash
[ "$1" = api ] || { echo "gh stub: unexpected: $*" >&2; exit 99; }
[ -z "${STUB_GH_DOWN:-}" ] || { echo "gh: Internal Server Error (HTTP 500)" >&2; exit 1; }
tag="${2##*/}"
if grep -Fxq "$tag" "$STUB_RELEASES"; then echo "{\"tag_name\":\"$tag\"}"; exit 0; fi
echo "gh: Not Found (HTTP 404)" >&2
exit 1
STUB
  chmod +x "$tmp/git" "$tmp/gh"
  cv_free() { env GIT="$tmp/git" GH="$tmp/gh" REPO=selftest/selftest STUB_TAGS="$tmp/tags" STUB_RELEASES="$tmp/releases" "$@" WORKSPACE_DIR="$tmp/ok" "$BASH" "$self" free "$V"; }
  V=v9.9.9;  st_run "free version" 0 cv_free
  V=v1.0.0;  st_run "tag exists" 1 cv_free
  st_has "says tag exists" "tag exists"
  V=v2.0.0;  st_run "release exists" 1 cv_free
  st_has "says release exists" "release exists"
  V=v9.9.9;  st_run "gh down is not 'free'" 1 cv_free STUB_GH_DOWN=1
  V=v9.9.9;  st_run "git ls-remote fails: not 'free'" 1 cv_free STUB_GIT_DOWN=1
  st_has "says so" "cannot tell whether tag"
  st_done
}

VERSION_RE='^v[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?$'

check_form() {
  printf '%s\n' "$1" | grep -Eq "$VERSION_RE" || die "bad version (want vX.Y.Z or vX.Y.Z-pre): '$1'"
}

# Every member must have the version $1 (no v). Prints each mismatch.
check_members() {
  local want="$1" bad=0 name ver list
  list=$(workspace_versions)
  [ -n "$list" ] || die "no workspace members found"
  while read -r name ver; do
    if [ "$ver" != "$want" ]; then
      echo "version mismatch: crate $name has $ver, the tag has $want" >&2
      bad=1
    fi
  done <<EOF2
$list
EOF2
  [ "$bad" = 0 ] || exit 1
}

cmd_members() {
  local first="" name ver bad=0 list
  list=$(workspace_versions)
  [ -n "$list" ] || die "no workspace members found"
  while read -r name ver; do
    [ -n "$first" ] || first="$ver"
    if [ "$ver" != "$first" ]; then
      echo "version mismatch: crate $name has $ver, the first crate has $first" >&2
      bad=1
    fi
  done <<EOF2
$list
EOF2
  [ "$bad" = 0 ] || exit 1
  echo "VERSION members ok version=$first"
}

cmd_tag() {
  check_form "$1"
  check_members "${1#v}"
  echo "VERSION tag ok version=$1"
}

cmd_binary() {
  local v="$1" bin="$2" got
  check_form "$v"
  [ -x "$bin" ] || die "not an executable file: $bin"
  got=$("$bin" --version </dev/null) || die "$bin --version failed"
  [ "$got" = "slicefs ${v#v}" ] || die "binary version mismatch: it prints '$got', the tag wants 'slicefs ${v#v}'"
  echo "VERSION binary ok version=$v"
}

# A taken tag or a published release stops a release run. A draft release is not
# visible to a read-only token, so this check cannot see one; the first step of
# the write job (plan 50-05) checks drafts with the write token.
cmd_free() {
  local v="$1" git="${GIT:-git}" gh="${GH:-gh}" repo out
  check_form "$v"
  repo=$(repo_name)
  # Exit 2 of --exit-code means "no such ref"; any other failure is no answer.
  local rc=0
  "$git" ls-remote --exit-code --tags origin "refs/tags/$v" >/dev/null 2>&1 </dev/null || rc=$?
  case "$rc" in
    0) die "tag exists: $v" ;;
    2) ;;
    *) die "cannot tell whether tag $v exists (git ls-remote exit $rc)" ;;
  esac
  if out=$("$gh" api "repos/$repo/releases/tags/$v" 2>&1 </dev/null); then
    die "release exists: $v"
  fi
  case "$out" in
    *"HTTP 404"*) ;;
    *) die "cannot tell whether release $v exists: $out" ;;
  esac
  echo "VERSION free ok version=$v"
}

case "${1:-}" in
  --self-test) self_test ;;
  tag) [ $# = 2 ] || die "usage: check-version.sh tag V"; cmd_tag "$2" ;;
  members) cmd_members ;;
  binary) [ $# = 3 ] || die "usage: check-version.sh binary V BIN"; cmd_binary "$2" "$3" ;;
  free) [ $# = 2 ] || die "usage: check-version.sh free V"; cmd_free "$2" ;;
  *) die "usage: check-version.sh tag V | members | binary V BIN | free V | --self-test" ;;
esac
