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
  trap 'rm -rf "$tmp"' EXIT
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
  st_done
}

case "${1:-}" in
  --self-test) self_test ;;
  *) die "not done" ;;
esac
