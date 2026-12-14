#!/bin/bash
# self-test: offline
# Check the layout of one release archive (REL-02, #190).
#   check-archive.sh ARCHIVE PLATFORM V    prints "ARCHIVE ok <file> members=<n>"
#   check-archive.sh --self-test
# The archive must be slicefs-V-PLATFORM.tar.gz with exactly one top folder
# slicefs-V-PLATFORM/ that holds exactly: slicefs (a file of mode 0755),
# README.md, LICENSE-MIT, LICENSE-APACHE, slicefs.1, completions/ with
# slicefs.bash, _slicefs and slicefs.fish, and man/ with one or more *.1
# pages. A missing member, an extra member, an extra top-level name, a second
# top folder or a slicefs that is not executable is a failure (one line each).
# It runs on macOS (bash 3.2, BSD tar) and on Linux (GNU tar).
set -euo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
. "$HERE/common.sh"

# make_tree STAGE NAME: the good layout of the fixtures in STAGE/NAME.
make_tree() {
  local top="$1/$2" fx="$HERE/testdata/package"
  mkdir -p "$top/completions" "$top/man"
  cp "$fx/slicefs" "$top/slicefs"
  chmod 755 "$top/slicefs"
  cp "$REPO_ROOT/README.md" "$REPO_ROOT/LICENSE-MIT" "$REPO_ROOT/LICENSE-APACHE" "$top/"
  cp "$fx/assets/slicefs.1" "$top/"
  cp "$fx/assets/completions/"* "$top/completions/"
  cp "$fx/assets/man/"* "$top/man/"
}

# pack STAGE ARCHIVE NAME...: a gzip tar of the names in STAGE.
pack() {
  local stage="$1" arc="$2"
  shift 2
  (cd "$stage" && COPYFILE_DISABLE=1 tar -czf "$arc" "$@")
}

self_test() {
  local tmp; tmp=$(new_tmpdir)
  trap "rm -rf '$tmp'" EXIT
  local self="$HERE/check-archive.sh" n="slicefs-v0.1.0-linux-x86_64-musl" k
  echo "check-archive.sh self-test"
  for k in good no1 extratop twotop mode644 extramember noman emptycomp; do
    mkdir -p "$tmp/$k" "$tmp/arc-$k"
    make_tree "$tmp/$k" "$n"
  done
  ca() { "$BASH" "$self" "$tmp/arc-$1/$n.tar.gz" linux-x86_64-musl v0.1.0; }

  pack "$tmp/good" "$tmp/arc-good/$n.tar.gz" "$n"
  st_run "the good layout" 0 ca good
  st_line "result line" "ARCHIVE ok $n.tar.gz members=10"
  st_run "the good layout, other platform wanted" 1 "$BASH" "$self" "$tmp/arc-good/$n.tar.gz" linux-x86_64-gnu v0.1.0
  st_has "names the file name" "slicefs-v0.1.0-linux-x86_64-gnu.tar.gz"
  st_run "the good layout, other version wanted" 1 "$BASH" "$self" "$tmp/arc-good/$n.tar.gz" linux-x86_64-musl v0.1.1

  rm "$tmp/no1/$n/slicefs.1"
  pack "$tmp/no1" "$tmp/arc-no1/$n.tar.gz" "$n"
  st_run "no slicefs.1" 1 ca no1
  st_line "names the missing member" "missing member: $n/slicefs.1"

  echo notes > "$tmp/extratop/notes.txt"
  pack "$tmp/extratop" "$tmp/arc-extratop/$n.tar.gz" "$n" notes.txt
  st_run "an extra top-level file" 1 ca extratop
  st_line "names the extra file" "extra top-level name: notes.txt"

  mkdir -p "$tmp/twotop/other"
  echo x > "$tmp/twotop/other/x.txt"
  pack "$tmp/twotop" "$tmp/arc-twotop/$n.tar.gz" "$n" other
  st_run "two top folders" 1 ca twotop
  st_line "names the second folder" "second top folder: other"

  chmod 644 "$tmp/mode644/$n/slicefs"
  pack "$tmp/mode644" "$tmp/arc-mode644/$n.tar.gz" "$n"
  st_run "slicefs of mode 0644" 1 ca mode644
  st_has "says not executable" "slicefs is not executable"

  echo x > "$tmp/extramember/$n/extra.txt"
  pack "$tmp/extramember" "$tmp/arc-extramember/$n.tar.gz" "$n"
  st_run "an extra member" 1 ca extramember
  st_line "names the extra member" "extra member: $n/extra.txt"

  rm "$tmp/noman/$n/man/"*
  pack "$tmp/noman" "$tmp/arc-noman/$n.tar.gz" "$n"
  st_run "no man pages" 1 ca noman
  st_line "names man/" "missing member: $n/man/*.1"

  rm "$tmp/emptycomp/$n/completions/_slicefs"
  pack "$tmp/emptycomp" "$tmp/arc-emptycomp/$n.tar.gz" "$n"
  st_run "no zsh completion" 1 ca emptycomp
  st_line "names the completion" "missing member: $n/completions/_slicefs"

  st_run "no such archive" 1 "$BASH" "$self" "$tmp/none/$n.tar.gz" linux-x86_64-musl v0.1.0

  # A listing larger than a pipe buffer, with slicefs first: the check must read
  # all of the output of tar -tv. GNU tar fails ("stdout: write error") when its
  # reader stops early, and the first release run failed so.
  local i files
  mkdir -p "$tmp/long" "$tmp/arc-long"
  make_tree "$tmp/long" "$n"
  i=0
  while [ "$i" -lt 3000 ]; do
    : > "$tmp/long/$n/man/slicefs-page-with-a-long-name-for-the-listing-$i.1"
    i=$((i + 1))
  done
  files=$(cd "$tmp/long" && find "$n" -type f ! -name slicefs | sort)
  (cd "$tmp/long" && COPYFILE_DISABLE=1 tar --no-recursion -czf "$tmp/arc-long/$n.tar.gz" "$n/slicefs" "$n" "$n/completions" "$n/man" $files)
  st_run "a long listing with slicefs first" 0 ca long
  st_line "counts every member" "ARCHIVE ok $n.tar.gz members=3010"
  st_done
}

# The files of the top folder, except the man pages (man/*.1, one or more).
REQUIRED="slicefs README.md LICENSE-MIT LICENSE-APACHE slicefs.1 completions/slicefs.bash completions/_slicefs completions/slicefs.fish"

check_archive() {
  local arc="$1" platform="$2" v="$3" name list e top rest req
  local bad=0 n=0 pages=0 found="|" tops="|" mode
  name="slicefs-$v-$platform"
  [ -f "$arc" ] || die "no such archive: $arc"
  [ "$(basename "$arc")" = "$name.tar.gz" ] || die "the archive is $(basename "$arc"), want $name.tar.gz"
  list=$(tar -tzf "$arc" </dev/null) || die "cannot list $arc"
  problem() { echo "$1" >&2; bad=$((bad + 1)); }
  while IFS= read -r e; do
    e="${e#./}"
    [ -n "$e" ] || continue
    top="${e%%/*}"
    if [ "$top" != "$name" ]; then
      case "$tops" in *"|$top|"*) continue ;; esac
      tops="$tops$top|"
      if [ "$e" = "$top" ]; then problem "extra top-level name: $top"; else problem "second top folder: $top"; fi
      continue
    fi
    rest="${e#"$name"}"
    rest="${rest#/}"
    case "$rest" in
      ''|completions/|man/) continue ;;
      */) problem "extra member: $name/$rest"; continue ;;
    esac
    n=$((n + 1))
    case " $REQUIRED " in
      *" $rest "*) found="$found$rest|" ;;
      *)
        case "$rest" in
          man/*/*) problem "extra member: $name/$rest" ;;
          man/*.1) pages=$((pages + 1)) ;;
          *) problem "extra member: $name/$rest" ;;
        esac
        ;;
    esac
  done <<EOF2
$list
EOF2
  for req in $REQUIRED; do
    case "$found" in *"|$req|"*) ;; *) problem "missing member: $name/$req" ;; esac
  done
  [ "$pages" -ge 1 ] || problem "missing member: $name/man/*.1"
  case "$found" in
    *"|slicefs|"*)
      # awk reads to the end: GNU tar fails when its reader stops early.
      mode=$(tar -tvzf "$arc" </dev/null | awk -v a="$name/slicefs" -v b="./$name/slicefs" '!m && ($NF == a || $NF == b) {m = $1} END {print m}')
      [ "$mode" = "-rwxr-xr-x" ] || problem "slicefs is not executable (mode $mode, want -rwxr-xr-x)"
      ;;
  esac
  [ "$bad" = 0 ] || die "$bad problem(s) in $(basename "$arc")"
  echo "ARCHIVE ok $(basename "$arc") members=$n"
}

case "${1:-}" in
  --self-test) self_test ;;
  *) [ $# = 3 ] || die "usage: check-archive.sh ARCHIVE PLATFORM V | --self-test"; check_archive "$@" ;;
esac
