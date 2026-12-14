#!/bin/bash
# self-test: none (needs Docker; release-dist.yml and the local test run it)
# Install one package of packages.sh in a clean container, check it, remove it.
#   test-package.sh FILE IMAGE V
# FILE is slicefs-V-linux-<x86_64|aarch64>.<deb|rpm>; IMAGE is a Docker image
# (debian:12, ubuntu:24.04, fedora:N, rockylinux:9, ...); V is the tag.
# One `docker run --rm` of IMAGE for the platform of the package arch, with the
# folder of FILE mounted read-only at /pkg. In the container: install FILE with
# apt-get or dnf (this pulls fuse3), check the file list, the owner and mode
# of /usr/bin/slicefs, `slicefs --version` and `fusermount3 -V`, remove the
# package, check that /usr/bin/slicefs is gone. Last line:
#   PKG ok file=<name> image=<IMAGE>
# Env: TEST_PKG_NAME, the container name (optional).
set -euo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
. "$HERE/common.sh"

[ $# = 3 ] || die "usage: test-package.sh FILE IMAGE V"
file="$1" image="$2" v="$3"
printf '%s\n' "$v" | grep -Eq '^v[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?$' || die "bad version (want vX.Y.Z or vX.Y.Z-pre): '$v'"
[ -f "$file" ] || die "no such file: $file"
need docker
name=$(basename "$file")
dir=$(cd "$(dirname "$file")" && pwd)
case "$name" in
  "slicefs-$v-linux-x86_64."*) platform=linux/amd64 ;;
  "slicefs-$v-linux-aarch64."*) platform=linux/arm64 ;;
  *) die "not a package name of version $v: $name" ;;
esac
case "$name" in
  *.deb) kind=deb; zsh=/usr/share/zsh/vendor-completions/_slicefs ;;
  *.rpm) kind=rpm; zsh=/usr/share/zsh/site-functions/_slicefs ;;
  *) die "not a .deb or .rpm: $name" ;;
esac

# POSIX sh: the shell of each image runs it.
inside='set -eu
fail() { echo "FAIL: $*"; exit 1; }
if [ "$KIND" = deb ]; then
  export DEBIAN_FRONTEND=noninteractive
  apt-get update
  apt-get install -y --no-install-recommends "/pkg/$PKG"
  list=$(dpkg -L slicefs)
else
  dnf install -y "/pkg/$PKG"
  list=$(rpm -ql slicefs)
fi
echo "--- file list"
printf "%s\n" "$list"
for p in /usr/bin/slicefs /usr/share/man/man1/slicefs.1.gz /usr/share/man/man1/slicefs-mount.1.gz \
    /usr/share/bash-completion/completions/slicefs /usr/share/fish/vendor_completions.d/slicefs.fish "$ZSH"; do
  printf "%s\n" "$list" | grep -qx "$p" || fail "not in the file list: $p"
done
st=$(stat -c "%U:%G %a" /usr/bin/slicefs)
echo "stat /usr/bin/slicefs: $st"
[ "$st" = "root:root 755" ] || fail "owner and mode of /usr/bin/slicefs: $st"
got=$(slicefs --version)
echo "slicefs --version: $got"
[ "$got" = "slicefs $WANT" ] || fail "want: slicefs $WANT"
fusermount3 -V || fail "fusermount3 -V"
if [ "$KIND" = deb ]; then apt-get remove -y slicefs; else dnf remove -y slicefs; fi
[ ! -e /usr/bin/slicefs ] || fail "/usr/bin/slicefs is still there after the remove"
echo "INSIDE ok"'

docker run --rm ${TEST_PKG_NAME:+--name "$TEST_PKG_NAME"} --platform "$platform" \
  -v "$dir":/pkg:ro -e PKG="$name" -e KIND="$kind" -e ZSH="$zsh" -e WANT="${v#v}" \
  "$image" sh -c "$inside" </dev/null \
  || die "the test of $name in $image failed"
echo "PKG ok file=$name image=$image"
