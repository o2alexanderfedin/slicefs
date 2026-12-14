#!/bin/bash
# self-test: offline
# Assemble the one release file set (REL-02 #182, REL-05 #185) from the
# downloaded workflow artifacts.
#   assemble.sh VERSION IN_DIR DIST_DIR META_DIR [--pr]
#     IN_DIR    one folder per artifact: pkg-*/ (archives; a gnu leg also has
#               min-glibc-<platform>.txt; pkg-packages/ has the four .deb and
#               .rpm files of release-dist.yml), report-sbom/, report-safety/ (full
#               runs), report-bench/ (full runs)
#     DIST_DIR  new or empty: the release files and SHA256SUMS
#     META_DIR  new or empty: min-glibc.txt (the highest value of the gnu legs)
#               and bench.md (when report-bench has it); never release files
#     --pr      a pull request run: no safety files (manifest.sh --pr)
#   assemble.sh --self-test
# It fails when a name comes twice, or when the file list of DIST_DIR differs
# from manifest.sh. SHA256SUMS has one "<sha256>  <name>" line per other file,
# sorted by name, and is checked again after it is written.
# Last line: "ASSEMBLE ok version=<V> files=<n> min-glibc=<x.y>".
set -euo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
. "$HERE/common.sh"

self_test() {
  local tmp; tmp=$(new_tmpdir)
  trap "rm -rf '$tmp'" EXIT
  local self="$HERE/assemble.sh" v=v1.2.3
  # mkin DIR: the artifact folders of a full run, with small fake files.
  mkin() {
    local d="$1" p
    for p in linux-x86_64-musl linux-aarch64-musl linux-x86_64-gnu linux-aarch64-gnu macos-universal; do
      mkdir -p "$d/pkg-$p"
      echo "archive $p" > "$d/pkg-$p/slicefs-$v-$p.tar.gz"
    done
    # The artifact pkg-packages of release-dist.yml: the four Linux packages.
    mkdir -p "$d/pkg-packages"
    for p in x86_64.deb aarch64.deb x86_64.rpm aarch64.rpm; do
      echo "package $p" > "$d/pkg-packages/slicefs-$v-linux-$p"
    done
    echo 2.31 > "$d/pkg-linux-x86_64-gnu/min-glibc-linux-x86_64-gnu.txt"
    echo 2.35 > "$d/pkg-linux-aarch64-gnu/min-glibc-linux-aarch64-gnu.txt"
    mkdir -p "$d/report-sbom" "$d/report-safety" "$d/report-bench"
    echo '{"bomFormat":"CycloneDX"}' > "$d/report-sbom/slicefs-$v.cdx.json"
    echo "# Safety report $v" > "$d/report-safety/SAFETY-REPORT.md"
    echo "tarball" > "$d/report-safety/safety-reports-$v.tar.gz"
    printf '| write MiB/s |\n|---|\n| 1 |\n' > "$d/report-bench/bench.md"
  }
  sums_check() { # DIR: the system tool checks SHA256SUMS
    if command -v sha256sum >/dev/null 2>&1; then (cd "$1" && sha256sum -c SHA256SUMS)
    else (cd "$1" && shasum -a 256 -c SHA256SUMS); fi
  }
  list_of() { (cd "$1" && ls | sort); }
  echo "assemble.sh self-test"

  mkin "$tmp/full"
  st_run "a full run" 0 "$BASH" "$self" "$v" "$tmp/full" "$tmp/full-dist" "$tmp/full-meta"
  st_has "last line" "ASSEMBLE ok version=$v files=13 min-glibc=2.35"
  st_run "SHA256SUMS checks with the system tool" 0 sums_check "$tmp/full-dist"
  ST_COUNT=$((ST_COUNT + 1))
  if [ "$(list_of "$tmp/full-dist")" = "$("$BASH" "$HERE/manifest.sh" "$v" | sort)" ]; then echo "  ok: the list equals manifest.sh"; else st_fail "the list equals manifest.sh"; fi
  ST_COUNT=$((ST_COUNT + 1))
  if [ "$(cut -c67- "$tmp/full-dist/SHA256SUMS" | tr '\n' ' ')" = "$("$BASH" "$HERE/manifest.sh" "$v" | grep -vx SHA256SUMS | LC_ALL=C sort | tr '\n' ' ')" ]; then
    echo "  ok: SHA256SUMS has every other file, sorted"; else st_fail "SHA256SUMS has every other file, sorted"; fi
  ST_COUNT=$((ST_COUNT + 1))
  if [ "$(grep -cE "  slicefs-$v-linux-(x86_64|aarch64)\.(deb|rpm)\$" "$tmp/full-dist/SHA256SUMS")" = 4 ]; then
    echo "  ok: SHA256SUMS has the four packages"; else st_fail "SHA256SUMS has the four packages"; fi
  ST_COUNT=$((ST_COUNT + 1))
  if [ "$(cat "$tmp/full-meta/min-glibc.txt" 2>/dev/null)" = 2.35 ]; then echo "  ok: min-glibc.txt is the higher value"; else st_fail "min-glibc.txt is the higher value"; fi
  ST_COUNT=$((ST_COUNT + 1))
  if [ -f "$tmp/full-meta/bench.md" ] && [ ! -e "$tmp/full-dist/bench.md" ]; then echo "  ok: bench.md goes to META only"; else st_fail "bench.md goes to META only"; fi
  ST_COUNT=$((ST_COUNT + 1))
  if ls "$tmp/full-dist" | grep -q min-glibc; then st_fail "no min-glibc file in DIST"; else echo "  ok: no min-glibc file in DIST"; fi

  mkin "$tmp/pr"; rm -rf "$tmp/pr/report-safety" "$tmp/pr/report-bench"
  st_run "a pull request run" 0 "$BASH" "$self" "$v" "$tmp/pr" "$tmp/pr-dist" "$tmp/pr-meta" --pr
  st_has "last line" "ASSEMBLE ok version=$v files=11 min-glibc=2.35"
  ST_COUNT=$((ST_COUNT + 1))
  if [ "$(list_of "$tmp/pr-dist")" = "$("$BASH" "$HERE/manifest.sh" "$v" --pr | sort)" ]; then echo "  ok: the list equals manifest.sh --pr"; else st_fail "the list equals manifest.sh --pr"; fi
  st_run "a pull request run with no safety files, full mode" 1 "$BASH" "$self" "$v" "$tmp/pr" "$tmp/pr-dist2" "$tmp/pr-meta2"
  st_has "names a missing file" "missing: SAFETY-REPORT.md"

  mkin "$tmp/miss"; rm "$tmp/miss/pkg-linux-aarch64-musl/slicefs-$v-linux-aarch64-musl.tar.gz"
  st_run "a missing archive" 1 "$BASH" "$self" "$v" "$tmp/miss" "$tmp/miss-dist" "$tmp/miss-meta"
  st_has "names it" "missing: slicefs-$v-linux-aarch64-musl.tar.gz"
  mkin "$tmp/nopkg"; rm "$tmp/nopkg/pkg-packages/slicefs-$v-linux-aarch64.rpm"
  st_run "a missing package" 1 "$BASH" "$self" "$v" "$tmp/nopkg" "$tmp/nopkg-dist" "$tmp/nopkg-meta"
  st_has "names it" "missing: slicefs-$v-linux-aarch64.rpm"
  mkin "$tmp/extra"; echo x > "$tmp/extra/pkg-linux-x86_64-musl/notes.txt"
  st_run "an extra file" 1 "$BASH" "$self" "$v" "$tmp/extra" "$tmp/extra-dist" "$tmp/extra-meta"
  st_has "names it" "extra: notes.txt"
  mkin "$tmp/dup"; cp "$tmp/dup/report-sbom/slicefs-$v.cdx.json" "$tmp/dup/report-safety/"
  st_run "a doubled name" 1 "$BASH" "$self" "$v" "$tmp/dup" "$tmp/dup-dist" "$tmp/dup-meta"
  st_has "names it" "doubled: slicefs-$v.cdx.json"
  mkin "$tmp/noglibc"; rm "$tmp/noglibc"/pkg-*/min-glibc-*.txt
  st_run "no min-glibc file" 1 "$BASH" "$self" "$v" "$tmp/noglibc" "$tmp/noglibc-dist" "$tmp/noglibc-meta"
  mkin "$tmp/badglibc"; echo "2.x" > "$tmp/badglibc/pkg-linux-x86_64-gnu/min-glibc-linux-x86_64-gnu.txt"
  st_run "a bad min-glibc value" 1 "$BASH" "$self" "$v" "$tmp/badglibc" "$tmp/badglibc-dist" "$tmp/badglibc-meta"
  mkdir -p "$tmp/used"; echo x > "$tmp/used/old"
  st_run "a DIST_DIR that is not empty" 1 "$BASH" "$self" "$v" "$tmp/full" "$tmp/used" "$tmp/used-meta"
  st_run "a bad version" 1 "$BASH" "$self" 1.2.3 "$tmp/full" "$tmp/bad-dist" "$tmp/bad-meta"
  st_done
}

assemble() {
  local v="$1" in="$2" dist="$3" meta="$4" pr="${5:-}" src f d name n=0 bad=0 g want got
  want=$("$BASH" "$HERE/manifest.sh" "$v" ${pr:+--pr} | LC_ALL=C sort) || exit 1
  [ -d "$in" ] || die "no such folder: $in"
  for d in "$dist" "$meta"; do
    if [ -e "$d" ] && [ -n "$(ls -A "$d")" ]; then die "not empty: $d"; fi
    mkdir -p "$d"
  done
  # 1. copy; a name that comes twice stops the run.
  for src in "$in"/pkg-* "$in"/report-sbom "$in"/report-safety; do
    [ -d "$src" ] || continue
    for f in "$src"/*; do
      [ -f "$f" ] || continue
      name=$(basename "$f")
      case "$name" in min-glibc-*.txt) continue ;; esac
      [ ! -e "$dist/$name" ] || die "doubled: $name (also in $(basename "$src"))"
      cp "$f" "$dist/$name"
    done
  done
  # 2. META: the minimum glibc of the gnu legs (the highest), the bench table.
  g=$(cat "$in"/pkg-*/min-glibc-*.txt 2>/dev/null | sort -t. -k1,1n -k2,2n | tail -n 1)
  printf '%s\n' "$g" | grep -Eq '^[0-9]+\.[0-9]+$' || die "no valid min-glibc-*.txt in $in/pkg-*: '$g'"
  for f in "$in"/pkg-*/min-glibc-*.txt; do
    grep -Eqx '[0-9]+\.[0-9]+' "$f" || die "bad value in $(basename "$f"): $(cat "$f")"
  done
  echo "$g" > "$meta/min-glibc.txt"
  [ ! -f "$in/report-bench/bench.md" ] || cp "$in/report-bench/bench.md" "$meta/bench.md"
  # 3. SHA256SUMS over every other file, sorted by name; then check each line.
  (cd "$dist" && for f in $(ls | LC_ALL=C sort); do echo "$(sha256_of "$f")  $f"; done) > "$meta/SHA256SUMS.tmp"
  mv "$meta/SHA256SUMS.tmp" "$dist/SHA256SUMS"
  while read -r sum name; do
    [ "$(sha256_of "$dist/$name")" = "$sum" ] || die "SHA256SUMS does not match: $name"
  done < "$dist/SHA256SUMS"
  # 4. the file list equals the manifest.
  got=$(cd "$dist" && ls | LC_ALL=C sort)
  for name in $want; do
    printf '%s\n' "$got" | grep -Fxq -- "$name" || { echo "missing: $name" >&2; bad=1; }
  done
  for name in $got; do
    [ -f "$dist/$name" ] || { echo "not a file: $name" >&2; bad=1; }
    printf '%s\n' "$want" | grep -Fxq -- "$name" || { echo "extra: $name" >&2; bad=1; }
    n=$((n + 1))
  done
  [ "$bad" = 0 ] || die "the files of $dist differ from manifest.sh $v${pr:+ --pr}"
  echo "ASSEMBLE ok version=$v files=$n min-glibc=$g"
}

case "${1:-}" in
  --self-test) self_test ;;
  v*)
    [ $# = 4 ] || { [ $# = 5 ] && [ "$5" = --pr ]; } || die "usage: assemble.sh VERSION IN_DIR DIST_DIR META_DIR [--pr]"
    assemble "$@" ;;
  *) die "usage: assemble.sh VERSION IN_DIR DIST_DIR META_DIR [--pr] | --self-test" ;;
esac
