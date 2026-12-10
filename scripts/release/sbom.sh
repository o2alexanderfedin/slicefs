#!/bin/bash
# self-test: offline
# The CycloneDX SBOM of the shipped binary (REL-04, #188).
#   sbom.sh make VERSION OUT_DIR   cargo cyclonedx for slicefs-cli with the features of the
#                                  release binaries; writes OUT_DIR/slicefs-VERSION.cdx.json, then check
#   sbom.sh check FILE             valid JSON, bomFormat CycloneDX, a component fuser, the root,
#                                  and the (name, version) set against cargo tree and cargo metadata
#   sbom.sh --self-test
# Env: CARGO_TREE_OUT (a file with the cargo tree output; replaces the cargo tree call),
#      CARGO_METADATA_OUT (a file with the cargo metadata JSON; replaces the cargo metadata call).
#
# The two sets are not equal; each difference has a named class:
#   root   cargo tree starts at the package slicefs-cli. The SBOM has it as
#          metadata.component with the name of its binary, slicefs, and not in
#          components. The check wants that name and the version of slicefs-cli.
#   unified  cargo-cyclonedx 0.5.10 reads the resolve graph of cargo metadata. That
#          graph turns on each feature for the whole workspace (also features that
#          dev-dependencies and other members turn on), so it has more optional
#          crates than the build, which uses feature resolver 2 (what cargo tree shows).
#          Such crates are in Cargo.lock but not in the binary. The check allows an
#          extra crate only when it is in that graph (normal and build edges from
#          slicefs-cli), and the SBOM must have each crate of that graph.
# Every crate of cargo tree must be in the SBOM; there is no class for a missing crate.
set -euo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
. "$HERE/common.sh"

self_test() {
  local tmp; tmp=$(new_tmpdir)
  trap "rm -rf '$tmp'" EXIT
  local self="$HERE/sbom.sh" td="$HERE/testdata/sbom"
  echo "sbom.sh self-test"
  run() { env CARGO_TREE_OUT="$td/tree.txt" CARGO_METADATA_OUT="$td/metadata.json" "$BASH" "$self" "$@"; }
  st_run "the SBOM matches cargo tree and the metadata graph" 0 run check "$td/good.cdx.json"
  st_has "counts the extra crate of class unified" "components=8 built=7 unified-extra=1 fuser=0.19.0"
  jq 'del(.components[] | select(.name == "fuser"))' "$td/good.cdx.json" > "$tmp/nofuser.json"
  grep -v '^fuser ' "$td/tree.txt" > "$tmp/tree-nofuser.txt"
  st_run "no fuser" 1 env CARGO_TREE_OUT="$tmp/tree-nofuser.txt" CARGO_METADATA_OUT="$td/metadata.json" "$BASH" "$self" check "$tmp/nofuser.json"
  st_has "says so" "no fuser"
  jq 'del(.components[] | select(.name == "libc"))' "$td/good.cdx.json" > "$tmp/missing.json"
  st_run "a crate is missing" 1 run check "$tmp/missing.json"
  st_has "names it" "libc 0.2.180"
  jq '.components += [{"type": "library", "name": "extra-crate", "version": "9.9.9"}]' "$td/good.cdx.json" > "$tmp/extra.json"
  st_run "an extra crate" 1 run check "$tmp/extra.json"
  st_has "names it" "extra-crate 9.9.9"
  jq '(.components[] | select(.name == "anyhow") | .version) = "1.0.99"' "$td/good.cdx.json" > "$tmp/version.json"
  st_run "another version of a crate" 1 run check "$tmp/version.json"
  st_has "names the SBOM version" "anyhow 1.0.99"
  jq 'del(.components[] | select(.name == "valuable"))' "$td/good.cdx.json" > "$tmp/nounified.json"
  st_run "a crate of the metadata graph is missing" 1 run check "$tmp/nounified.json"
  st_has "names it" "valuable 0.1.1"
  jq '.components += [{"type": "library", "name": "devonly", "version": "1.0.0"}]' "$td/good.cdx.json" > "$tmp/dev.json"
  st_run "a dev-only crate" 1 run check "$tmp/dev.json"
  st_has "names it" "devonly 1.0.0"
  jq '.components += [{"type": "library", "name": "slicefs-cli", "version": "0.1.0"}]' "$td/good.cdx.json" > "$tmp/rootcomp.json"
  st_run "the root package as a component" 1 run check "$tmp/rootcomp.json"
  jq '.metadata.component.version = "0.2.0"' "$td/good.cdx.json" > "$tmp/rootv.json"
  st_run "another version of the root" 1 run check "$tmp/rootv.json"
  st_has "says so" "the root (metadata.component)"
  jq '(.components[] | select(.name == "fuser") | ."bom-ref") = "path+file:///home/runner/work/slicefs/slicefs/vendor/fuser#0.19.0"' "$td/good.cdx.json" > "$tmp/home.json"
  st_run "a home path in the SBOM" 1 run check "$tmp/home.json"
  st_has "says so" "a home or user path"
  jq '.bomFormat = "SPDX"' "$td/good.cdx.json" > "$tmp/spdx.json"
  st_run "bomFormat SPDX" 1 run check "$tmp/spdx.json"
  st_has "says so" "bomFormat"
  printf '{ "bomFormat": "CycloneDX", \n' > "$tmp/broken.json"
  st_run "not JSON" 1 run check "$tmp/broken.json"
  st_run "a missing file" 1 run check "$tmp/none.json"
  st_run "a bad version for make" 1 run make 1.2.3 "$tmp/out"
  st_run "no arguments" 1 run
  st_done
}

# "name version" of every crate in cargo tree of slicefs-cli: normal and build
# dependencies, all targets, the features of the release binaries.
tree_set() {
  if [ -n "${CARGO_TREE_OUT:-}" ]; then
    cat "$CARGO_TREE_OUT"
  else
    need cargo
    cargo tree --locked --manifest-path "$REPO_ROOT/Cargo.toml" -p slicefs-cli --target all -e normal,build \
      --features "$(release_features)" --prefix none --format '{p}' </dev/null
  fi | awk 'NF >= 2 { v = $2; sub(/^v/, "", v); print $1 " " v }' | LC_ALL=C sort -u
}

# A home or user path at the start of a path (the rule of safety-report.sh).
HOME_PATH_RE='(^|[^[:alnum:]_.}-])/(home|Users|root)/'
esc_ere() { printf '%s' "$1" | sed -e 's/[][\.*^$+?(){}|]/\\&/g'; }

# "name version" of every top-level component of the SBOM (the root is metadata.component).
sbom_set() {
  jq -r '(.components // [])[] | "\(.name) \(.version)"' "$1" | LC_ALL=C sort -u
}

# "name version" of every crate that the resolve graph of cargo metadata reaches from
# slicefs-cli on normal and build edges, without slicefs-cli (class "unified" above).
metadata_set() {
  if [ -n "${CARGO_METADATA_OUT:-}" ]; then
    cat "$CARGO_METADATA_OUT"
  else
    need cargo
    cargo metadata --locked --format-version 1 --features "$(release_features)" \
      --manifest-path "$REPO_ROOT/crates/slicefs-cli/Cargo.toml" </dev/null
  fi | jq -r '
    (.packages | map({key: .id, value: "\(.name) \(.version)"}) | from_entries) as $nv
    | (.resolve.nodes | map({key: .id, value: [.deps[] | select(any(.dep_kinds[]; .kind == null or .kind == "build")) | .pkg]}) | from_entries) as $g
    | (.packages[] | select(.name == "slicefs-cli") | .id) as $root
    | {seen: [$root], todo: [$root]}
    | until(.todo | length == 0;
        .todo[0] as $x | .todo |= .[1:]
        | reduce ($g[$x][]) as $d (.; if (.seen | index($d)) then . else .seen += [$d] | .todo += [$d] end))
    | .seen[1:][] | $nv[.]' | LC_ALL=C sort -u
}

# diff_list TITLE A B: print the lines of A that are not in B, under TITLE; exit 1 when any.
diff_list() {
  local d; d=$(LC_ALL=C comm -23 "$2" "$3")
  [ -z "$d" ] && return 0
  echo "SBOM FAILED: $1:" >&2
  printf '%s\n' "$d" | sed 's/^/  /' >&2
  return 1
}

cmd_check() {
  local f="$1" tmp bad=0 root rname rversion extra
  [ -f "$f" ] || die "no such file: $f"
  need jq
  jq -e . "$f" >/dev/null 2>&1 || die "$f: not valid JSON"
  [ "$(jq -r '.bomFormat // ""' "$f")" = CycloneDX ] || die "$f: bomFormat is '$(jq -r '.bomFormat // ""' "$f")', not CycloneDX"
  jq -e '.components // [] | any(.name == "fuser")' "$f" >/dev/null || die "$f: no fuser component (the vendored FUSE crate must be listed)"
  if grep -qE "$HOME_PATH_RE" "$f"; then
    echo "SBOM FAILED: a home or user path is in the SBOM:" >&2
    grep -oE ".{0,40}$HOME_PATH_RE[^\"]{0,40}" "$f" | head -n 5 | sed 's/^/  /' >&2
    exit 1
  fi
  tmp=$(new_tmpdir)
  trap "rm -rf '$tmp'" EXIT
  tree_set > "$tmp/tree-all"
  [ -s "$tmp/tree-all" ] || die "cargo tree printed no crate"
  # Class "root".
  root=$(LC_ALL=C grep -E '^slicefs-cli ' "$tmp/tree-all" | head -n 1)
  [ -n "$root" ] || die "cargo tree has no slicefs-cli"
  rname=$(jq -r '.metadata.component.name // ""' "$f")
  rversion=$(jq -r '.metadata.component.version // ""' "$f")
  if [ "$rname $rversion" != "slicefs ${root#slicefs-cli }" ]; then
    echo "SBOM FAILED: the root (metadata.component) is '$rname $rversion', want 'slicefs ${root#slicefs-cli }' (the binary of $root)" >&2; bad=1
  fi
  LC_ALL=C grep -v -E '^slicefs-cli ' "$tmp/tree-all" > "$tmp/tree" || true
  sbom_set "$f" > "$tmp/sbom"
  metadata_set > "$tmp/meta"
  [ -s "$tmp/meta" ] || die "cargo metadata gave no crate"
  diff_list "in cargo tree (the build), not in the SBOM" "$tmp/tree" "$tmp/sbom" || bad=1
  # Class "unified": the SBOM must equal the metadata graph.
  diff_list "in the SBOM, not in the cargo metadata graph of slicefs-cli" "$tmp/sbom" "$tmp/meta" || bad=1
  diff_list "in the cargo metadata graph of slicefs-cli, not in the SBOM" "$tmp/meta" "$tmp/sbom" || bad=1
  [ "$bad" = 0 ] || exit 1
  extra=$(LC_ALL=C comm -23 "$tmp/sbom" "$tmp/tree" | wc -l | tr -d ' ')
  echo "SBOM ok file=$(basename "$f") components=$(wc -l < "$tmp/sbom" | tr -d ' ') built=$(wc -l < "$tmp/tree" | tr -d ' ') unified-extra=$extra fuser=$(jq -r '[.components[] | select(.name == "fuser") | .version] | join(",")' "$f")"
}

cmd_make() {
  local version="$1" out="$2" manifest="$REPO_ROOT/crates/slicefs-cli/Cargo.toml" made
  printf '%s\n' "$version" | grep -Eq '^v[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?$' || die "bad version (want vX.Y.Z or vX.Y.Z-pre): '$version'"
  need cargo
  # The tool writes <bin>_bin.cdx.json next to the manifest of each binary of the
  # workspace (also slicefs-store and the benchmarks). Only the one of slicefs is
  # kept; no new file stays in the tree.
  made="$REPO_ROOT/crates/slicefs-cli/slicefs_bin.cdx.json"
  rm -f "$made"
  cdx_files() { find "$REPO_ROOT" -path "$REPO_ROOT/target" -prune -o -name '*.cdx.json' -type f -print | LC_ALL=C sort; }
  local before after
  before=$(cdx_files)
  cargo cyclonedx --manifest-path "$manifest" --format json --spec-version 1.5 --describe binaries \
    --target all --features "$(release_features)" </dev/null
  after=$(cdx_files)
  [ -f "$made" ] || die "cargo cyclonedx wrote no $made"
  mkdir -p "$out"
  # The ids of the path crates (bom-ref) hold the absolute tree path, on a runner
  # /home/runner/work/...; the SBOM is a public file, so the path becomes <repo>.
  sed -E -e "s|path\\+file://$(esc_ere "$REPO_ROOT")/|path+file:///<repo>/|g" "$made" > "$out/slicefs-$version.cdx.json"
  LC_ALL=C comm -13 <(printf '%s\n' "$before") <(printf '%s\n' "$after") | while IFS= read -r f; do
    if [ -n "$f" ]; then rm -f "$f"; fi
  done
  cmd_check "$out/slicefs-$version.cdx.json"
}

case "${1:-}" in
  --self-test) self_test ;;
  check) [ $# -eq 2 ] || die "usage: sbom.sh check FILE"; cmd_check "$2" ;;
  make) [ $# -eq 3 ] || die "usage: sbom.sh make VERSION OUT_DIR"; cmd_make "$2" "$3" ;;
  *) die "usage: sbom.sh make VERSION OUT_DIR | check FILE | --self-test" ;;
esac
