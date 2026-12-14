#!/bin/bash
# self-test: offline
# The minimum glibc of a gnu release binary (REL-01, #181), from its symbols.
#   min-glibc.sh BIN     prints "MINGLIBC <x.y>": the highest GLIBC_x.y symbol
#                        version of BIN; fails when it is above the cap
#   min-glibc.sh --self-test
# The cap is the first line of glibc-max.txt that is not a comment: the glibc
# of the build runners, so a change of the runner image is a visible diff.
# Env: OBJDUMP (default objdump; it is run as "$OBJDUMP -T BIN"),
# GLIBC_MAX_FILE (default scripts/release/glibc-max.txt).
set -euo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
. "$HERE/common.sh"

self_test() {
  local tmp; tmp=$(new_tmpdir)
  trap "rm -rf '$tmp'" EXIT
  local self="$HERE/min-glibc.sh" fx="$HERE/testdata/glibc"
  # A stub objdump: "-T FILE" prints FILE (a fixture of objdump output).
  printf '#!/bin/sh\n[ "$1" = -T ] || exit 99\ncat "$2"\n' > "$tmp/objdump"
  printf '#!/bin/sh\necho "objdump: not an ELF file" >&2\nexit 1\n' > "$tmp/objdump-fails"
  chmod 755 "$tmp/objdump" "$tmp/objdump-fails"
  printf '# a comment line\n\n2.35\n' > "$tmp/cap"
  mg() { env OBJDUMP="$tmp/objdump" GLIBC_MAX_FILE="$tmp/cap" "$BASH" "$self" "$@"; }
  echo "min-glibc.sh self-test"
  st_run "highest GLIBC_2.34, cap 2.35" 0 mg "$fx/max-2.34.txt"
  st_line "prints the value" "MINGLIBC 2.34"
  st_run "GLIBC_2.36 is above the cap" 1 mg "$fx/max-2.36.txt"
  st_has "names the value" "2.36"
  st_has "names the cap" "2.35"
  st_run "sorted by version, not by text (2.9 < 2.17)" 0 mg "$fx/max-2.17.txt"
  st_line "prints 2.17" "MINGLIBC 2.17"
  st_run "no GLIBC symbol" 1 mg "$fx/no-glibc.txt"
  st_has "says not a glibc binary" "not a glibc binary"
  st_run "objdump fails" 1 env OBJDUMP="$tmp/objdump-fails" GLIBC_MAX_FILE="$tmp/cap" "$BASH" "$self" "$fx/max-2.34.txt"
  printf '# only a comment\n' > "$tmp/nocap"
  st_run "a cap file with no value" 1 env OBJDUMP="$tmp/objdump" GLIBC_MAX_FILE="$tmp/nocap" "$BASH" "$self" "$fx/max-2.34.txt"
  st_run "the real cap file has a value" 0 grep -Eq '^[0-9]+\.[0-9]+$' "$HERE/glibc-max.txt"
  st_done
}

min_glibc() {
  local bin="$1" cap_file="${GLIBC_MAX_FILE:-$HERE/glibc-max.txt}" syms max cap
  [ -f "$bin" ] || die "no such file: $bin"
  syms=$("${OBJDUMP:-objdump}" -T "$bin" </dev/null) || die "objdump -T failed on $bin"
  # The highest x.y[.z] of the GLIBC_x.y[.z] versions, compared number by number.
  max=$(printf '%s\n' "$syms" | { grep -o 'GLIBC_[0-9][0-9.]*' || true; } | sed 's/^GLIBC_//' | awk -F. '
    { a = $1 + 0; b = $2 + 0; c = $3 + 0
      if (!seen || a > ma || (a == ma && (b > mb || (b == mb && c > mc)))) { ma = a; mb = b; mc = c; m = $0; seen = 1 } }
    END { if (seen) print m }')
  [ -n "$max" ] || die "not a glibc binary (no GLIBC_ symbol version): $bin"
  [ -f "$cap_file" ] || die "no cap file: $cap_file"
  cap=$(grep -v -e '^#' -e '^[[:space:]]*$' "$cap_file" | head -n 1)
  printf '%s\n' "$cap" | grep -Eq '^[0-9]+\.[0-9]+$' || die "no x.y value in $cap_file"
  if ! printf '%s\n%s\n' "$max" "$cap" | awk -F. '
      NR == 1 { a = $1 + 0; b = $2 + 0; c = $3 + 0 }
      NR == 2 { x = $1 + 0; y = $2 + 0 }
      END { exit !(a < x || (a == x && (b < y || (b == y && c == 0)))) }'; then
    die "$bin needs glibc $max, above the cap $cap of $(basename "$cap_file")"
  fi
  echo "MINGLIBC $max"
}

case "${1:-}" in
  --self-test) self_test ;;
  *) [ $# = 1 ] || die "usage: min-glibc.sh BIN | --self-test"; min_glibc "$1" ;;
esac
