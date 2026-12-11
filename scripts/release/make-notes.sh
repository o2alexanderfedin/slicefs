#!/bin/bash
# self-test: offline
# Write the release notes (REL-05 #185, #195) to META_DIR/RELEASE-NOTES.md.
#   make-notes.sh VERSION SHA MODE DIST_DIR META_DIR
#     MODE      pr, dry-run or release (the output "mode" of the job plan)
#     DIST_DIR  the files of assemble.sh (SAFETY-REPORT.md in full runs)
#     META_DIR  min-glibc.txt and (full runs) bench.md of assemble.sh
#   make-notes.sh --self-test
# Sources (never typed in this script): the body is docs/releases/VERSION.md
# (required in release mode; other modes use a fixed line); the store format
# is the one FORMAT_NUMBER line of crates/slicefs/src/header.rs; the macOS
# needs are checked against the platform table of README.md; the minimum
# glibc comes from the build; the features from features.txt; the Rust
# version from the pin in safety.yml.
# It fails when a source is missing or unclear, when a required heading is
# missing, or when the notes are longer than 120,000 bytes (the API limit of
# a release body is about 125,000 characters).
# Env: NOTES_ROOT (the tree to read; default the repo; the self-test sets it).
# Last line: "NOTES ok file=<path> bytes=<n> format=<N>".
set -euo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
. "$HERE/common.sh"

self_test() {
  local tmp; tmp=$(new_tmpdir)
  trap "rm -rf '$tmp'" EXIT
  local self="$HERE/make-notes.sh" v=v1.2.3 sha=1234567890abcdef1234567890abcdef12345678
  # mkroot DIR: a fixture tree with the sources of the notes.
  mkroot() {
    local d="$1"
    mkdir -p "$d/crates/slicefs/src" "$d/scripts/release" "$d/.github/workflows"
    printf '/// The format.\npub const FORMAT_NUMBER: u32 = 10;\n' > "$d/crates/slicefs/src/header.rs"
    printf '| Platform | FUSE | Notes |\n|---|---|---|\n| macOS 26 or later | [FUSE-T](https://www.fuse-t.org/) 1.2 or later, FSKit backend only | x |\n' > "$d/README.md"
    printf '# features\ns3\n' > "$d/scripts/release/features.txt"
    printf 'env:\n  RUST_STABLE: "1.100.0"\n' > "$d/.github/workflows/safety.yml"
  }
  mkdist() { # DIR: DIST with the safety report
    mkdir -p "$1"
    printf '# Safety report v1.2.3\n\n## Results\n\n| Tool | Result |\n|---|---|\n| miri | pass |\n' > "$1/SAFETY-REPORT.md"
  }
  mkmeta() { # DIR: META with min-glibc and the bench table
    mkdir -p "$1"
    echo 2.34 > "$1/min-glibc.txt"
    printf 'Runner: Linux X64, 4 CPUs (indicative: shared runner)\n\n| write MiB/s | read MiB/s |\n|---|---|\n| 20.1 | 400.2 |\n' > "$1/bench.md"
  }
  mn() { # ROOT MODE DIST META [SHA]
    env NOTES_ROOT="$1" "$BASH" "$self" "$v" "${5:-$sha}" "$2" "$3" "$4"
  }
  notes() { cat "$1/RELEASE-NOTES.md"; }
  echo "make-notes.sh self-test"
  mkroot "$tmp/root"; mkdist "$tmp/dist"; mkmeta "$tmp/meta"
  st_run "a dry run" 0 mn "$tmp/root" dry-run "$tmp/dist" "$tmp/meta"
  st_has "last line" "NOTES ok file=$tmp/meta/RELEASE-NOTES.md"
  st_run "read the notes" 0 notes "$tmp/meta"
  st_has "the store format" "store format 10"
  st_has "the dry-run body" "Dry run of 1234567: the release text is written before the real release."
  st_has "the minimum glibc" "glibc 2.34 or later"
  st_has "the glibc archive" "slicefs-v1.2.3-linux-x86_64-gnu.tar.gz"
  st_has "the musl speed" "0.16"
  st_has "the macOS needs" "macOS 26 or later"
  st_has "the FUSE-T version" "FUSE-T 1.2 or later"
  st_has "the Linux needs" "fusermount3"
  st_has "the features" "s3"
  st_has "the Rust version" "1.100.0"
  st_has "the sums check" "sha256sum -c SHA256SUMS"
  st_has "the attestation check" "gh attestation verify slicefs-v1.2.3-linux-x86_64-gnu.tar.gz -R"
  st_has "the safety report" "| miri | pass |"
  st_has "the bench table" "| 20.1 | 400.2 |"
  st_has "the runner" "indicative: shared runner"
  st_line "heading store format" "## Store format"
  st_line "heading runtime needs" "## Runtime needs"
  st_line "heading build" "## Build"
  st_line "heading verify" "## Verify"
  st_line "heading safety" "## Safety gates"
  st_line "heading benchmarks" "## Benchmarks"
  ST_COUNT=$((ST_COUNT + 1))
  if printf '%s\n' "$ST_OUT" | grep -q '^#\{1,2\} Safety report'; then st_fail "the safety title is no top heading"; else echo "  ok: the safety title is no top heading"; fi
  ST_COUNT=$((ST_COUNT + 1))
  if [ "$(printf '%s\n' "$ST_OUT" | grep -n 'linux-x86_64-gnu' | head -n 1 | cut -d: -f1)" -lt "$(printf '%s\n' "$ST_OUT" | grep -n 'linux-x86_64-musl' | head -n 1 | cut -d: -f1)" ]; then
    echo "  ok: the glibc build comes first"; else st_fail "the glibc build comes first"; fi

  mkroot "$tmp/r0"; printf '// none\n' > "$tmp/r0/crates/slicefs/src/header.rs"
  st_run "no FORMAT_NUMBER line" 1 mn "$tmp/r0" dry-run "$tmp/dist" "$tmp/meta"
  mkroot "$tmp/r2"; printf 'pub const FORMAT_NUMBER: u32 = 10;\npub const FORMAT_NUMBER: u32 = 11;\n' > "$tmp/r2/crates/slicefs/src/header.rs"
  st_run "two FORMAT_NUMBER lines" 1 mn "$tmp/r2" dry-run "$tmp/dist" "$tmp/meta"
  st_run "release mode with no docs/releases/v1.2.3.md" 1 mn "$tmp/root" release "$tmp/dist" "$tmp/meta"
  st_has "names the file" "docs/releases/v1.2.3.md"
  mkroot "$tmp/rel"; mkdir -p "$tmp/rel/docs/releases"; echo "The text of the release." > "$tmp/rel/docs/releases/v1.2.3.md"
  st_run "release mode with the text" 0 mn "$tmp/rel" release "$tmp/dist" "$tmp/meta"
  st_run "read the notes" 0 notes "$tmp/meta"
  st_has "the body" "The text of the release."
  st_hasnt "no dry-run line" "Dry run of"
  mkdir -p "$tmp/dist-pr" "$tmp/meta-pr"; echo 2.34 > "$tmp/meta-pr/min-glibc.txt"
  st_run "a dry run with no SAFETY-REPORT.md" 1 mn "$tmp/root" dry-run "$tmp/dist-pr" "$tmp/meta"
  st_run "a dry run with no bench.md" 1 mn "$tmp/root" dry-run "$tmp/dist" "$tmp/meta-pr"
  st_run "pr mode with neither" 0 mn "$tmp/root" pr "$tmp/dist-pr" "$tmp/meta-pr"
  st_run "read the notes" 0 notes "$tmp/meta-pr"
  st_has "the safety line" "A pull request check runs no safety gate."
  st_has "the bench line" "A pull request check runs no benchmark."
  mkroot "$tmp/big"; mkdir -p "$tmp/big/docs/releases"
  awk 'BEGIN { for (i = 0; i < 1300; i++) printf "%099d\n", i }' > "$tmp/big/docs/releases/v1.2.3.md"
  st_run "notes above 120,000 bytes" 1 mn "$tmp/big" release "$tmp/dist" "$tmp/meta"
  st_has "says the size" "120000"
  mkroot "$tmp/rm"; printf '| macOS 26 or later | [FUSE-T](https://www.fuse-t.org/) 1.3 or later, FSKit backend only | x |\n' > "$tmp/rm/README.md"
  st_run "README no longer names FUSE-T 1.2" 1 mn "$tmp/rm" dry-run "$tmp/dist" "$tmp/meta"
  mkroot "$tmp/rm26"; printf '| macOS 27 or later | [FUSE-T](https://www.fuse-t.org/) 1.2 or later, FSKit backend only | x |\n' > "$tmp/rm26/README.md"
  st_run "README no longer names macOS 26" 1 mn "$tmp/rm26" dry-run "$tmp/dist" "$tmp/meta"
  mkdir -p "$tmp/meta-nog"; cp "$tmp/meta/bench.md" "$tmp/meta-nog/"
  st_run "no min-glibc.txt" 1 mn "$tmp/root" dry-run "$tmp/dist" "$tmp/meta-nog"
  st_run "a bad mode" 1 mn "$tmp/root" both "$tmp/dist" "$tmp/meta"
  st_run "a short SHA" 1 mn "$tmp/root" dry-run "$tmp/dist" "$tmp/meta" 1234567
  st_done
}

notes() {
  die "not done"
}

case "${1:-}" in
  --self-test) self_test ;;
  v*) [ $# = 5 ] || die "usage: make-notes.sh VERSION SHA MODE DIST_DIR META_DIR"; notes "$@" ;;
  *) die "usage: make-notes.sh VERSION SHA MODE DIST_DIR META_DIR | --self-test" ;;
esac
