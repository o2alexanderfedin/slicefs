#!/bin/bash
# self-test: macos
# The checks of a macOS slicefs binary (REL-01, #179), with lipo and otool:
#   macos-check.sh thin BIN ARCH    lipo -archs BIN is exactly ARCH
#   macos-check.sh universal BIN    lipo -archs BIN is exactly arm64 and x86_64
#   macos-check.sh --self-test      builds small C fixtures with cc and lipo (macOS only)
# Both modes also check each slice (otool -arch A): it loads @rpath/libfuse-t.dylib
# and has exactly one LC_RPATH, with the path /usr/local/lib (where the FUSE-T
# installer puts the library). Plain otool shows only one slice of a universal
# file, so the check runs once per slice.
# Last line: "MACOS ok mode=<mode> archs=<archs> rpath=/usr/local/lib"; one line
# per problem on stderr (exit 1).
set -euo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
. "$HERE/common.sh"

self_test() {
  need cc; need lipo; need otool
  local tmp; tmp=$(new_tmpdir)
  trap "rm -rf '$tmp'" EXIT
  local self="$HERE/macos-check.sh" f="$tmp/fx"
  mkdir -p "$f/lib"
  printf 'int main(void) { return 0; }\n' > "$tmp/main.c"
  printf 'int fuse_t_stub(void) { return 0; }\n' > "$tmp/lib.c"
  # A stand-in for the FUSE-T library, with its install name; the real one is not needed.
  cc -arch x86_64 -arch arm64 -arch arm64e -dynamiclib -install_name @rpath/libfuse-t.dylib \
    -o "$f/lib/libfuse-t.dylib" "$tmp/lib.c" </dev/null
  mk() { # NAME ARCH LINK(fuse|nofuse) RPATH...
    local name="$1" arch="$2" link="$3" args=() p
    shift 3
    for p in "$@"; do args+=("-Wl,-rpath,$p"); done
    if [ "$link" = fuse ]; then args+=("-L$f/lib" -lfuse-t); fi
    cc -arch "$arch" -o "$f/$name" "$tmp/main.c" ${args[@]+"${args[@]}"} </dev/null
  }
  mk x86 x86_64 fuse /usr/local/lib
  mk arm arm64 fuse /usr/local/lib
  mk arm64e arm64e fuse /usr/local/lib
  mk x86-norpath x86_64 fuse
  mk arm-norpath arm64 fuse
  mk x86-tworpath x86_64 fuse /usr/local/lib /opt/fuse/lib
  mk x86-otherrpath x86_64 fuse /opt/fuse/lib
  mk x86-nofuse x86_64 nofuse /usr/local/lib
  lipo -create -output "$f/univ" "$f/x86" "$f/arm"
  lipo -create -output "$f/univ-bad-arm" "$f/x86" "$f/arm-norpath"
  lipo -create -output "$f/univ-bad-x86" "$f/x86-norpath" "$f/arm"
  lipo -create -output "$f/univ3" "$f/x86" "$f/arm" "$f/arm64e"

  echo "macos-check.sh self-test"
  st_run "a good universal binary" 0 "$BASH" "$self" universal "$f/univ"
  st_line "result line" "MACOS ok mode=universal archs=arm64 x86_64 rpath=/usr/local/lib"
  st_run "a good thin x86_64 binary" 0 "$BASH" "$self" thin "$f/x86" x86_64
  st_line "thin result line" "MACOS ok mode=thin archs=x86_64 rpath=/usr/local/lib"
  st_run "a good thin arm64 binary" 0 "$BASH" "$self" thin "$f/arm" arm64
  st_run "a thin binary is not universal" 1 "$BASH" "$self" universal "$f/x86"
  st_has "names the missing slice" "arm64"
  st_run "thin with the wrong arch" 1 "$BASH" "$self" thin "$f/x86" arm64
  st_run "a universal binary is not thin" 1 "$BASH" "$self" thin "$f/univ" x86_64
  st_run "universal, the arm64 slice has no rpath" 1 "$BASH" "$self" universal "$f/univ-bad-arm"
  st_has "names the slice" "arm64"
  st_has "names LC_RPATH" "LC_RPATH"
  st_run "universal, the x86_64 slice has no rpath" 1 "$BASH" "$self" universal "$f/univ-bad-x86"
  st_has "names the slice" "x86_64"
  st_run "no rpath" 1 "$BASH" "$self" thin "$f/x86-norpath" x86_64
  st_has "names LC_RPATH" "LC_RPATH"
  st_run "two rpaths" 1 "$BASH" "$self" thin "$f/x86-tworpath" x86_64
  st_has "names the count" "2 LC_RPATH"
  st_run "an rpath that is not /usr/local/lib" 1 "$BASH" "$self" thin "$f/x86-otherrpath" x86_64
  st_has "names the path" "/opt/fuse/lib"
  st_run "no FUSE-T link" 1 "$BASH" "$self" thin "$f/x86-nofuse" x86_64
  st_has "names the library" "@rpath/libfuse-t.dylib"
  st_run "a third slice" 1 "$BASH" "$self" universal "$f/univ3"
  st_has "names the extra slice" "arm64e"
  st_run "no such file" 1 "$BASH" "$self" universal "$f/none"
  st_run "a bad arch name" 1 "$BASH" "$self" thin "$f/x86" i386
  st_run "bad usage" 1 "$BASH" "$self" thin "$f/x86"
  st_done
}

case "${1:-}" in
  --self-test) self_test ;;
  *) die "not done" ;;
esac
