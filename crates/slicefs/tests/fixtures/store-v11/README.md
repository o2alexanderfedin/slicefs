# The format-11 fixture store of v2.6.0

This directory holds one SliceFS store of format 11. The official release
binary of `v2.6.0` made this store one time. Store format 11 is frozen. Each
later release must read this store, and CI (continuous integration) checks
this on each PR.
See [Stability](../../../../../docs/design/store-format.md#stability).

## What the store holds

The store has three refs (a ref is a branch or a tag):

- the branch `fixture`: the first `seed` made it;
- the tag `v1`: the second `seed` made it, with `--dedup-from fixture`;
- the tag `fixture-clone`: `root clone` made it from the branch `fixture`.
  It has the same commit as `fixture`.

The trees of the refs hold a small file, a file of more than one chunk, two
files with the same data (dedup), an empty file, a symlink, a subdirectory
and a file name that is not UTF-8. The tree of `v1` has a changed
`small.txt` and one more file, `data/added.txt`. The hash of the store is
`blake3-256`.

The store files are in `pack/`, `snap/`, `name/` and `branch/`. The dirs
`gc/`, `lease/` and `moved/` were empty, thus they are not in git.

## The rule

- Each later release reads this store, or converts it with a documented
  command.
- Each change of the store format after 11 comes with a read path or a
  conversion, and with a test against this fixture.
- Never make this fixture again, and never edit a file in it. The node IDs
  and the commit times are random, thus a new run makes different bytes.
  The committed bytes are the evidence.
- When a check of this fixture fails, the cause is in the reader. Fix the
  reader (a read path or a conversion). Do not change the fixture.

There is no promise that a later release writes format 11. A later release
can write a later format.

## The text files

These files are not store files.

- [MANIFEST](MANIFEST) is the check contract. Its first lines give
  `format 11`, `hash blake3-256` and `made-by v2.6.0` with the SHA-256 of
  the release asset. Then one `ref` line for each ref gives the name, the
  kind and the commit hash. Then, for each ref, an `entries` block has one
  line per file: `path  sha256  size  mode`.
- [SHA256SUMS](SHA256SUMS) has the SHA-256 of each store file. A check
  compares it with the bytes in this directory. If a person changes a store
  file by mistake, this check fails.
- [MAKE.md](MAKE.md) is the record of the one run that made the store: the
  release asset, its checks, the exact commands, and the report of
  `v2.6.0` about the result.
- This `README.md` tells what the fixture is and gives the rule.

## Where the checks are

- `crates/slicefs/tests/store_v11_fixture.rs`: an in-process read of the
  fixture. It runs in `cargo test --workspace` on each PR, on Linux and on
  macOS.
- `scripts/docker-linux-test/fixture-v11.sh`: a read-only Linux FUSE mount of
  each ref of the fixture. It runs in `run.sh all` on each PR.

A check copies the store to a temp dir first, and opens only the copy. An
open writes lock files and lease records, thus a check never opens the
committed tree.
