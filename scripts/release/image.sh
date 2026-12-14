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
#   image.sh --self-test      offline cases
# Env: DOCKER (default docker) replaces the docker CLI.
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
w=$((45 - SECONDS)); [ $w -le 0 ] || sleep $w
F=0
step() { local n=$1 t=$2; shift 2
  if timeout -s KILL $t "$@" >/dev/null 2>&1; then echo "  $n: ok"; else echo "  $n: FAIL"; F=1; fi; }
step seed 60 slicefs seed $R/store $R/src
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
  st_done
}

D="${DOCKER:-docker}"
case "${1:-}" in
  build) shift; build_image "$@" ;;
  test) shift; test_image "$@" ;;
  save) shift; save_image "$@" ;;
  --self-test) self_test ;;
  *) die "usage: image.sh build|test|save ... | --self-test" ;;
esac
