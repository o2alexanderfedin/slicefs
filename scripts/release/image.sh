#!/bin/bash
# self-test: offline
# The Docker image of a release (REL-06, #194): Debian slim, fuse3 and the glibc
# release binary of one architecture (D-09). One mode per call:
#   image.sh build VERSION ARCH ARCHIVE TAG
#                    ARCH amd64 (ARCHIVE slicefs-VERSION-linux-x86_64-gnu.tar.gz)
#                    or arm64 (ARCHIVE slicefs-VERSION-linux-aarch64-gnu.tar.gz);
#                    VERSION has the leading v. Builds image/Dockerfile with the
#                    labels version=VERSION and archive-sha256=<sha256 of ARCHIVE>.
#   image.sh test TAG VERSION
#                    --version prints "slicefs <VERSION without v>"; the version
#                    label is VERSION; fusermount3 -V works; a store mounts in a
#                    container with --device /dev/fuse --cap-add SYS_ADMIN.
#                    Last line: "IMAGE ok tag=<TAG> version=<VERSION> mount=ok".
#   image.sh save TAG FILE    docker save -o FILE TAG
#   image.sh push    guard; check the two gnu archives of DIST against
#                    DIST/SHA256SUMS; load IMAGES/image-amd64.tar and
#                    image-arm64.tar; check the version label (= TAG), the
#                    archive-sha256 label (= the SHA256SUMS line of its archive)
#                    and the architecture of each; only then log in to ghcr.io
#                    (token on stdin), push <TAG>-amd64 and <TAG>-arm64, join
#                    them into the manifest list <TAG> (and latest when TAG has
#                    no "-"), check that the list has linux/amd64 and
#                    linux/arm64, pull the amd64 image by digest and check
#                    --version. Last line: "IMAGE PUSH ok tag=<TAG> digest=<list>".
#   image.sh --self-test      offline cases (push with the docker stub of testdata/image/)
# Env: DOCKER (default docker) replaces the docker CLI. push also reads REPO
# (owner/name), TAG (the version, vX.Y.Z), DIST, IMAGES, MODE (pr, dry-run or
# release), GH_TOKEN (the registry token), GITHUB_ACTOR and, if set,
# GITHUB_STEP_SUMMARY.
# The guard (owner rule) is the first code of push: it exits 1 unless
# GITHUB_ACTIONS=true, GITHUB_EVENT_NAME=workflow_dispatch,
# GITHUB_REF=refs/heads/main and MODE=release. The only other way through is the
# self-test: IMAGE_SELFTEST=1 with DOCKER = the stub of testdata/image/ and
# REPO=selftest/selftest. A dry run pushes no image (D-11).
# The token goes to docker only on stdin of "docker login": push removes
# GH_TOKEN and GITHUB_TOKEN from the environment before the first docker call.
# The containers of test have names made from TAG (<tag>-version, -fuse, -mount).
set -euo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
. "$HERE/common.sh"

LABEL_VERSION=org.opencontainers.image.version
LABEL_SHA=io.github.o2alexanderfedin.slicefs.archive-sha256

# The Rust target arch of the archive of image arch $1.
triple_of() {
  case "$1" in
    amd64) echo x86_64 ;;
    arm64) echo aarch64 ;;
    *) die "ARCH must be amd64 or arm64, not '$1'" ;;
  esac
}

check_version() {
  case "$1" in
    v[0-9]*.*) ;;
    *) die "VERSION must look like v1.2.3, not '$1'" ;;
  esac
}

build_image() {
  [ $# = 4 ] || die "usage: image.sh build VERSION ARCH ARCHIVE TAG"
  local version="$1" arch="$2" arc="$3" tag="$4" triple base want tmp dir sha
  check_version "$version"
  triple=$(triple_of "$arch")
  base=$(basename "$arc")
  want="slicefs-$version-linux-$triple-gnu.tar.gz"
  [ "$base" = "$want" ] || die "the archive of $arch must be $want, not $base"
  [ -f "$arc" ] || die "no such archive: $arc"
  need tar
  need "$D"
  tmp=$(new_tmpdir)
  trap "rm -rf '$tmp'" EXIT
  mkdir -p "$tmp/x" "$tmp/ctx/$arch"
  tar -xzf "$arc" -C "$tmp/x" </dev/null
  dir="${base%.tar.gz}"
  [ -x "$tmp/x/$dir/slicefs" ] || die "no executable $dir/slicefs in $base"
  cp "$tmp/x/$dir/slicefs" "$tmp/ctx/$arch/slicefs"
  chmod 0755 "$tmp/ctx/$arch/slicefs"
  cp "$HERE/image/Dockerfile" "$tmp/ctx/Dockerfile"
  sha=$(sha256_of "$arc")
  echo "image.sh: build $tag ($arch, $base, sha256 $sha)"
  "$D" build --platform "linux/$arch" --provenance=false --sbom=false \
    --build-arg "VERSION=$version" --build-arg "ARCHIVE_SHA256=$sha" \
    -t "$tag" "$tmp/ctx" </dev/null
  echo "IMAGE built tag=$tag arch=$arch version=$version"
}

# The script of the mount test. It runs as root in the image, in a private
# mount namespace, with bash (part of the Debian base). The waits of
# scripts/docker-linux-test/run.sh: the first mount comes when the container
# is 45 s old; the mount point must show within 20 s; the daemon must exit
# within 10 s after the unmount. Each file operation has a kill timeout.
mount_script() {
  cat <<'EOF'
set -u
R=/tmp/run
mkdir -p $R/src $R/mnt
head -c 100000 /dev/urandom > $R/src/seed.bin
head -c 100000 /dev/urandom > $R/new.bin
case $(uname -r) in *orbstack*) w=$((45 - SECONDS)); [ $w -le 0 ] || sleep $w;; esac
F=0
step() { local n=$1 t=$2; shift 2
  if timeout -s KILL $t "$@" >/dev/null 2>&1; then echo "  $n: ok"; else echo "  $n: FAIL"; F=1; fi; }
# The seed flow: a new store, the tag base, and the branch main that the
# mount uses (SLICEFS_BRANCH).
export SLICEFS_BRANCH=main
step store-create 60 slicefs store create $R/store
step seed 60 slicefs seed $R/store $R/src --name base
step root-clone 60 slicefs root clone $R/store base --name main
slicefs mount --store $R/store $R/mnt </dev/null > $R/mount.log 2>&1 &
MP=$!
for i in $(seq 1 20); do mountpoint -q $R/mnt && break; sleep 1; done
if ! mountpoint -q $R/mnt; then
  echo "  mount: FAIL (no mount point after 20 s)"; tail -n 20 $R/mount.log; kill -9 $MP 2>/dev/null; exit 1
fi
echo "  mount: ok"
step write 10 cp $R/new.bin $R/mnt/new.bin
step read-seed 10 cmp $R/src/seed.bin $R/mnt/seed.bin
step read-new 10 cmp $R/new.bin $R/mnt/new.bin
step unmount 15 slicefs unmount $R/mnt
for i in $(seq 1 20); do kill -0 $MP 2>/dev/null || break; sleep .5; done
if kill -0 $MP 2>/dev/null; then echo "  daemon-exit: FAIL (still running 10 s after unmount)"; F=1; kill -9 $MP
else echo "  daemon-exit: ok"; fi
[ $F = 0 ] || { tail -n 20 $R/mount.log; exit 1; }
echo "MOUNT ok"
EOF
}

test_image() {
  [ $# = 2 ] || die "usage: image.sh test TAG VERSION"
  local tag="$1" version="$2" plat name out label tmp rc=0
  check_version "$version"
  need "$D"
  plat=$("$D" image inspect --format '{{.Os}}/{{.Architecture}}' "$tag" </dev/null) || die "no image $tag"
  name=$(printf '%s' "$tag" | tr -c 'A-Za-z0-9_.-' '-')
  echo "image.sh: test $tag ($plat)"
  label=$("$D" image inspect --format "{{index .Config.Labels \"$LABEL_VERSION\"}}" "$tag" </dev/null)
  [ "$label" = "$version" ] || die "the version label of $tag is '$label', not $version"
  out=$("$D" run --rm --name "$name-version" --platform "$plat" "$tag" --version </dev/null)
  echo "  --version: $out"
  [ "$out" = "slicefs ${version#v}" ] || die "--version printed '$out', not 'slicefs ${version#v}'"
  out=$("$D" run --rm --name "$name-fuse" --platform "$plat" --entrypoint fusermount3 "$tag" -V </dev/null 2>&1) \
    || die "fusermount3 -V failed: $out"
  echo "  fusermount3 -V: $out"
  tmp=$(new_tmpdir)
  trap "rm -rf '$tmp'" EXIT
  "$D" run --rm --name "$name-mount" --platform "$plat" \
    --device /dev/fuse --cap-add SYS_ADMIN --security-opt apparmor=unconfined \
    --entrypoint unshare "$tag" -m --propagation private bash -c "$(mount_script)" \
    </dev/null 2>&1 | tee "$tmp/mount.log" || rc=$?
  [ "$rc" = 0 ] || die "the mount test failed (exit $rc) in $tag"
  grep -Fxq "MOUNT ok" "$tmp/mount.log" || die "the mount test printed no 'MOUNT ok' line"
  echo "IMAGE ok tag=$tag version=$version mount=ok"
}

save_image() {
  [ $# = 2 ] || die "usage: image.sh save TAG FILE"
  need "$D"
  "$D" save -o "$2" "$1" </dev/null
  echo "IMAGE saved tag=$1 file=$2 bytes=$(wc -c < "$2" | tr -d ' ')"
}

refuse() { echo "image.sh: refused: $*" >&2; exit 1; }

# The owner rule: no push outside a release run from main. A copy of the guard
# of publish.sh. Only docker calls that come after this function can push.
guard() {
  if [ "${IMAGE_SELFTEST:-}" = 1 ]; then
    local p d want
    [ -n "${DOCKER:-}" ] || refuse "self-test: DOCKER is not set"
    p=$(command -v "$DOCKER") || refuse "self-test: DOCKER not found: $DOCKER"
    d=$(cd "$(dirname "$p")" && pwd -P)
    want=$(cd "$HERE/testdata/image" && pwd -P)
    [ "$d" = "$want" ] || refuse "self-test: DOCKER must be the stub in scripts/release/testdata/image, not $p"
    [ "${REPO:-}" = selftest/selftest ] || refuse "self-test: REPO must be selftest/selftest, not '${REPO:-}'"
    return 0
  fi
  [ "${GITHUB_ACTIONS:-}" = true ] || refuse "GITHUB_ACTIONS is not true (only GitHub Actions can push an image)"
  [ "${GITHUB_EVENT_NAME:-}" = workflow_dispatch ] || refuse "GITHUB_EVENT_NAME is '${GITHUB_EVENT_NAME:-}', not workflow_dispatch"
  [ "${GITHUB_REF:-}" = refs/heads/main ] || refuse "GITHUB_REF is '${GITHUB_REF:-}', not refs/heads/main"
  [ "${MODE:-}" = release ] || refuse "MODE is '${MODE:-}', not release"
}

# The SHA256SUMS hash of file $1 of DIST (one line, else empty).
sums_of() {
  awk -v n="$1" '$2 == n || $2 == "*" n {print $1}' "$DIST/SHA256SUMS"
}

push_images() {
  guard
  local token="${GH_TOKEN:-}" k
  unset GH_TOKEN GITHUB_TOKEN
  for k in REPO TAG DIST IMAGES GITHUB_ACTOR; do
    [ -n "${!k:-}" ] || die "$k is not set"
  done
  [ -n "$token" ] || die "GH_TOKEN is not set"
  check_version "$TAG"
  need jq
  need "$D"
  [ -f "$DIST/SHA256SUMS" ] || die "no $DIST/SHA256SUMS"
  local reg arch triple arc want got name names="" info v s a json list amd arm out
  reg="ghcr.io/$(printf '%s' "$REPO" | tr '[:upper:]' '[:lower:]')"
  # 1. the two gnu archives match SHA256SUMS (no docker call before this).
  for arch in amd64 arm64; do
    triple=$(triple_of "$arch")
    arc="slicefs-$TAG-linux-$triple-gnu.tar.gz"
    want=$(sums_of "$arc")
    [ -n "$want" ] && [ "$(printf '%s\n' "$want" | wc -l | tr -d ' ')" = 1 ] || die "no single SHA256SUMS line for $arc"
    [ -f "$DIST/$arc" ] || die "no $DIST/$arc"
    got=$(sha256_of "$DIST/$arc")
    [ "$got" = "$want" ] || die "$arc does not match SHA256SUMS ($got, not $want)"
    [ -f "$IMAGES/image-$arch.tar" ] || die "no $IMAGES/image-$arch.tar"
  done
  # 2. load both saved images (the bytes that the test job tested).
  for arch in amd64 arm64; do
    out=$("$D" load -i "$IMAGES/image-$arch.tar" </dev/null)
    name=$(printf '%s\n' "$out" | sed -n 's/^Loaded image: //p' | tail -n 1)
    [ -n "$name" ] || die "docker load of image-$arch.tar printed no 'Loaded image:' line"
    case " $names " in *" $name "*) die "image-amd64.tar and image-arm64.tar have one name: $name" ;; esac
    names="$names $name"
    eval "name_$arch=\$name"
  done
  # 3. the labels and the architecture of each image, before the login.
  for arch in amd64 arm64; do
    eval "name=\$name_$arch"
    info=$("$D" image inspect --format "{{index .Config.Labels \"$LABEL_VERSION\"}}|{{index .Config.Labels \"$LABEL_SHA\"}}|{{.Architecture}}" "$name" </dev/null)
    IFS='|' read -r v s a <<< "$info"
    [ "$v" = "$TAG" ] || die "the version label of $name is '$v', not $TAG"
    arc="slicefs-$TAG-linux-$(triple_of "$arch")-gnu.tar.gz"
    want=$(sums_of "$arc")
    [ "$s" = "$want" ] || die "the archive-sha256 label of $name is '$s', not the SHA256SUMS line of $arc ($want)"
    [ "$a" = "$arch" ] || die "the architecture of $name is '$a', not $arch"
  done
  # 4. log in (the token only on stdin), push the two tested images.
  printf '%s' "$token" | "$D" login ghcr.io -u "$GITHUB_ACTOR" --password-stdin
  token=""
  for arch in amd64 arm64; do
    eval "name=\$name_$arch"
    "$D" tag "$name" "$reg:$TAG-$arch" </dev/null
    "$D" push "$reg:$TAG-$arch" </dev/null
  done
  # 5. one manifest list with the version tag (and latest for a release).
  local tags=(-t "$reg:$TAG")
  case "$TAG" in *-*) ;; *) tags+=(-t "$reg:latest") ;; esac
  "$D" buildx imagetools create "${tags[@]}" "$reg:$TAG-amd64" "$reg:$TAG-arm64" </dev/null
  json=$("$D" buildx imagetools inspect "$reg:$TAG" --format '{{json .Manifest}}' </dev/null)
  list=$(printf '%s' "$json" | jq -r '.digest // empty')
  amd=$(printf '%s' "$json" | jq -r '[.manifests[]? | select(.platform.os == "linux" and .platform.architecture == "amd64") | .digest] | first // empty')
  arm=$(printf '%s' "$json" | jq -r '[.manifests[]? | select(.platform.os == "linux" and .platform.architecture == "arm64") | .digest] | first // empty')
  for k in list amd arm; do
    eval "v=\$$k"
    case "$v" in
      sha256:????????????????????????????????????????????????????????????????) ;;
      *) case "$k" in
           amd) die "the manifest list $reg:$TAG has no linux/amd64" ;;
           arm) die "the manifest list $reg:$TAG has no linux/arm64" ;;
           *) die "no digest for the manifest list $reg:$TAG" ;;
         esac ;;
    esac
  done
  # 6. the pushed amd64 image, pulled by digest, prints its version.
  "$D" pull "$reg@$amd" </dev/null
  out=$("$D" run --rm --platform linux/amd64 "$reg@$amd" --version </dev/null)
  [ "$out" = "slicefs ${TAG#v}" ] || die "the pushed image $reg@$amd printed '$out', not 'slicefs ${TAG#v}'"
  if [ -n "${GITHUB_STEP_SUMMARY:-}" ]; then
    {
      echo "### Docker image $reg:$TAG"
      echo ""
      echo "- manifest list $list"
      echo "- linux/amd64 $amd"
      echo "- linux/arm64 $arm"
    } >> "$GITHUB_STEP_SUMMARY"
  fi
  echo "IMAGE PUSH ok tag=$TAG digest=$list"
}

self_test() {
  local self="$HERE/image.sh"
  echo "image.sh self-test"
  # Argument refusals come before any docker call (DOCKER is a path that does not exist).
  local nod=/nonexistent/docker
  st_run "build: ARCH is not amd64 or arm64" 1 env DOCKER="$nod" "$BASH" "$self" build v1.2.3 x86_64 slicefs-v1.2.3-linux-x86_64-gnu.tar.gz t
  st_has "names the ARCH" "ARCH must be amd64 or arm64"
  st_run "build: amd64 with the aarch64 archive" 1 env DOCKER="$nod" "$BASH" "$self" build v1.2.3 amd64 slicefs-v1.2.3-linux-aarch64-gnu.tar.gz t
  st_has "names the right archive" "must be slicefs-v1.2.3-linux-x86_64-gnu.tar.gz"
  st_run "build: arm64 with the x86_64 archive" 1 env DOCKER="$nod" "$BASH" "$self" build v1.2.3 arm64 slicefs-v1.2.3-linux-x86_64-gnu.tar.gz t
  st_has "names the right archive" "must be slicefs-v1.2.3-linux-aarch64-gnu.tar.gz"
  st_run "build: a musl archive" 1 env DOCKER="$nod" "$BASH" "$self" build v1.2.3 amd64 slicefs-v1.2.3-linux-x86_64-musl.tar.gz t
  st_has "names the gnu archive" "must be slicefs-v1.2.3-linux-x86_64-gnu.tar.gz"
  st_run "build: VERSION with no v" 1 env DOCKER="$nod" "$BASH" "$self" build 1.2.3 amd64 slicefs-1.2.3-linux-x86_64-gnu.tar.gz t
  st_has "names the VERSION" "VERSION must look like v1.2.3"
  st_hasnt "no docker call" "missing tool"

  # push: a fixture of DIST and IMAGES per case, the docker stub, a clean env.
  local tmp; tmp=$(new_tmpdir)
  trap "rm -rf '$tmp'" EXIT
  local stub="$HERE/testdata/image/docker" tok=dummy-token-51 c
  mkfix() { # DIR VERSION: DIST (two gnu archives, SHA256SUMS) and IMAGES that match
    local d="$1" v="$2" a t
    mkdir -p "$d/dist" "$d/images" "$d/state"
    : > "$d/log"
    for a in amd64 arm64; do
      t=x86_64; [ $a = arm64 ] && t=aarch64
      echo "archive $a $v" > "$d/dist/slicefs-$v-linux-$t-gnu.tar.gz"
    done
    echo "other file" > "$d/dist/slicefs-$v-linux-x86_64-musl.tar.gz"
    (cd "$d/dist" && for f in $(ls | LC_ALL=C sort); do echo "$(sha256_of "$f")  $f"; done) > "$d/sums"
    mv "$d/sums" "$d/dist/SHA256SUMS"
    mkimg "$d" amd64 "local/slicefs:amd64" "$v" "$(sha256_of "$d/dist/slicefs-$v-linux-x86_64-gnu.tar.gz")" amd64
    mkimg "$d" arm64 "local/slicefs:arm64" "$v" "$(sha256_of "$d/dist/slicefs-$v-linux-aarch64-gnu.tar.gz")" arm64
  }
  mkimg() { # DIR FILE-ARCH NAME VERSION SHA ARCH
    printf 'name=%s\nversion=%s\nsha=%s\narch=%s\n' "$3" "$4" "$5" "$6" > "$1/images/image-$2.tar"
  }
  # push DIR VAR=VALUE...: image.sh push with only these variables of the guard.
  push() {
    local d="$1"; shift
    env -u GITHUB_ACTIONS -u GITHUB_EVENT_NAME -u GITHUB_REF -u MODE -u IMAGE_SELFTEST \
      -u DOCKER -u REPO -u TAG -u DIST -u IMAGES -u GH_TOKEN -u GITHUB_TOKEN \
      -u GITHUB_ACTOR -u GITHUB_STEP_SUMMARY \
      STUB_LOG="$d/log" STUB_STATE="$d/state" DIST="$d/dist" IMAGES="$d/images" \
      GITHUB_ACTOR=selftest GH_TOKEN="$tok" GITHUB_STEP_SUMMARY="$d/summary" "$@" \
      "$BASH" "$self" push
  }
  log_empty() { # DIR DESC
    ST_COUNT=$((ST_COUNT + 1))
    if [ -s "$1/log" ]; then st_fail "$2 (docker calls: $(tr '\n' ';' < "$1/log"))"; else echo "  ok: $2"; fi
  }
  log_hasnt() { # DIR DESC REGEX
    ST_COUNT=$((ST_COUNT + 1))
    if grep -Eq -- "$3" "$1/log"; then st_fail "$2 (log has $3)"; else echo "  ok: $2"; fi
  }
  local ST=(IMAGE_SELFTEST=1 DOCKER="$stub" REPO=selftest/selftest TAG=v1.2.3 MODE=release)
  local RG=(GITHUB_EVENT_NAME=workflow_dispatch GITHUB_REF=refs/heads/main DOCKER="$stub" REPO=selftest/selftest TAG=v1.2.3)

  # The guard: each refusal names the condition and makes no docker call.
  c="$tmp/g1"; mkfix "$c" v1.2.3
  st_run "guard: MODE=dry-run" 1 push "$c" GITHUB_ACTIONS=true "${RG[@]}" MODE=dry-run
  st_has "names MODE" "MODE is 'dry-run', not release"
  log_empty "$c" "guard MODE: no docker call"
  c="$tmp/g2"; mkfix "$c" v1.2.3
  st_run "guard: GITHUB_ACTIONS unset" 1 push "$c" "${RG[@]}" MODE=release
  st_has "names GITHUB_ACTIONS" "GITHUB_ACTIONS is not true"
  log_empty "$c" "guard GITHUB_ACTIONS: no docker call"
  c="$tmp/g3"; mkfix "$c" v1.2.3
  st_run "guard: GITHUB_EVENT_NAME=pull_request" 1 push "$c" GITHUB_ACTIONS=true "${RG[@]}" MODE=release GITHUB_EVENT_NAME=pull_request
  st_has "names GITHUB_EVENT_NAME" "GITHUB_EVENT_NAME is 'pull_request', not workflow_dispatch"
  log_empty "$c" "guard GITHUB_EVENT_NAME: no docker call"
  c="$tmp/g4"; mkfix "$c" v1.2.3
  st_run "guard: GITHUB_REF=refs/heads/develop" 1 push "$c" GITHUB_ACTIONS=true "${RG[@]}" MODE=release GITHUB_REF=refs/heads/develop
  st_has "names GITHUB_REF" "GITHUB_REF is 'refs/heads/develop', not refs/heads/main"
  log_empty "$c" "guard GITHUB_REF: no docker call"
  c="$tmp/g5"; mkfix "$c" v1.2.3
  st_run "self-test guard: DOCKER unset" 1 push "$c" IMAGE_SELFTEST=1 REPO=selftest/selftest TAG=v1.2.3 MODE=release
  st_has "names DOCKER" "self-test: DOCKER is not set"
  log_empty "$c" "self-test guard DOCKER unset: no docker call"
  c="$tmp/g6"; mkfix "$c" v1.2.3
  mkdir -p "$tmp/copy"; cp "$stub" "$tmp/copy/docker"
  st_run "self-test guard: a copy of the stub outside testdata/image" 1 push "$c" "${ST[@]}" DOCKER="$tmp/copy/docker"
  st_has "names the stub folder" "self-test: DOCKER must be the stub in scripts/release/testdata/image"
  log_empty "$c" "self-test guard stub copy: no docker call"
  c="$tmp/g7"; mkfix "$c" v1.2.3
  st_run "self-test guard: the real repository" 1 push "$c" "${ST[@]}" REPO=o2alexanderfedin/slicefs
  st_has "names REPO" "self-test: REPO must be selftest/selftest"
  log_empty "$c" "self-test guard REPO: no docker call"

  # The flow of a release.
  c="$tmp/ok"; mkfix "$c" v1.2.3
  st_run "push v1.2.3 (self-test guard)" 0 push "$c" "${ST[@]}"
  st_line "last line" "IMAGE PUSH ok tag=v1.2.3 digest=sha256:1111111111111111111111111111111111111111111111111111111111111111"
  ST_COUNT=$((ST_COUNT + 1))
  local order; order=$(awk '{print $1}' "$c/log" | tr '\n' ' ')
  if [ "$order" = "load load inspect inspect login tag push tag push imagetools-create imagetools-inspect pull run " ]; then
    echo "  ok: call order"
  else st_fail "call order: $order"; fi
  ST_OUT=$(cat "$c/log")
  st_has "pushes the amd64 tag" "push ghcr.io/selftest/selftest:v1.2.3-amd64"
  st_has "pushes the arm64 tag" "push ghcr.io/selftest/selftest:v1.2.3-arm64"
  st_has "the version tag" "-t ghcr.io/selftest/selftest:v1.2.3 "
  st_has "latest for a release" "-t ghcr.io/selftest/selftest:latest"
  st_has "the token on stdin of login" "login ghcr.io -u selftest stdin-bytes=${#tok}"
  st_hasnt "no token in an argument" "$tok"
  st_hasnt "no token in the environment of docker" "TOKEN-SEEN"
  ST_OUT=$(cat "$c/summary" 2>/dev/null || true)
  st_has "summary: list digest" "sha256:1111111111111111111111111111111111111111111111111111111111111111"
  st_has "summary: amd64 digest" "linux/amd64 sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
  st_has "summary: arm64 digest" "linux/arm64 sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
  c="$tmp/okreal"; mkfix "$c" v1.2.3
  st_run "the real guard with its four conditions (stub docker)" 0 push "$c" GITHUB_ACTIONS=true "${RG[@]}" MODE=release
  c="$tmp/rc"; mkfix "$c" v1.2.3-rc.1
  st_run "push v1.2.3-rc.1" 0 push "$c" "${ST[@]}" TAG=v1.2.3-rc.1
  ST_OUT=$(cat "$c/log")
  st_has "the rc version tag" "-t ghcr.io/selftest/selftest:v1.2.3-rc.1"
  st_hasnt "no latest for a pre-release" ":latest"

  # Refusals before the login: no login and no push.
  c="$tmp/badver"; mkfix "$c" v1.2.3
  mkimg "$c" arm64 local/slicefs:arm64 v1.2.4 "$(sha256_of "$c/dist/slicefs-v1.2.3-linux-aarch64-gnu.tar.gz")" arm64
  st_run "a version label that differs" 1 push "$c" "${ST[@]}"
  st_has "names the label" "version label of local/slicefs:arm64 is 'v1.2.4'"
  log_hasnt "$c" "version label: no login, no push" '^(login|push|tag)'
  c="$tmp/badsha"; mkfix "$c" v1.2.3
  mkimg "$c" amd64 local/slicefs:amd64 v1.2.3 0000000000000000000000000000000000000000000000000000000000000000 amd64
  st_run "an archive-sha256 label that differs from SHA256SUMS" 1 push "$c" "${ST[@]}"
  st_has "names the archive" "slicefs-v1.2.3-linux-x86_64-gnu.tar.gz"
  log_hasnt "$c" "archive-sha256 label: no login, no push" '^(login|push|tag)'
  c="$tmp/badarch"; mkfix "$c" v1.2.3
  mkimg "$c" arm64 local/slicefs:arm64 v1.2.3 "$(sha256_of "$c/dist/slicefs-v1.2.3-linux-aarch64-gnu.tar.gz")" amd64
  st_run "an image whose architecture is not its name" 1 push "$c" "${ST[@]}"
  st_has "names the architecture" "architecture of local/slicefs:arm64 is 'amd64', not arm64"
  log_hasnt "$c" "architecture: no login, no push" '^(login|push|tag)'
  c="$tmp/samename"; mkfix "$c" v1.2.3
  mkimg "$c" arm64 local/slicefs:amd64 v1.2.3 "$(sha256_of "$c/dist/slicefs-v1.2.3-linux-aarch64-gnu.tar.gz")" arm64
  st_run "two saved images with one name" 1 push "$c" "${ST[@]}"
  log_hasnt "$c" "one name: no login, no push" '^(login|push|tag)'
  c="$tmp/badsum"; mkfix "$c" v1.2.3
  echo changed >> "$c/dist/slicefs-v1.2.3-linux-aarch64-gnu.tar.gz"
  st_run "an archive that does not match SHA256SUMS" 1 push "$c" "${ST[@]}"
  st_has "names the archive" "slicefs-v1.2.3-linux-aarch64-gnu.tar.gz does not match SHA256SUMS"
  log_empty "$c" "SHA256SUMS: no docker call (no load)"

  # Checks after the push.
  c="$tmp/noarm"; mkfix "$c" v1.2.3
  st_run "a manifest list with no linux/arm64" 1 push "$c" "${ST[@]}" STUB_NO_ARM64=1
  st_has "names the platform" "no linux/arm64"
  c="$tmp/badrun"; mkfix "$c" v1.2.3
  st_run "the pushed amd64 image prints another version" 1 push "$c" "${ST[@]}" STUB_RUN_OUT="slicefs 0.0.1"
  st_has "names the output" "slicefs 0.0.1"
  st_done
}

D="${DOCKER:-docker}"
case "${1:-}" in
  build) shift; build_image "$@" ;;
  test) shift; test_image "$@" ;;
  save) shift; save_image "$@" ;;
  push) push_images ;;
  --self-test) self_test ;;
  *) die "usage: image.sh build|test|save ... | push | --self-test" ;;
esac
