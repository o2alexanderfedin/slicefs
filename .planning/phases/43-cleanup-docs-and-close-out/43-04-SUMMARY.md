---
phase: 43-cleanup-docs-and-close-out
plan: 04
subsystem: store-wiring
status: complete
tags: [qual-04, legacy-probe, statfs, unsafe-review, directory-backend]
requires: [43-01, 43-02]
provides:
  - "mount, stats and scrub do not look for the file of the pre-v2 format"
  - "backend::dir::space is the one reader of the free space of a directory store"
  - "content::fs_space is deleted"
affects: [43-03, 43-05, 43-06, 43-07, 43-08, 43-09]
tech-stack:
  added: []
  patterns: ["a directory-only step of a store is a free function of slicefs::backend::dir (no trait method, no open variant)"]
key-files:
  created:
    - crates/slicefs/src/backend/dir.rs
    - .planning/phases/43-cleanup-docs-and-close-out/43-04-SUMMARY.md
  modified:
    - crates/slicefs/src/backend.rs
    - crates/slicefs/src/filesystem.rs
    - crates/slicefs/src/content.rs
    - crates/slicefs/src/mount.rs
    - crates/slicefs/src/stats.rs
    - crates/slicefs/src/scrub.rs
    - crates/slicefs/src/seed.rs
    - crates/slicefs-cli/src/cli.rs
    - crates/slicefs-cli/tests/scrub_report_tests.rs
    - crates/slicefs-cli/tests/mount_lifecycle_tests.rs
    - crates/slicefs-cli/tests/statfs_tests.rs
    - docs/user/scrub.md
    - docs/design/unsafe-review.md
decisions:
  - "The free space of a directory store is slicefs::backend::dir::space, a free function; StoreSpace stays in filesystem.rs as the view of the mount"
requirements: [QUAL-04, QUAL-01, QUAL-03]
metrics:
  duration: "about 2 h 30 min (most of it the gates)"
  completed: 2026-12-08
actuals:
  tokens: 7440
  tasks: 3
  commits: 3
plan_head_before: 688188c7787e1cad735728c2911e21f6f84d4e6f
plan_head_after: 60b9690c1d76cc42c33d1cc2de178b5e604b42e1
---

# Phase 43 Plan 04: Delete the pre-v2 probes; the free space of a directory store in the directory backend Summary

mount, stats and scrub no longer look for the file of the pre-v2 store format. A directory with that file and no engine store gets "store not found", as any directory with no store. The free space of a directory store comes from one function of the directory backend, `slicefs::backend::dir::space`. `filesystem.rs` and `content.rs` have no `statvfs` or `statfs` call now.

The `commits` count and `plan_head_after` are measured before the commit of this SUMMARY.

## What changed

Task 1 (the pre-v2 probes):

- Deleted the four probes and their early returns: `mount.rs` (`check_writable`, `open_read_only_branch`), `stats.rs` (`store_stats_after_head`), `scrub.rs` (`scrub_with`). The header check and `require_store` stay and refuse a directory with no store.
- Deleted six tests that only tested a probe: `mount::tests::test_load_store_rejects_legacy_format`, `stats::tests::test_stats_legacy_store_returns_error`, `scrub::tests::test_scrub_legacy_store_returns_error`, `scrub_report_tests::legacy_store_exits_2`, `mount_lifecycle_tests::test_load_store_legacy_dictionary_bin_error` and `mount_lifecycle_tests::test_load_store_dictionary_bin_takes_precedence` (with its section header). `scripts/fault-ledger.tsv`, `scripts/`, `.github/`, `labs/` and `docs/user/` name none of them.
- Removed the lines that name the old file: the store layout block and the doc of `open_read_only_branch` in `mount.rs`, the module doc and one assertion of `test_seed_empty_directory` in `seed.rs`, the module doc and one comment of `mount_lifecycle_tests.rs`, and three "no store" test comments.
- `SCRUB_EXIT_HELP` (`crates/slicefs-cli/src/cli.rs`) and the Exit status block of `docs/user/scrub.md`: the status 2 line does not name a legacy store. The two texts are the same (the `diff` of the plan prints nothing).

Task 2 (the free space):

- New module `crates/slicefs/src/backend/dir.rs` (`pub mod dir;` in `backend.rs`). It has `pub fn space(path: &Path) -> Option<(u64, u64, u64, u32)>`: the old `filesystem::dir_space`, with the same logic and the same `SAFETY` comments. Two tests: a real directory, and a missing path or a path with a NUL byte.
- `StoreSpace::space` calls `crate::backend::dir::space(path)` for `StoreSpace::Dir`. `StoreSpace` and `S3_SPACE_BYTES` stay in `filesystem.rs`. The doc of `compute_statfs` does not name `libc::statvfs` now.
- Deleted `content::fs_space` and its unit test. A grep found no production caller.
- `statfs_tests::a_directory_store_reports_the_free_space_of_its_disk` compares the FUSE block count and block size with `slicefs::backend::dir::space` of the same directory.
- `docs/design/unsafe-review.md`: deleted the entry of `fs_space`. The two `compute_statfs` entries are now `backend/dir.rs: statvfs in space` and `backend/dir.rs: statfs in space`, with the new tests. The two notes "no `SAFETY` comment" are deleted: the blocks have `SAFETY` comments since #199. Count lines: `content.rs` and `filesystem.rs` are removed (0 tokens), `crates/slicefs/src/backend/dir.rs 4` is added in path order.

No trait method, no store-open variant and no name of `DirBackend` was added (`grep -c DirBackend crates/slicefs/src/filesystem.rs` prints 0).

## Acceptance checks

| Check | Result |
|---|---|
| `grep -rn 'dictionary.bin' crates/slicefs/src crates/slicefs-cli/src crates/slicefs-cli/tests \| wc -l` | 0 |
| `cat mount.rs stats.rs scrub.rs \| grep -c 'legacy store format detected'` | 0 |
| `cat cli.rs docs/user/scrub.md \| grep -c 'a legacy store'` | 0 |
| help text and page `diff` | no output |
| `test -f crates/slicefs/src/backend/dir.rs` | 0 |
| `cat filesystem.rs content.rs \| grep -c 'libc::statvfs\|libc::statfs'` | 0 |
| `grep -rn fs_space crates \| wc -l` | 0 |
| `grep -c dir::space crates/slicefs/src/filesystem.rs` | 1 |
| `grep -c DirBackend crates/slicefs/src/filesystem.rs` | 0 |
| `grep -c 'count: crates/slicefs/src/backend/dir.rs' docs/design/unsafe-review.md` | 1 |
| `docs-check.py pages docs/design/unsafe-review.md \| grep -c '^FAIL'` | 3 (the same 3 as at the base: "Phase 41", "plan 41-", `--lib`) |
| `scripts/safety/unsafe-count.sh` | `UNSAFE files=34 tokens=135 result=ok` |

## Gates

The Rust gates ran on `ec9b445a` (the three commits on `46ceffe0`). Then `develop` got plan 43-03 (PR #386), and the branch was rebased onto `688188c7`. The rebase added only `.github/workflows/ci.yml`, `scripts/storage-inventory.sh` and the 43-03 SUMMARY (the diff from `ec9b445a` to `60b9690c` lists only these 3 files). No Rust file changed, so the results are true for the code head `60b9690c`. The storage inventory ran on `60b9690c`.

| Gate | Command | Result |
|---|---|---|
| Host tests | `cargo test --workspace --no-fail-fast` | exit 0; 145 `test result: ok` lines, 0 failed |
| Clippy | `cargo +1.100.0 clippy --workspace --all-targets -- -D warnings` | exit 0 |
| Clippy, s3 | `cargo +1.100.0 clippy -p slicefs --all-targets --features s3 -- -D warnings`, same for `-p slicefs-cli` | exit 0, exit 0 |
| Safety clippy | `scripts/safety/clippy.sh` | exit 0; `CLIPPY ... result=ok`, `UNSAFE files=34 tokens=135 result=ok` |
| Daemon has no S3 crate | `scripts/storage-s3/check-daemon.sh` | exit 0 |
| Docker Linux tests and FUSE smoke | `scripts/docker-linux-test/run.sh all` | exit 0; 146 `test result: ok` lines, 0 failed; smoke steps ok |
| Coverage | `scripts/safety/coverage.sh` | exit 0; `COVERAGE floor=95.00 result=ok` |
| Storage inventory | `scripts/storage-inventory.sh` (default mode), `--self-test` | exit 0, `INVENTORY self-test ok`; the three 43-04 rules have 0 hits; `store-path=13` (all for 43-05), `unclassified=0` |
| Crash run | `crash.yml`, both, 50 rounds, on the head SHA | owner, pending |
| PR CI | `gh pr checks <N>` | see the PR |

The first host test run (before the rebase onto `46ceffe0`) failed in one timed test: `lease_tests::gc_after_a_kill_keeps_what_only_the_write_log_names` ("gc took 3.005768645s", bound 3 s). The load average of the machine was about 25 (other agents). That is the load flake of issue #332. No bound was changed. `lease_tests` alone then passed (17 passed), and the full run above passed.

Coverage lines (at `ec9b445a`):

```
COVERAGE tests workspace=95.31 chunk-store=96.16 metadata=96.08 object-core=95.97 prolly=97.69 slicefs=94.18 slicefs-cli=92.66 slicefs-traits=100.00 storage=98.19 storage-cli=89.73 storage-engine=96.01 storage-s3=94.33 fuse_callbacks=84.79
COVERAGE floor=95.00 result=ok
COVERAGE merged workspace=95.32 fuse_callbacks=84.90
```

43-02 had 95.12 (at `58e67ba9`); this run has 95.31 (at `ec9b445a`, which also has PR #385). The cause of the difference was not measured. `actuals.tokens` is the byte count of the diff of `crates` and `docs` against `origin/develop` (29760) divided by 4.

## af:plain

| file | kind | af:plain | same-facts |
|---|---|---|---|
| docs/user/scrub.md | paragraph | yes | ok |
| docs/design/unsafe-review.md | paragraph | yes | ok |

`docs/user/scrub.md`: the changed line is in the fenced Exit status block, which must stay equal to `SCRUB_EXIT_HELP`. af:plain gave the line back with no change, so draft and final are the same file and `same-facts` prints `ok`. `docs/design/unsafe-review.md`: af:plain changed "`compute_statfs` of `filesystem.rs`" to "`compute_statfs` in `filesystem.rs`". `same-facts` of the draft before af:plain against the final page prints `ok`.

## Deviations from Plan

1. **Branch name.** The branch is `refactor/43-04-dir-backend`, the name of the user. The plan said `refactor/43-04-legacy-probes-and-space`. It is not in the `agent-*` namespace of the executor defaults.
2. **A sixth deleted test.** `mount_lifecycle_tests::test_load_store_dictionary_bin_takes_precedence` was not in the plan. It only tested the probe (a seeded store plus the old file must fail), and the plan criterion "0 hits of the old file name in `crates/slicefs-cli/tests`" needs its delete.
3. **The test uses `slicefs::backend::dir::space`, not `slicefs_cli::backend::dir::space`.** In `slicefs-cli`, the name `backend` is `slicefs::fuset_backend` (it wins over the glob re-export of `slicefs::*`). The test crate already depends on `slicefs`.
4. **Two stale notes deleted in `unsafe-review.md`.** The plan said that the moved entries keep their text. The notes "the blocks have no `SAFETY` comment" were false (the comments came with #199), so they are deleted.
5. **No crash dispatch and no merge (user rules).** The user dispatches `crash.yml` (both, 50 rounds) on the head SHA and merges. The crash run and the merge are "owner, pending".
6. **Clippy toolchain.** The user asked for `cargo +1.100.0 clippy`. The plan asked for `scripts/safety/clippy.sh`. Both ran.

## Known Stubs

None.

## Commits

- `8cbcaa97` refactor(43-04): delete the probes of the pre-v2 store format
- `43fdc9e8` test(43-04): add failing tests for the free space of a directory store (RED: it did not compile)
- `60b9690c` refactor(43-04): the free space of a directory store in the directory backend (GREEN)

## Self-Check: PASSED

- `crates/slicefs/src/backend/dir.rs` exists.
- `8cbcaa97`, `43fdc9e8` and `60b9690c` are on the branch.
