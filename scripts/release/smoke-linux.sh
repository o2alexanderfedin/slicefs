#!/bin/bash
# self-test: none (needs Docker and /dev/fuse; every Linux leg runs it)
# The Linux mount smoke of one release archive (REL-03, #183): the shipped
# binary, as a user gets it, in a clean image with no Rust and no libfuse.
#   smoke-linux.sh ARCHIVE IMAGE EXPECT_ALLOCATOR
#     ARCHIVE           slicefs-vX.Y.Z-linux-<arch>-<libc>.tar.gz (package.sh)
#     IMAGE             debian or alpine (scripts/release/smoke/Dockerfile.<IMAGE>)
#     EXPECT_ALLOCATOR  glibc (a gnu build) or none (a musl build); see mt-linux.sh
# In the container: check-binary.sh (version from the archive name, --help,
# S3 code), then a wait until the container is 45 s old, then
# scripts/docker-linux-test/mt-linux.sh with SLICEFS_WORKERS=4. The container
# options and the wait are those of scripts/docker-linux-test/run.sh.
# It fails when a step fails or the mount does not print "Workers: 4 (set)".
# Last line: "SMOKE ok image=<IMAGE> allocator=<EXPECT_ALLOCATOR> version=<V>".
set -euo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
. "$HERE/common.sh"

[ $# = 3 ] || die "usage: smoke-linux.sh ARCHIVE debian|alpine glibc|none"
arc="$1" image="$2" alloc="$3"
case "$image" in debian|alpine) ;; *) die "unknown image: $image (debian or alpine)" ;; esac
case "$alloc" in glibc|none) ;; *) die "EXPECT_ALLOCATOR must be glibc or none, not '$alloc'" ;; esac
need docker
need tar
[ -f "$arc" ] || die "no such archive: $arc"

base=$(basename "$arc")
case "$base" in
  slicefs-v*-linux-*.tar.gz) ;;
  *) die "not the name of a Linux release archive: $base" ;;
esac
rest="${base#slicefs-}"
version="${rest%%-linux-*}"
dir="${base%.tar.gz}"

tmp=$(new_tmpdir)
trap "rm -rf '$tmp'" EXIT
tar -xzf "$arc" -C "$tmp" </dev/null
[ -x "$tmp/$dir/slicefs" ] || die "no executable $dir/slicefs in $base"

tag="slicefs-release-smoke-$image"
docker build -q -t "$tag" -f "$HERE/smoke/Dockerfile.$image" "$HERE/smoke" </dev/null >/dev/null

echo "smoke-linux.sh: $base in $image, EXPECT_ALLOCATOR=$alloc"
rc=0
docker run --rm --device /dev/fuse --cap-add SYS_ADMIN --security-opt apparmor=unconfined \
  -v "$REPO_ROOT/scripts/docker-linux-test":/dk:ro -v "$HERE":/rel:ro -v "$tmp/$dir":/bin-under-test:ro \
  -e SLICEFS_WORKERS=4 -e EXPECT_ALLOCATOR="$alloc" -e VERSION="$version" "$tag" \
  unshare -m --propagation private bash -c '
    set -e
    bash /rel/check-binary.sh /bin-under-test/slicefs "$VERSION"
    case $(uname -r) in *orbstack*) w=$((45 - SECONDS)); [ $w -le 0 ] || sleep $w;; esac
    bash /dk/mt-linux.sh /bin-under-test/slicefs' </dev/null 2>&1 | tee "$tmp/smoke.log" || rc=$?

[ "$rc" = 0 ] || die "the mount smoke failed (exit $rc) for $base in $image"
grep -Fxq '  workers-line: Workers: 4 (set)' "$tmp/smoke.log" || die "the mount printed no 'Workers: 4 (set)' line"
echo "SMOKE ok image=$image allocator=$alloc version=$version"
