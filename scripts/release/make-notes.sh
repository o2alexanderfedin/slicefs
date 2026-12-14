#!/bin/bash
# self-test: offline
# Write the release notes (REL-05 #185, #195) to META_DIR/RELEASE-NOTES.md.
#   make-notes.sh VERSION SHA MODE DIST_DIR META_DIR
#     MODE      pr, dry-run or release (the output "mode" of the job plan)
#     DIST_DIR  the files of assemble.sh (SAFETY-REPORT.md in full runs)
#     META_DIR  min-glibc.txt and (full runs) bench.md of assemble.sh
#   make-notes.sh --self-test
# Sources (never typed in this script): the section "## What is new" is the
# text of docs/releases/whats-new.md (required in every mode; no version
# number in it; only headings of level 3 or more, so that it cannot hide a
# missing generated heading; rewrite it for each release); the store format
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
    mkdir -p "$d/docs/releases"
    printf '### Fixes\n\nThe text of the release.\n' > "$d/docs/releases/whats-new.md"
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
    env GITHUB_REPOSITORY=o2alexanderfedin/slicefs NOTES_ROOT="$1" "$BASH" "$self" "$v" "${5:-$sha}" "$2" "$3" "$4"
  }
  notes() { cat "$1/RELEASE-NOTES.md"; }
  # install_ok MODE: the Install section of the notes in ST_OUT (D-03, D-05, D-09, D-10).
  install_ok() {
    local m="$1" e a
    st_line "$m: heading install" "## Install"
    ST_COUNT=$((ST_COUNT + 1))
    local ln_new ln_inst ln_fmt
    ln_new=$(printf '%s\n' "$ST_OUT" | grep -n -x '## What is new' | cut -d: -f1 || true)
    ln_inst=$(printf '%s\n' "$ST_OUT" | grep -n -x '## Install' | cut -d: -f1 || true)
    ln_fmt=$(printf '%s\n' "$ST_OUT" | grep -n -x '## Store format' | cut -d: -f1 || true)
    if [ -n "$ln_new" ] && [ -n "$ln_inst" ] && [ -n "$ln_fmt" ] && [ "$ln_new" -lt "$ln_inst" ] && [ "$ln_inst" -lt "$ln_fmt" ]; then
      echo "  ok: $m: install comes after what is new and before the store format"
    else st_fail "$m: install comes after what is new and before the store format"; fi
    st_has "$m: the quarantine command" "xattr -d com.apple.quarantine"
    st_has "$m: the tap by full URL" "brew tap o2alexanderfedin/slicefs https://github.com/o2alexanderfedin/slicefs"
    st_has "$m: the fully qualified install" "brew install o2alexanderfedin/slicefs/slicefs"
    st_has "$m: the FUSE-T cask" "brew install --cask macos-fuse-t/cask/fuse-t"
    for e in deb rpm; do for a in x86_64 aarch64; do
      st_has "$m: the package $a $e" "slicefs-v1.2.3-linux-$a.$e"
    done; done
    st_has "$m: apt" "sudo apt install ./slicefs-v1.2.3-linux-x86_64.deb"
    st_has "$m: dnf" "sudo dnf install ./slicefs-v1.2.3-linux-x86_64.rpm"
    st_has "$m: the image" "ghcr.io/o2alexanderfedin/slicefs:v1.2.3"
    st_has "$m: the mount flags" "--device /dev/fuse --cap-add SYS_ADMIN"
    st_has "$m: the install guide" "https://github.com/o2alexanderfedin/slicefs/blob/main/docs/user/install.md"
    st_hasnt "$m: no image digest" "sha256:"
  }
  echo "make-notes.sh self-test"
  mkroot "$tmp/root"; mkdist "$tmp/dist"; mkmeta "$tmp/meta"
  st_run "a dry run" 0 mn "$tmp/root" dry-run "$tmp/dist" "$tmp/meta"
  st_has "last line" "NOTES ok file=$tmp/meta/RELEASE-NOTES.md"
  st_run "read the notes" 0 notes "$tmp/meta"
  st_has "the store format" "store format 10"
  st_has "the release text" "The text of the release."
  st_has "the release text heading" "### Fixes"
  st_hasnt "no dry-run line" "Dry run of"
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
  st_line "heading what is new" "## What is new"
  install_ok dry-run
  st_line "heading store format" "## Store format"
  st_line "heading runtime needs" "## Runtime needs"
  st_line "heading build" "## Build"
  st_line "heading verify" "## Verify"
  st_line "heading safety" "## Safety gates"
  st_line "heading benchmarks" "## Benchmarks"
  ST_COUNT=$((ST_COUNT + 1))
  if printf '%s\n' "$ST_OUT" | grep -q '^#\{1,2\} Safety report'; then st_fail "the safety title is no top heading"; else echo "  ok: the safety title is no top heading"; fi
  ST_COUNT=$((ST_COUNT + 1))
  if [ "$(printf '%s\n' "$ST_OUT" | grep -n -x '## What is new' | cut -d: -f1)" -lt "$(printf '%s\n' "$ST_OUT" | grep -n -x '## Store format' | cut -d: -f1)" ]; then
    echo "  ok: what is new comes before the store format"; else st_fail "what is new comes before the store format"; fi
  ST_COUNT=$((ST_COUNT + 1))
  if [ "$(printf '%s\n' "$ST_OUT" | grep -n 'linux-x86_64-gnu' | head -n 1 | cut -d: -f1)" -lt "$(printf '%s\n' "$ST_OUT" | grep -n 'linux-x86_64-musl' | head -n 1 | cut -d: -f1)" ]; then
    echo "  ok: the glibc build comes first"; else st_fail "the glibc build comes first"; fi

  mkroot "$tmp/r0"; printf '// none\n' > "$tmp/r0/crates/slicefs/src/header.rs"
  st_run "no FORMAT_NUMBER line" 1 mn "$tmp/r0" dry-run "$tmp/dist" "$tmp/meta"
  mkroot "$tmp/r2"; printf 'pub const FORMAT_NUMBER: u32 = 10;\npub const FORMAT_NUMBER: u32 = 11;\n' > "$tmp/r2/crates/slicefs/src/header.rs"
  st_run "two FORMAT_NUMBER lines" 1 mn "$tmp/r2" dry-run "$tmp/dist" "$tmp/meta"
  mkroot "$tmp/nobody"; rm "$tmp/nobody/docs/releases/whats-new.md"
  st_run "release mode with no docs/releases/whats-new.md" 1 mn "$tmp/nobody" release "$tmp/dist" "$tmp/meta"
  st_has "names the file" "docs/releases/whats-new.md"
  st_run "dry-run mode with no docs/releases/whats-new.md" 1 mn "$tmp/nobody" dry-run "$tmp/dist" "$tmp/meta"
  st_run "pr mode with no docs/releases/whats-new.md" 1 mn "$tmp/nobody" pr "$tmp/dist" "$tmp/meta"
  mkroot "$tmp/empty"; : > "$tmp/empty/docs/releases/whats-new.md"
  st_run "an empty docs/releases/whats-new.md" 1 mn "$tmp/empty" dry-run "$tmp/dist" "$tmp/meta"
  mkroot "$tmp/h2"; printf '### Fixes\n\n## Store format\n\nx\n' > "$tmp/h2/docs/releases/whats-new.md"
  st_run "a level 2 heading in the release text" 1 mn "$tmp/h2" dry-run "$tmp/dist" "$tmp/meta"
  st_has "names the heading" "## Store format"
  mkroot "$tmp/h1"; printf '# SliceFS\n\nx\n' > "$tmp/h1/docs/releases/whats-new.md"
  st_run "a level 1 heading in the release text" 1 mn "$tmp/h1" dry-run "$tmp/dist" "$tmp/meta"
  st_run "release mode with the text" 0 mn "$tmp/root" release "$tmp/dist" "$tmp/meta"
  st_run "read the notes" 0 notes "$tmp/meta"
  st_has "the body" "The text of the release."
  st_hasnt "no dry-run line" "Dry run of"
  install_ok release
  mkdir -p "$tmp/dist-pr" "$tmp/meta-pr"; echo 2.34 > "$tmp/meta-pr/min-glibc.txt"
  st_run "a dry run with no SAFETY-REPORT.md" 1 mn "$tmp/root" dry-run "$tmp/dist-pr" "$tmp/meta"
  st_run "a dry run with no bench.md" 1 mn "$tmp/root" dry-run "$tmp/dist" "$tmp/meta-pr"
  st_run "pr mode with neither" 0 mn "$tmp/root" pr "$tmp/dist-pr" "$tmp/meta-pr"
  st_run "read the notes" 0 notes "$tmp/meta-pr"
  st_has "the safety line" "A pull request check runs no safety gate."
  st_has "the bench line" "A pull request check runs no benchmark."
  install_ok pr
  mkroot "$tmp/big"
  awk 'BEGIN { for (i = 0; i < 1300; i++) printf "%099d\n", i }' > "$tmp/big/docs/releases/whats-new.md"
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
  # The checked-in release text of this tree.
  mkdir -p "$tmp/meta-real"; echo 2.34 > "$tmp/meta-real/min-glibc.txt"
  st_run "the release text of the repo" 0 env NOTES_ROOT="$REPO_ROOT" "$BASH" "$self" "$v" "$sha" pr "$tmp/dist-pr" "$tmp/meta-real"
  st_run "read the notes of the repo" 0 notes "$tmp/meta-real"
  st_line "the repo: heading what is new" "## What is new"
  st_done
}

# The musl speed (owner decision 2026-12-10: glibc is the Linux build to use).
# Source: the allocator spike of plan 50-06 (x86_64, local Docker, 3 rounds,
# median of each phase): with 2 workers, read 0.16 of glibc, random check
# 0.50, metadata 0.51, writes about the same. Change it only with a new
# measurement.
MUSL_SPEED="It is slower than the glibc build. With 2 workers, the musl build reads at about 0.16 of the glibc speed, and random checks and metadata operations run at about half of the glibc speed. Writes run at about the same speed. (Measured on x86_64 in Docker on one host, 3 rounds.)"

# The section "## Install" (D-03 Homebrew, D-05 unsigned macOS binary, D-09
# image, D-10 packages). User text: short sentences, one instruction each. It
# names the image by its tag only, never by a digest.
install_section() {
  local v="$1" repo="$2" p="slicefs-$1" f='```' b='`'
  local owner="${repo%%/*}"
  cat <<INSTALL
## Install

### macOS and Homebrew

Install FUSE-T first:

$f
brew install --cask macos-fuse-t/cask/fuse-t
$f

Then add the SliceFS tap and install SliceFS:

$f
brew tap $owner/slicefs https://github.com/$repo
brew install $owner/slicefs/slicefs
$f

We add the Homebrew formula of this release to the default branch of the repository right after we publish the release.

### Debian and Ubuntu

$f
sudo apt install ./$p-linux-x86_64.deb
$f

On an ARM 64-bit host, use $b$p-linux-aarch64.deb$b. The package also installs ${b}fuse3$b.

### Fedora and RHEL

$f
sudo dnf install ./$p-linux-x86_64.rpm
$f

On an ARM 64-bit host, use $b$p-linux-aarch64.rpm$b. The package also installs ${b}fuse3$b.

### Docker

$f
docker run --rm ghcr.io/$repo:$v --version
$f

A mount in a container needs the FUSE device and the SYS_ADMIN capability: add $b--device /dev/fuse --cap-add SYS_ADMIN$b to ${b}docker run$b. On a host with AppArmor (for example Ubuntu), also add $b--security-opt apparmor=unconfined$b.

### macOS archive

The macOS binary is not signed. When you download the archive with a web browser, macOS marks the binary as quarantined and does not start it. After you extract the archive, remove the quarantine attribute:

$f
cd $p-macos-universal
xattr -d com.apple.quarantine slicefs
$f

The Homebrew install does not need this step.

### More

The install guide: https://github.com/$repo/blob/main/docs/user/install.md
INSTALL
}

notes() {
  local v="$1" sha="$2" mode="$3" dist="$4" meta="$5" root="${NOTES_ROOT:-$REPO_ROOT}"
  local out="$meta/RELEASE-NOTES.md" fmt n glibc features rust body repo h bytes p
  printf '%s\n' "$v" | grep -Eq '^v[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?$' || die "bad version: '$v'"
  printf '%s\n' "$sha" | grep -Eq '^[0-9a-f]{40}$' || die "SHA must be 40 hex digits: '$sha'"
  case "$mode" in pr|dry-run|release) ;; *) die "MODE must be pr, dry-run or release, not '$mode'" ;; esac
  [ -d "$dist" ] || die "no such folder: $dist"
  [ -d "$meta" ] || die "no such folder: $meta"
  # The store format: exactly one line.
  n=$(grep -Ec '^pub const FORMAT_NUMBER: u32 = [0-9]+;$' "$root/crates/slicefs/src/header.rs" || true)
  [ "$n" = 1 ] || die "want exactly one 'pub const FORMAT_NUMBER: u32 = N;' line in crates/slicefs/src/header.rs, found $n"
  fmt=$(sed -n -E 's/^pub const FORMAT_NUMBER: u32 = ([0-9]+);$/\1/p' "$root/crates/slicefs/src/header.rs")
  # The macOS needs of the notes must be those of the README platform table.
  grep -Eq '^\| macOS 26 or later \|.*FUSE-T.* 1\.2 or later, FSKit backend only' "$root/README.md" \
    || die "README.md no longer says macOS 26 or later with FUSE-T 1.2 or later (FSKit): change the runtime needs of make-notes.sh too"
  glibc=$(cat "$meta/min-glibc.txt" 2>/dev/null || true)
  printf '%s\n' "$glibc" | grep -Eqx '[0-9]+\.[0-9]+' || die "no valid $meta/min-glibc.txt (assemble.sh writes it): '$glibc'"
  features=$(grep -v -e '^#' -e '^[[:space:]]*$' "$root/scripts/release/features.txt" | head -n 1)
  [ -n "$features" ] || die "no feature line in scripts/release/features.txt"
  rust=$(sed -n -E 's/^  RUST_STABLE: *"?([^" ]+)"? *$/\1/p' "$root/.github/workflows/safety.yml" | head -n 1)
  [ -n "$rust" ] || die "no RUST_STABLE pin in .github/workflows/safety.yml"
  [ -f "$root/docs/releases/whats-new.md" ] || die "the notes need the release text docs/releases/whats-new.md"
  body=$(cat "$root/docs/releases/whats-new.md")
  [ -n "$(printf '%s' "$body" | tr -d '[:space:]')" ] || die "docs/releases/whats-new.md is empty"
  # The whole input is read (no early exit), so the printf gets no SIGPIPE.
  h=$(printf '%s\n' "$body" | awk '/^(```|~~~)/ { f = !f } !f && !h && /^##?[ \t]/ { h = $0 } END { print h }')
  [ -z "$h" ] || die "docs/releases/whats-new.md has the heading '$h': use headings of level 3 or more only"
  if [ "$mode" != pr ]; then
    [ -f "$dist/SAFETY-REPORT.md" ] || die "$mode mode needs SAFETY-REPORT.md in $dist"
    [ -f "$meta/bench.md" ] || die "$mode mode needs bench.md in $meta"
  fi
  repo="${GITHUB_REPOSITORY:-o2alexanderfedin/slicefs}"
  p="slicefs-$v"
  {
    echo "# SliceFS $v"
    echo
    echo "## What is new"
    echo
    printf '%s\n' "$body"
    echo
    install_section "$v" "$repo"
    echo
    echo "## Store format"
    echo
    echo "This release reads and writes store format $fmt only."
    echo
    echo "## Runtime needs"
    echo
    echo "Linux: use the glibc build, \`$p-linux-x86_64-gnu.tar.gz\` or \`$p-linux-aarch64-gnu.tar.gz\`. It needs glibc $glibc or later."
    echo
    echo "Use the musl build, \`$p-linux-x86_64-musl.tar.gz\` or \`$p-linux-aarch64-musl.tar.gz\`, only on Alpine or on a host with an older glibc. The musl binary is static. $MUSL_SPEED"
    echo
    echo "Each Linux build needs \`fuse3\` (\`fusermount3\`) and \`/dev/fuse\`."
    echo
    echo "macOS: \`$p-macos-universal.tar.gz\` needs macOS 26 or later and FUSE-T 1.2 or later with its FSKit backend. The binary is not signed."
    echo
    echo "## Build"
    echo
    echo "- Commit: \`$sha\`"
    echo "- Targets: \`x86_64-unknown-linux-gnu\`, \`aarch64-unknown-linux-gnu\`, \`x86_64-unknown-linux-musl\`, \`aarch64-unknown-linux-musl\`, macOS universal (\`aarch64-apple-darwin\` and \`x86_64-apple-darwin\`)"
    echo "- Cargo features: \`$features\`"
    echo "- Rust: $rust"
    echo
    echo "## Verify"
    echo
    echo "Check the files against \`SHA256SUMS\` (on macOS: \`shasum -a 256 -c SHA256SUMS\`):"
    echo
    echo '```'
    echo "sha256sum -c SHA256SUMS"
    echo '```'
    echo
    echo "Check the build provenance of an archive:"
    echo
    echo '```'
    echo "gh attestation verify $p-linux-x86_64-gnu.tar.gz -R $repo"
    echo '```'
    echo
    echo "## Safety gates"
    echo
    if [ -f "$dist/SAFETY-REPORT.md" ]; then
      # One level down for each heading outside a code block.
      awk '/^(```|~~~)/ { f = !f } !f && /^#/ { $0 = "##" $0 } { print }' "$dist/SAFETY-REPORT.md"
    else
      echo "A pull request check runs no safety gate."
    fi
    echo
    echo "## Benchmarks"
    echo
    if [ -f "$meta/bench.md" ]; then
      cat "$meta/bench.md"
    else
      echo "A pull request check runs no benchmark."
    fi
  } > "$out"
  local IFS='|'
  for h in $NOTES_HEADINGS; do
    grep -Fxq -- "$h" "$out" || die "the notes have no heading '$h'"
  done
  unset IFS
  bytes=$(LC_ALL=C wc -c < "$out" | tr -d ' ')
  [ "$bytes" -le 120000 ] || die "the notes have $bytes bytes, more than 120000 (the release body limit)"
  echo "NOTES ok file=$out bytes=$bytes format=$fmt"
}

NOTES_HEADINGS="## What is new|## Install|## Store format|## Runtime needs|## Build|## Verify|## Safety gates|## Benchmarks"

case "${1:-}" in
  --self-test) self_test ;;
  v*) [ $# = 5 ] || die "usage: make-notes.sh VERSION SHA MODE DIST_DIR META_DIR"; notes "$@" ;;
  *) die "usage: make-notes.sh VERSION SHA MODE DIST_DIR META_DIR | --self-test" ;;
esac
