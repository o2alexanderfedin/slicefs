---
phase: 43-cleanup-docs-and-close-out
plan: 03
subsystem: scripts
status: complete
tags: [qual-04, inventory, ci, gate]
requires: [43-02]
provides:
  - "scripts/storage-inventory.sh classes each prod storage hit (local-backend, host-local, not-storage, store-path) with a reason"
  - "--gate exits 1 while a prod hit is store-path or unclassified"
  - "--self-test proves the exit codes on fixture trees"
  - "The Linux job of CI runs --self-test and the default mode"
affects: [43-04, 43-05]
tech-stack:
  added: []
  patterns:
    - "A rule table (file ERE, fn ERE, text ERE, class, reason); the first match wins"
key-files:
  created:
    - .planning/phases/43-cleanup-docs-and-close-out/43-03-SUMMARY.md
  modified:
    - scripts/storage-inventory.sh
    - .github/workflows/ci.yml
decisions:
  - "The internal switch of the self-test is the argument --fixture (it turns off the MemShared and D8 checks, which do not apply to a fixture tree)"
  - "take_fail_read_once_after stays a switch (it takes the armed state), as in the old MemIo list"
requirements: [QUAL-04]
metrics:
  duration: "about 1 h"
  completed: 2026-12-08
actuals:
  tokens: 8200
  tasks: 2
  commits: 4
plan_head_before: 0750b8ac8589503261a2be283559e9dc22ce1e75
plan_head_after: bf682384
---

# Phase 43 Plan 03: Storage inventory for the current tree Summary

`scripts/storage-inventory.sh` is the checker of QUAL-04 again. It gives each prod storage hit one class with a reason. The default mode exits 0 at the base. `--gate` exits 1 because of the 23 store-path hits that plans 43-04 and 43-05 remove. CI runs the self-test and the default mode on each PR.

The `commits` count and `plan_head_after` are measured at the last code commit (`bf682384`). The count has the first SUMMARY commit (`2b4f528a`), but not the update of this SUMMARY.

## What changed

- `PATTERN`: the positional I/O names count only as method calls (`.read_at(` and the other three). `statfs` and `statvfs` count only as `libc::` calls or types. `OpenOptions` counts only as `OpenOptions::new`; a `std::fs` import matches `std::fs` or `fs::`. `try_lock` and `TryLockError` stay hits, and rules class the `std::sync` ones as not-storage.
- The awk keeps a stack of the enclosing fns. A fn ends when the brace depth comes back to the depth of its fn line, or at `;` when it has no body. A line after a fn gets `-` (or the name of the outer fn).
- `role_of` is replaced by the table `RULES` (45 rules). Each rule has a file ERE, a fn ERE, a text ERE, a class and a reason. No rule matches all hits of a file that has store-path hits. Thus a new call in such a file comes out unclassified.
- The switch and observer lists come from `impl MemShared` in `crates/storage/src/mem_shared.rs`: 17 switches and 7 observers (`new`, `fired`, `pack_bytes`, `pack_count`, `held_writes`, `held_swaps`, `held_reads`). A new pub fn in neither list, or a listed name that is not there, makes the script exit 1.
- The D8 names `idx-tmp` and `probe_punch` are dropped. The other 11 names are found.
- `crates/storage/src/conformance.rs` is kind `test`. The kind `excluded-packio` is gone (its file was deleted).
- New records: `hit <kind> <file>:<line> <class> <fn> <text>`, `file <file> <prod> <test> <bench>`, `rule <class> <hits> <reason>`, and a `total` line with the counts of each class.
- `.github/workflows/ci.yml`: the step "Storage inventory (QUAL-04)" after "Fault ledger". It runs `--self-test` and then the default mode. Plan 43-05 adds `--gate` to the second command.

## Counts at the base (0750b8ac)

```
total prod=293 test=1202 bench=31 local-backend=104 host-local=103 not-storage=63 store-path=23 unclassified=0 switches=17 sites=163
```

| Mode | Exit code |
|---|---|
| default (macOS, BSD awk 20200816) | 0 |
| `--gate` (macOS) | 1 (`gate: 23 prod hit(s) store-path`) |
| default (Linux image `slicefs-fusetest`, mawk 1.3.4) | 0 |
| default (`ubuntu:24.04` with gawk 5.2.1, as on the GitHub runner) | 0 |
| `--gate` (Linux, mawk) | 1 |
| `--self-test` (macOS and Linux) | 0 |

The stdout of the default mode is the same, byte for byte, with BSD awk, mawk and gawk.

## The store-path hits (23)

These are the residue lines of the CONTEXT table, no more and no less. The context names `content.rs:308` as one line; that `fs_space` has two hits (308 and 310).

| File:line | Fn | Removed by |
|---|---|---|
| `crates/slicefs/src/content.rs:51` | `require_store` | 43-05 |
| `crates/slicefs/src/content.rs:308` | `fs_space` | 43-04 |
| `crates/slicefs/src/content.rs:310` | `fs_space` | 43-04 |
| `crates/slicefs/src/filesystem.rs:1357` | `dir_space` | 43-04 |
| `crates/slicefs/src/filesystem.rs:1360` | `dir_space` | 43-04 |
| `crates/slicefs/src/filesystem.rs:1369` | `dir_space` | 43-04 |
| `crates/slicefs/src/filesystem.rs:1372` | `dir_space` | 43-04 |
| `crates/slicefs/src/header.rs:550` | `refuse_format_file` | 43-05 |
| `crates/slicefs/src/header.rs:593` | `has_engine_dirs` | 43-05 |
| `crates/slicefs/src/header.rs:979` | `has_data` | 43-05 |
| `crates/slicefs/src/header.rs:1004` | `only_engine_leftovers` | 43-05 |
| `crates/slicefs/src/header.rs:1006` | `only_engine_leftovers` | 43-05 |
| `crates/slicefs/src/header.rs:1174` | `install_new` | 43-05 |
| `crates/slicefs/src/mount.rs:182` | `check_writable` (`dictionary.bin`) | 43-04 |
| `crates/slicefs/src/mount.rs:390` | `open_read_only_branch` (`dictionary.bin`) | 43-04 |
| `crates/slicefs/src/rehash.rs:249` | `classify_dst` | 43-05 |
| `crates/slicefs/src/rehash.rs:293` | `rehash_report_with` (`canonicalize`) | 43-05 |
| `crates/slicefs/src/rehash.rs:363` | `rehash_report_with` (store-dir create) | 43-05 |
| `crates/slicefs/src/rehash.rs:370` | `rehash_report_with` (store-dir sync) | 43-05 |
| `crates/slicefs/src/scrub.rs:472` | `scrub_with` (`dictionary.bin`) | 43-04 |
| `crates/slicefs/src/seed.rs:99` | `run_seed_full` (store-dir create) | 43-05 |
| `crates/slicefs/src/seed.rs:188` | `has_branch` | 43-05 |
| `crates/slicefs/src/stats.rs:240` | `store_stats_after_head` (`dictionary.bin`) | 43-04 |

## Compare with the old output

The old script exits 1 at the base (`awk: can't open file crates/chunk-store/src/mem.rs`), but it prints its hits first. The compare is by `file:line`:

- New hits: none.
- Kind changes: one. `crates/storage/src/conformance.rs:609` is now `test` (it was `prod`).
- Dropped hits: 27 prod and 131 test. Each one is a false positive of the old pattern. The 131 test hits are `OpenOptions` (60), `statfs` or `statvfs` (49), `read_at` (13) and `write_at` (12) as names, not calls (some lines have two names).

The 27 dropped prod hits:

| File:line | Reason |
|---|---|
| `crates/metadata/src/store_io.rs:253` | the struct `storage_engine::OpenOptions` |
| `crates/slicefs/src/lease.rs:26`, `:81`, `:105` | the struct `storage_engine::OpenOptions` |
| `crates/slicefs/src/open.rs:22`, `:152`, `:173`, `:187`, `:208`, `:250` | the struct `storage_engine::OpenOptions` |
| `crates/storage-engine/src/branch_log.rs:143`, `:207`, `:215` | the struct `OpenOptions` of `storage_engine` |
| `crates/storage-engine/src/lib.rs:26` | the re-export of the struct `OpenOptions` |
| `crates/slicefs/src/filesystem.rs:3312` | the fn name `test_write_at` |
| `crates/slicefs/src/filesystem.rs:4784`, `:4785`, `:4796`, `:4798` | the fn names `test_statfs_values` and `compute_statfs` |
| `crates/slicefs/src/handlers.rs:283`, `:284` | the fn names `handle_statfs` and `compute_statfs` |
| `crates/slicefs/src/fuse_callbacks.rs:32`, `:505`, `:509`, `:510`, `:512`, `:513` | the FUSE callback `statfs` and its trace and reply |

## The other classes

Each rule prints its hit count (`rule` records). The allowed prod hits by rule group:

| Class | Hits | Where |
|---|---|---|
| local-backend | 104 | `crates/storage/src/*.rs` except `conformance.rs` (103); `location.rs` fn `place_of` (1). `backend.rs` and `backend/dir.rs` are pre-classed (0 hits now). |
| host-local | 103 | `ctl.rs` (33); the `store.lock` code of `header.rs` (12); `liveness.rs` (11); `branch_log.rs` (10); `extsort.rs` (18); `rehash/map.rs` (11); the scratch dir of `chunk-store/src/engine.rs` (2); the rehash temp dir in `open.rs` and `rehash.rs` (2); the dry-run temp dir of `rehash.rs` (1); the local home of `backend/s3.rs` (1); the journal dir in `branch_read.rs` and `mount.rs` (2) |
| not-storage | 63 | the seed source tree (13); `build.rs` (14); `config_file.rs` (1); `storage-cli/src/main.rs` (5); `/dev/urandom` reads and their import (3); the CA file (1); the mount point paths of `unmount.rs`, `fuset_watch.rs` and `mount.rs` (7); `fuset_backend.rs` (3); `signals.rs` (1); `std::sync` mutexes (15) |

## Self-test

The six cases of `--self-test`:

```
ok    a classed prod hit passes both modes
ok    an unclassified prod hit fails both modes
ok    a store-path hit passes the default mode and fails the gate
ok    a hit in a cfg(test) mod is test and passes both modes
ok    the fn of a line ends with the fn (a struct after a fn is not in it)
ok    a new fn in a file with rules is unclassified
INVENTORY self-test ok
```

Red runs on mutated copies of the script:

| Mutation | Failed case | Self-test exit |
|---|---|---|
| no exit 1 for store-path hits in `--gate` | a store-path hit passes the default mode and fails the gate | 1 |
| no end of the enclosing fn | the fn of a line ends with the fn | 1 |

The `#[cfg(test)]` fixture is in a file that no rule matches, so a broken test-region detection gives an unclassified hit and a red case.

## Other trees

- Plan 43-04 adds `crates/slicefs/src/backend/dir.rs`; a rule classes it as local-backend now. Its unit tests are in a `#[cfg(test)]` module, so they are test hits.
- Open PR #385 (`crates/slicefs-cli/src/cmd/*`): a run on its head tree gives no unclassified hit in `slicefs-cli`. Its only unclassified hits are in `crates/cas-local`, which is not in the tree of its merge with `develop`.

## Gates

| Gate | Result |
|---|---|
| `bash scripts/storage-inventory.sh` | exit 0 |
| `bash scripts/storage-inventory.sh --gate` | exit 1 (23 store-path) |
| `bash scripts/storage-inventory.sh --self-test` | exit 0 |
| the same three in the Linux image (mawk) | 0, 1, 0 |
| the same three in `ubuntu:24.04` with gawk | 0, 1, 0 |
| `grep -c 'crates/chunk-store/src/mem.rs' scripts/storage-inventory.sh` | 0 |
| `grep -cE "'idx-tmp'\|'probe_punch'" scripts/storage-inventory.sh` | 0 |
| `grep -c 'mem_shared.rs' scripts/storage-inventory.sh` | 4 |
| `grep -c 'storage-inventory.sh --self-test' .github/workflows/ci.yml` | 1 |
| `git diff --name-only origin/develop...HEAD -- '*.rs' \| wc -l` | 0 (no Rust change, so cargo test, clippy and coverage are as on the base) |

## Deviations from Plan

1. The plan splits the work into two tasks, and the self-test comes in Task 2. The self-test cases were written and run together with the rules. They are committed in a second commit. The red evidence is the two mutation runs above.
2. The plan says to merge when CI is green. The launch rules of this run say not to merge and not to run `gh run rerun`. The PR is left open for the owner.
3. The branch is `chore/43-03-inventory`, as the plan and the launch rules say (not an `agent-*` branch).
4. The `rule` records print the class, the hit count and the reason; the reason text names the file group, so no file column is added.
5. [Rule 1 - Bug] The first CI run of the PR failed in the new step: all six self-test cases had no hits. Cause: the GitHub runner has gawk as `awk`, and in gawk `RT` is a built-in scalar. The rule array `RT` stopped the class pass ("attempt to use scalar `RT' as an array"). Fix: the rule arrays have names that no awk reserves (commit `bf682384`). The script now gives the same output with BSD awk, mawk and gawk.

## Known Stubs

None.

## Self-Check: PASSED

- `scripts/storage-inventory.sh`: found
- `.github/workflows/ci.yml`: found (one step)
- Commits `1b71cd9c`, `16309b32` and `bf682384`: found on the branch
