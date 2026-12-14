#!/bin/bash
# self-test: offline
# The only code that calls a release write API (REL-05 #185). One stage per call:
#   publish.sh check-only   build META/payload.json and check it, the files and the
#                           notes; read-only checks that the tag and the release are
#                           free; print the write calls. No write call. No guard.
#   publish.sh draft        guard; check-only; no release (drafts too) with the tag;
#                           create the draft; upload every file in manifest order;
#                           read back the asset names and sizes
#   publish.sh tag          guard; exactly one draft with the tag and all files;
#                           annotated tag on SHA; push it
#   publish.sh publish      guard; the remote tag points at SHA; publish the draft
#                           with --verify-tag; read back
#   publish.sh --self-test  a stub gh (testdata/publish/) and a local bare repo
# Env: REPO (owner/name), TAG, SHA (40 hex), DIST (the release files), META
# (RELEASE-NOTES.md; payload.json goes there), MODE (pr, dry-run or release:
# the output "mode" of the job plan), GH and GIT (default gh and git).
# The guard (owner rule) is the first code of draft, tag and publish: it exits 1
# unless GITHUB_ACTIONS=true, GITHUB_EVENT_NAME=workflow_dispatch,
# GITHUB_REF=refs/heads/main and MODE=release. The only other way through is the
# self-test: PUBLISH_SELFTEST=1 with GH = the stub of testdata/publish/,
# REPO=selftest/selftest and a local path as origin; then it unsets the tokens.
# Any failure exits 1 and runs nothing after it, so a failed run leaves at most
# a draft (never a published release with missing files).
set -euo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
. "$HERE/common.sh"

MAX_NOTES=120000
MAX_FILE=2147483648
NOTES_HEADINGS="## Install|## Store format|## Runtime needs|## Build|## Verify|## Safety gates|## Benchmarks"
# A call that writes: the stub log of the self-test must not have one in check-only.
WRITE_RE='-X (POST|PATCH|PUT|DELETE)|release (upload|edit|create|delete)|^git push|^git (-c [^ ]+ )*tag'

self_test() {
  local tmp; tmp=$(new_tmpdir)
  trap "rm -rf '$tmp'" EXIT
  local self="$HERE/publish.sh" v=v1.2.3 real_git sha f stage
  real_git=$(command -v git)
  echo "publish.sh self-test"
  # A repo with one commit: SHA. Each case clones a bare repo (the origin) and a work tree.
  "$real_git" init -q "$tmp/src"
  echo one > "$tmp/src/a.txt"
  "$real_git" -C "$tmp/src" add a.txt
  "$real_git" -C "$tmp/src" -c user.name=t -c user.email=t@t commit -q -m one
  sha=$("$real_git" -C "$tmp/src" rev-parse HEAD)
  # DIST of a full run and of a pull request run; the notes.
  mkdist() { # DIR [--pr]
    mkdir -p "$1"
    for f in $("$BASH" "$HERE/manifest.sh" "$v" ${2:+"$2"} | grep -vx SHA256SUMS); do echo "file $f" > "$1/$f"; done
    (cd "$1" && for f in $(ls | LC_ALL=C sort); do echo "$(sha256_of "$f")  $f"; done) > "$tmp/sums.$$"
    mv "$tmp/sums.$$" "$1/SHA256SUMS"
  }
  mkdist "$tmp/dist"
  mkdist "$tmp/dist-pr" --pr
  mkdir -p "$tmp/meta0"
  printf '# SliceFS %s\n\n## Install\n\n## Store format\n\n## Runtime needs\n\n## Build\n\n## Verify\n\n## Safety gates\n\n## Benchmarks\n' "$v" > "$tmp/meta0/RELEASE-NOTES.md"
  # One clone pair as a template; each case copies it (a git call can take seconds
  # on a dev Mac) and points the origin of the copy at its own bare repo.
  "$real_git" clone -q --bare "$tmp/src" "$tmp/tpl/bare"
  "$real_git" clone -q "$tmp/tpl/bare" "$tmp/tpl/work"
  fresh() { # NAME: a new case folder: state, log, bare origin, work tree, meta
    local c="$tmp/$1"
    mkdir -p "$c/state"; : > "$c/log"
    cp -R "$tmp/tpl/bare" "$c/bare"
    cp -R "$tmp/tpl/work" "$c/work"
    sed "s#$tmp/tpl/bare#$c/bare#" "$tmp/tpl/work/.git/config" > "$c/work/.git/config"
    cp -R "$tmp/meta0" "$c/meta"
  }
  # pub NAME STAGE [VAR=VALUE...]: publish.sh STAGE in the work tree of NAME, as a
  # correct self-test run (MODE=release); the VAR=VALUE words change it.
  pub() {
    local c="$tmp/$1" st="$2"; shift 2
    ( cd "$c/work" && env -u GH_TOKEN -u GITHUB_TOKEN -u GITHUB_ACTIONS -u GITHUB_EVENT_NAME -u GITHUB_REF -u GITHUB_SHA \
        PUBLISH_SELFTEST=1 GH="$HERE/testdata/publish/gh" GIT="$HERE/testdata/publish/git" STUB_REAL_GIT="$real_git" \
        STUB_STATE="$c/state" STUB_LOG="$c/log" STUB_BARE="$c/bare" \
        REPO=selftest/selftest TAG="$v" SHA="$sha" DIST="$tmp/dist" META="$c/meta" MODE=release \
        "$@" "$BASH" "$self" "$st" )
  }
  log_empty() { # NAME
    ST_COUNT=$((ST_COUNT + 1))
    if [ -s "$tmp/$1/log" ]; then st_fail "$1: the stub log is empty"; sed 's/^/      | /' "$tmp/$1/log" | head -n 5; else echo "  ok: $1: the stub log is empty"; fi
  }
  no_write() { # NAME
    ST_COUNT=$((ST_COUNT + 1))
    if grep -Eq -- "$WRITE_RE" "$tmp/$1/log"; then st_fail "$1: no write call"; grep -E -- "$WRITE_RE" "$tmp/$1/log" | sed 's/^/      | /'; else echo "  ok: $1: no write call"; fi
  }
  publish_state() { # NAME TAG DRAFT: a release in the stub state
    mkdir -p "$tmp/$1/state/releases/7/assets"
    echo "$2" > "$tmp/$1/state/releases/7/tag"; echo "$3" > "$tmp/$1/state/releases/7/draft"
  }

  # --- the guard (owner rule): each refusal leaves the stub log empty ---
  fresh guard
  for stage in draft tag publish; do
    : > "$tmp/guard/log"
    st_run "$stage: a dispatch on main in mode dry-run" 1 pub guard "$stage" PUBLISH_SELFTEST= GITHUB_ACTIONS=true GITHUB_EVENT_NAME=workflow_dispatch GITHUB_REF=refs/heads/main MODE=dry-run
    st_has "names MODE" "MODE"
    st_run "$stage: not in GitHub Actions" 1 pub guard "$stage" PUBLISH_SELFTEST= GITHUB_EVENT_NAME=workflow_dispatch GITHUB_REF=refs/heads/main
    st_has "names GITHUB_ACTIONS" "GITHUB_ACTIONS"
    st_run "$stage: a pull request" 1 pub guard "$stage" PUBLISH_SELFTEST= GITHUB_ACTIONS=true GITHUB_EVENT_NAME=pull_request GITHUB_REF=refs/heads/main
    st_has "names GITHUB_EVENT_NAME" "GITHUB_EVENT_NAME"
    st_run "$stage: a dispatch on develop" 1 pub guard "$stage" PUBLISH_SELFTEST= GITHUB_ACTIONS=true GITHUB_EVENT_NAME=workflow_dispatch GITHUB_REF=refs/heads/develop
    st_has "names GITHUB_REF" "GITHUB_REF"
    st_run "$stage: self-test with GH unset" 1 pub guard "$stage" GH=
    mkdir -p "$tmp/elsewhere"; cp "$HERE/testdata/publish/gh" "$tmp/elsewhere/gh"; chmod +x "$tmp/elsewhere/gh"
    st_run "$stage: self-test with a copy of the stub elsewhere" 1 pub guard "$stage" GH="$tmp/elsewhere/gh"
    st_run "$stage: self-test with the real repository name" 1 pub guard "$stage" REPO=o2alexanderfedin/slicefs
    st_has "names REPO" "REPO"
    log_empty guard
  done
  fresh remote
  "$real_git" -C "$tmp/remote/work" remote set-url origin https://example.invalid/x.git
  st_run "draft: self-test with a network origin" 1 pub remote draft
  st_has "names origin" "origin"
  log_empty remote
  fresh token
  ST_COUNT=$((ST_COUNT + 1))
  pub token draft GH_TOKEN=dummy GITHUB_TOKEN=dummy >/dev/null 2>&1 </dev/null || true
  if grep -q '^gh ' "$tmp/token/log" && ! grep -q TOKEN-SEEN "$tmp/token/log"; then
    echo "  ok: the stub sees no token"; else st_fail "the stub sees no token"; sed 's/^/      | /' "$tmp/token/log" | head -n 5; fi

  # --- check-only ---
  fresh co
  st_run "check-only on a valid set (dry-run)" 0 pub co check-only MODE=dry-run
  st_has "last line" "PUBLISH check-only ok tag=$v mode=dry-run files=13"
  st_has "prints the create call" "api -X POST repos/selftest/selftest/releases"
  st_run "the payload" 0 jq -e --arg t "$v" --arg s "$sha" '.draft == true and .tag_name == $t and .target_commitish == $s and .prerelease == false and .generate_release_notes == false and (.body | test("## Store format"))' "$tmp/co/meta/payload.json"
  st_run "check-only in release mode on a clean state" 0 pub co check-only
  no_write co
  fresh copr
  st_run "check-only of a pull request set" 0 pub copr check-only MODE=pr DIST="$tmp/dist-pr"
  st_run "a pull request set in dry-run mode" 1 pub copr check-only MODE=dry-run DIST="$tmp/dist-pr"
  st_has "names a missing file" "missing: SAFETY-REPORT.md"
  st_run "a SHA of 39 characters" 1 pub co check-only SHA="${sha%?}"
  st_run "a SHA other than GITHUB_SHA" 1 pub co check-only GITHUB_SHA=1111111111111111111111111111111111111111
  cp -R "$tmp/dist" "$tmp/dist-miss"; rm "$tmp/dist-miss/slicefs-$v-linux-aarch64-musl.tar.gz"
  st_run "a DIST with one file missing" 1 pub co check-only DIST="$tmp/dist-miss"
  st_has "names it" "slicefs-$v-linux-aarch64-musl.tar.gz"
  cp -R "$tmp/dist" "$tmp/dist-bad"; echo changed > "$tmp/dist-bad/SAFETY-REPORT.md"
  st_run "a file that does not match SHA256SUMS" 1 pub co check-only DIST="$tmp/dist-bad"
  mkdir -p "$tmp/meta-noinst"; grep -vx '## Install' "$tmp/meta0/RELEASE-NOTES.md" > "$tmp/meta-noinst/RELEASE-NOTES.md"
  st_run "notes with no Install section" 1 pub co check-only META="$tmp/meta-noinst"
  st_has "names the heading" "## Install"
  mkdir -p "$tmp/meta-short"; echo "# SliceFS" > "$tmp/meta-short/RELEASE-NOTES.md"
  st_run "notes with no headings" 1 pub co check-only META="$tmp/meta-short"
  st_run "a bad tag" 1 pub co check-only TAG=1.2.3
  no_write co
  fresh pubd; publish_state pubd "$v" false
  st_run "release mode: a published release with the tag" 1 pub pubd check-only
  st_has "says release exists" "release exists"
  st_run "dry-run mode: the same state is a note" 0 pub pubd check-only MODE=dry-run
  st_has "the note" "note: release exists"
  no_write pubd
  fresh tagd; "$real_git" -C "$tmp/src" tag "$v" "$sha"; "$real_git" -C "$tmp/src" push -q "$tmp/tagd/bare" "refs/tags/$v"; "$real_git" -C "$tmp/src" tag -d "$v" >/dev/null
  st_run "release mode: a tag with the name" 1 pub tagd check-only
  st_has "says tag exists" "tag exists"
  st_run "dry-run mode: the same state is a note" 0 pub tagd check-only MODE=dry-run
  st_has "the note" "note: tag exists"
  no_write tagd
  fresh down
  st_run "release mode: the API is down" 1 pub down check-only STUB_API_DOWN=1
  st_has "cannot tell" "cannot tell"
  "$real_git" -C "$tmp/down/work" remote set-url origin "$tmp/nowhere"
  st_run "release mode: git ls-remote fails" 1 pub down check-only
  st_has "cannot tell" "cannot tell"
  no_write down
  # --- the write path: draft, tag, publish (a stub gh and a local bare repo) ---
  # keys NAME: the key calls of the log, with counts of repeats.
  keys() {
    awk '/^gh api -X POST/ { print "create"; next }
         /^gh release upload/ { print "upload"; next }
         /^gh api .*releases\/[0-9]+\/assets/ { print "read-back"; next }
         /^git push/ { print "push"; next }
         /^gh release edit/ { print "edit"; next }' "$tmp/$1/log" | uniq -c | awk '{ printf "%s%s ", $2, ($1 > 1 ? "x" $1 : "") }'
  }
  last_write() { grep -E -- "$WRITE_RE" "$tmp/$1/log" | tail -n 1; }
  no_push_no_edit() { # NAME
    ST_COUNT=$((ST_COUNT + 1))
    if grep -Eq '^git push|^gh release edit' "$tmp/$1/log"; then st_fail "$1: no push and no edit"; else echo "  ok: $1: no push and no edit"; fi
  }
  fresh seq
  st_run "draft on a clean state" 0 pub seq draft
  st_has "last line" "PUBLISH draft ok"
  st_run "tag" 0 pub seq tag
  st_has "last line" "PUBLISH tag ok tag=$v sha=$sha"
  st_run "publish" 0 pub seq publish
  st_has "last line" "PUBLISH publish ok tag=$v"
  st_run "the call order" 0 keys seq
  st_line "create, 13 uploads, read-back, push, edit" "create uploadx13 read-backx2 push edit read-back "
  st_run "the last write call" 0 last_write seq
  st_has "is the edit" "gh release edit $v"
  st_has "with --verify-tag" "--verify-tag"
  st_run "the remote tag" 0 "$real_git" --git-dir="$tmp/seq/bare" cat-file -t "refs/tags/$v"
  st_line "is annotated" "tag"
  st_run "the remote tag" 0 "$real_git" --git-dir="$tmp/seq/bare" rev-parse "refs/tags/$v^{commit}"
  st_line "points at SHA" "$sha"
  ST_COUNT=$((ST_COUNT + 1))
  if [ "$(cat "$tmp/seq/state/releases"/*/draft)" = false ]; then echo "  ok: the release is published"; else st_fail "the release is published"; fi
  for k in 1 5 9; do
    fresh "up$k"
    st_run "upload $k of 9 fails: draft" 1 pub "up$k" draft STUB_FAIL_UPLOAD="$k"
    st_has "says the draft stays" "nothing is published"
    st_run "then tag" 1 pub "up$k" tag
    st_run "then publish" 1 pub "up$k" publish
    no_push_no_edit "up$k"
    st_run "the last write" 0 last_write "up$k"
    st_has "is an upload" "gh release upload"
  done
  fresh skew
  st_run "a read-back with one size changed: draft" 1 pub skew draft STUB_SKEW_NAME=SHA256SUMS
  st_has "names the file" "SHA256SUMS"
  st_run "then tag" 1 pub skew tag STUB_SKEW_NAME=SHA256SUMS
  st_run "then publish" 1 pub skew publish STUB_SKEW_NAME=SHA256SUMS
  no_push_no_edit skew
  fresh refuse
  printf '#!/bin/sh\necho "push refused by the test" >&2\nexit 1\n' > "$tmp/refuse/bare/hooks/pre-receive"
  chmod +x "$tmp/refuse/bare/hooks/pre-receive"
  st_run "the bare repo refuses the push: draft" 0 pub refuse draft
  st_run "tag" 1 pub refuse tag
  st_has "says the draft stays" "nothing is published"
  st_run "publish" 1 pub refuse publish
  ST_COUNT=$((ST_COUNT + 1))
  if grep -q '^gh release edit' "$tmp/refuse/log"; then st_fail "refuse: no edit"; else echo "  ok: refuse: no edit"; fi
  fresh old-draft; publish_state old-draft "$v" true
  st_run "a draft with the tag exists: draft" 1 pub old-draft draft
  st_has "says so" "a release or draft with the tag $v exists"
  st_run "check-only cannot see the draft (read token)" 0 pub old-draft check-only
  fresh old-pub; publish_state old-pub "$v" false
  st_run "a published release with the tag exists: draft" 1 pub old-pub draft
  fresh old-tag; "$real_git" -C "$tmp/src" tag "$v" "$sha"; "$real_git" -C "$tmp/src" push -q "$tmp/old-tag/bare" "refs/tags/$v"; "$real_git" -C "$tmp/src" tag -d "$v" >/dev/null
  st_run "a tag with the name exists: draft" 1 pub old-tag draft
  for c in old-draft old-pub old-tag; do
    ST_COUNT=$((ST_COUNT + 1))
    if grep -Eq -- "$WRITE_RE" "$tmp/$c/log"; then st_fail "$c: no write call"; else echo "  ok: $c: no write call (stopped before the create)"; fi
  done
  fresh nodraft
  st_run "tag with no draft" 1 pub nodraft tag
  st_run "publish with no tag" 1 pub nodraft publish
  no_write nodraft
  st_done
}

refuse() { echo "publish.sh: refused: $*" >&2; exit 1; }

# The owner rule: no write outside a release run from main. Only gh and git calls
# that come after this function can write.
guard() {
  if [ "${PUBLISH_SELFTEST:-}" = 1 ]; then
    local p d want url
    [ -n "${GH:-}" ] || refuse "self-test: GH is not set"
    p=$(command -v "$GH") || refuse "self-test: GH not found: $GH"
    d=$(cd "$(dirname "$p")" && pwd -P)
    want=$(cd "$HERE/testdata/publish" && pwd -P)
    [ "$d" = "$want" ] || refuse "self-test: GH must be the stub in scripts/release/testdata/publish, not $p"
    [ "${REPO:-}" = selftest/selftest ] || refuse "self-test: REPO must be selftest/selftest, not '${REPO:-}'"
    url=$(git remote get-url origin 2>/dev/null) || refuse "self-test: no origin remote"
    case "$url" in /*) ;; *) refuse "self-test: origin must be a local path, not $url" ;; esac
    unset GH_TOKEN GITHUB_TOKEN
    return 0
  fi
  [ "${GITHUB_ACTIONS:-}" = true ] || refuse "GITHUB_ACTIONS is not true (only GitHub Actions can write a release)"
  [ "${GITHUB_EVENT_NAME:-}" = workflow_dispatch ] || refuse "GITHUB_EVENT_NAME is '${GITHUB_EVENT_NAME:-}', not workflow_dispatch"
  [ "${GITHUB_REF:-}" = refs/heads/main ] || refuse "GITHUB_REF is '${GITHUB_REF:-}', not refs/heads/main"
  [ "${MODE:-}" = release ] || refuse "MODE is '${MODE:-}', not release"
}

setup() {
  GH="${GH:-gh}"; GIT="${GIT:-git}"
  local k
  for k in REPO TAG SHA DIST META MODE; do
    [ -n "${!k:-}" ] || die "$k is not set"
  done
  case "$MODE" in pr|dry-run|release) ;; *) die "MODE must be pr, dry-run or release, not '$MODE'" ;; esac
}

# The release file names of this mode, in manifest order.
manifest_list() {
  if [ "$MODE" = pr ]; then "$BASH" "$HERE/manifest.sh" "$TAG" --pr; else "$BASH" "$HERE/manifest.sh" "$TAG"; fi
}

# "name size" of each DIST file, sorted.
dist_sizes() {
  local f
  for f in $(manifest_list); do echo "$f $(wc -c < "$DIST/$f" | tr -d ' ')"; done | LC_ALL=C sort
}

# A precondition: fatal in release mode, a note in the other modes.
taken() {
  if [ "$MODE" = release ]; then die "$*"; fi
  echo "note: $* (MODE=$MODE: no stop)"
}

stage_check_only() {
  setup
  local f n=0 bad=0 want got sz sum name bytes h out rc
  printf '%s\n' "$TAG" | grep -Eq '^v[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?$' || die "bad tag: '$TAG'"
  printf '%s\n' "$SHA" | grep -Eq '^[0-9a-f]{40}$' || die "SHA must be 40 hex digits: '$SHA'"
  if [ -n "${GITHUB_SHA:-}" ] && [ "$GITHUB_SHA" != "$SHA" ]; then die "SHA $SHA is not GITHUB_SHA $GITHUB_SHA"; fi
  [ -d "$DIST" ] || die "no such folder: $DIST"
  # 1. the files: the list of the manifest, each below 2 GiB, SHA256SUMS checks.
  want=$(manifest_list | LC_ALL=C sort) || exit 1
  got=$(cd "$DIST" && ls | LC_ALL=C sort)
  for name in $want; do
    printf '%s\n' "$got" | grep -Fxq -- "$name" || { echo "missing: $name" >&2; bad=1; }
  done
  for name in $got; do
    printf '%s\n' "$want" | grep -Fxq -- "$name" || { echo "extra: $name" >&2; bad=1; }
  done
  [ "$bad" = 0 ] || die "the files of $DIST differ from manifest.sh $TAG (MODE=$MODE)"
  for name in $want; do
    [ -f "$DIST/$name" ] || die "not a file: $name"
    sz=$(wc -c < "$DIST/$name" | tr -d ' ')
    [ "$sz" -lt "$MAX_FILE" ] || die "$name has $sz bytes, the limit of a release file is 2 GiB"
    n=$((n + 1))
  done
  while read -r sum name; do
    [ "$(sha256_of "$DIST/$name")" = "$sum" ] || die "SHA256SUMS does not match: $name"
  done < "$DIST/SHA256SUMS"
  [ "$(wc -l < "$DIST/SHA256SUMS" | tr -d ' ')" = $((n - 1)) ] || die "SHA256SUMS does not have one line for each other file"
  # 2. the notes.
  [ -f "$META/RELEASE-NOTES.md" ] || die "no $META/RELEASE-NOTES.md"
  bytes=$(LC_ALL=C wc -c < "$META/RELEASE-NOTES.md" | tr -d ' ')
  [ "$bytes" -le "$MAX_NOTES" ] || die "the notes have $bytes bytes, more than $MAX_NOTES"
  local IFS='|'
  for h in $NOTES_HEADINGS; do
    grep -Fxq -- "$h" "$META/RELEASE-NOTES.md" || die "the notes have no heading '$h'"
  done
  unset IFS
  # 3. the payload of the draft.
  jq -n --arg tag "$TAG" --arg sha "$SHA" --arg name "SliceFS $TAG" --rawfile body "$META/RELEASE-NOTES.md" \
    '{tag_name: $tag, target_commitish: $sha, name: $name, body: $body, draft: true,
      prerelease: ($tag | test("-")), generate_release_notes: false}' > "$META/payload.json"
  jq -e --arg tag "$TAG" --arg sha "$SHA" '
      (keys == ["body","draft","generate_release_notes","name","prerelease","tag_name","target_commitish"])
      and .tag_name == $tag and .target_commitish == $sha and (.name | type) == "string"
      and (.body | type) == "string" and .draft == true and (.prerelease | type) == "boolean"
      and .generate_release_notes == false' "$META/payload.json" >/dev/null \
    || die "payload.json is not valid"
  # 4. read-only: no published release and no tag with this name. A failed call
  # is no "free" (a draft is seen only by a write token: the draft stage checks it).
  rc=0; out=$("$GH" api "repos/$REPO/releases/tags/$TAG" 2>&1 </dev/null) || rc=$?
  if [ "$rc" = 0 ]; then taken "release exists: $TAG"
  else case "$out" in *"HTTP 404"*) ;; *) die "cannot tell whether release $TAG exists: $out" ;; esac
  fi
  rc=0; "$GIT" ls-remote --exit-code --tags origin "refs/tags/$TAG" >/dev/null 2>&1 </dev/null || rc=$?
  case "$rc" in
    0) taken "tag exists: $TAG" ;;
    2) ;;
    *) die "cannot tell whether tag $TAG exists (git ls-remote exit $rc)" ;;
  esac
  echo "write calls of a release run (not made here):"
  echo "  $GH api -X POST repos/$REPO/releases --input $META/payload.json"
  for f in $(manifest_list); do echo "  $GH release upload $TAG $DIST/$f --repo $REPO"; done
  echo "  $GIT tag -a $TAG $SHA -m 'Release $TAG'; $GIT push origin refs/tags/$TAG"
  echo "  $GH release edit $TAG --draft=false --verify-tag --repo $REPO"
  echo "PUBLISH check-only ok tag=$TAG mode=$MODE files=$n"
}

# All releases (drafts too, with a write token) as one JSON array.
releases_json() {
  "$GH" api --paginate "repos/$REPO/releases" </dev/null | jq -s 'add // []'
}

# check_assets ID: the asset names and sizes of release ID equal the DIST files.
check_assets() {
  local got want
  got=$("$GH" api --paginate "repos/$REPO/releases/$1/assets" </dev/null \
    | jq -s -r 'add // [] | .[] | "\(.name) \(.size)"' | LC_ALL=C sort) || die "cannot read the assets of release $1"
  want=$(dist_sizes)
  if [ "$got" != "$want" ]; then
    echo "want (name size):" >&2; printf '%s\n' "$want" | sed 's/^/  /' >&2
    echo "got:" >&2; printf '%s\n' "$got" | sed 's/^/  /' >&2
    die "the assets of release $1 differ from $DIST (the draft stays; nothing is published)"
  fi
}

# The id of the one draft with the tag TAG; it stops on none, a published one or two.
draft_id() {
  local rel n
  rel=$(releases_json) || die "cannot list the releases"
  n=$(printf '%s\n' "$rel" | jq --arg t "$TAG" '[.[] | select(.tag_name == $t)] | length')
  [ "$n" = 1 ] || die "want exactly one release with the tag $TAG (the draft), found $n"
  [ "$(printf '%s\n' "$rel" | jq -r --arg t "$TAG" '.[] | select(.tag_name == $t) | .draft')" = true ] \
    || die "the release $TAG is not a draft"
  printf '%s\n' "$rel" | jq -r --arg t "$TAG" '.[] | select(.tag_name == $t) | .id'
}

stage_draft() {
  guard
  stage_check_only
  local rel id f n=0
  # A draft is seen only with a write token: this is the check that check-only cannot make.
  rel=$(releases_json) || die "cannot list the releases"
  [ "$(printf '%s\n' "$rel" | jq --arg t "$TAG" '[.[] | select(.tag_name == $t)] | length')" = 0 ] \
    || die "a release or draft with the tag $TAG exists: delete it first (docs/design/release-pipeline.md)"
  id=$("$GH" api -X POST "repos/$REPO/releases" --input "$META/payload.json" </dev/null | jq -r .id) \
    || die "creating the draft failed"
  printf '%s\n' "$id" | grep -Eq '^[0-9]+$' || die "no release id from the create call: '$id'"
  for f in $(manifest_list); do
    "$GH" release upload "$TAG" "$DIST/$f" --repo "$REPO" </dev/null \
      || die "the upload of $f failed: the draft $id stays, nothing is published"
    n=$((n + 1))
  done
  check_assets "$id"
  echo "PUBLISH draft ok id=$id files=$n"
}

stage_tag() {
  guard
  setup
  local id t
  printf '%s\n' "$SHA" | grep -Eq '^[0-9a-f]{40}$' || die "SHA must be 40 hex digits: '$SHA'"
  id=$(draft_id)
  check_assets "$id"
  "$GIT" -c user.name="github-actions[bot]" -c user.email="41898282+github-actions[bot]@users.noreply.github.com" \
    tag -a "$TAG" "$SHA" -m "Release $TAG" </dev/null || die "git tag failed"
  t=$("$GIT" cat-file -t "refs/tags/$TAG" </dev/null) || die "no local tag $TAG"
  [ "$t" = tag ] || die "the tag $TAG is not annotated ($t)"
  "$GIT" push origin "refs/tags/$TAG" </dev/null \
    || die "the tag push failed: the draft $id stays, nothing is published"
  echo "PUBLISH tag ok tag=$TAG sha=$SHA"
}

stage_publish() {
  guard
  setup
  local peeled rel
  peeled=$("$GIT" ls-remote --tags origin </dev/null | awk -v r="refs/tags/$TAG^{}" '$2 == r { print $1 }') \
    || die "cannot read the tags of origin"
  [ "$peeled" = "$SHA" ] || die "the remote tag $TAG is not an annotated tag on $SHA (got '$peeled'): run the stage tag first"
  "$GH" release edit "$TAG" --draft=false --verify-tag --repo "$REPO" </dev/null || die "publishing the draft failed"
  rel=$("$GH" api "repos/$REPO/releases/tags/$TAG" </dev/null) || die "cannot read the release $TAG"
  printf '%s\n' "$rel" | jq -e --arg t "$TAG" '.draft == false and .tag_name == $t' >/dev/null \
    || die "the release $TAG is not published"
  check_assets "$(printf '%s\n' "$rel" | jq -r .id)"
  echo "PUBLISH publish ok tag=$TAG"
}

case "${1:-}" in
  --self-test) self_test ;;
  check-only) stage_check_only ;;
  draft) stage_draft ;;
  tag) stage_tag ;;
  publish) stage_publish ;;
  *) die "usage: publish.sh check-only|draft|tag|publish | --self-test" ;;
esac
