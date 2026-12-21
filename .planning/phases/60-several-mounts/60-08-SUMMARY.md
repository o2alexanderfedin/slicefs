---
phase: 60-several-mounts
plan: 08
subsystem: tests, help, docs, phase gates
tags: [several-mounts, MULTI-01, MULTI-02, MULTI-05, docs, af:plain, gates]
status: complete
requires:
  - phase: 60-07
    provides: macOS FSKit two roots in one process
provides:
  - fuse_mount_tests two_roots_of_one_store_share_one_process (Linux FUSE, in the test binary)
  - help of mount, unmount --store, root commit and report for several mounts; commands.md
  - troubleshooting.md and fact rows F39-F50; roots.md, limits.md, README.md, design/limits.md, store-format.md
  - the phase gate results
affects: [61]
actuals:
  tokens: 11133
  tasks: 4
  commits: 8
plan_head_before: 3f55ff398475944ce182c77b713b3a28c96208e5
plan_head_after: 74503550
tech-stack:
  added: []
  patterns:
    - "A test that checks a message compares it on a concrete path (/s), so the format! literal occurs once in its file (facts check)"
key-files:
  created: []
  modified:
    - crates/slicefs-cli/tests/fuse_mount_tests.rs
    - crates/slicefs-cli/src/cli.rs
    - crates/slicefs/src/ctl.rs
    - crates/slicefs/src/store_host.rs
    - scripts/storage-inventory.sh
    - docs/user/commands.md
    - docs/user/troubleshooting.md
    - docs/user/troubleshooting.facts
    - docs/user/reporting-bugs.md
    - docs/user/reporting-bugs.facts
    - docs/user/roots.md
    - docs/user/limits.md
    - docs/design/limits.md
    - docs/design/store-format.md
    - README.md
key-decisions:
  - "F11 now documents a program that embeds SliceFS whose start() meets another mount of the store; a slicefs mount beside such a program gets the new row F44 (this mount of <store> does not add mounts)"
  - "README.md also stated the one-mount rule; it now says that all mounts of one store on one machine run in one store process"
  - "Troubleshooting got a new section 'Commands beside several mounts' for root commit with no ref (D4(a)) and the GC guard"
requirements-completed: [MULTI-01, MULTI-02, MULTI-05]
duration: 70min
completed: 2026-12-21
---

# Phase 60 Plan 08: tests, help, docs and the phase gates Summary

The Linux FUSE test binary now mounts two roots of one store in one process. The help of `mount`, `unmount --store`, `root commit` and `report` and seven docs pages (plus README.md) say how several mounts of one store work, and every new message of the phase is quoted and checked in the fact table. The phase gates pass.

## Test

`two_roots_of_one_store_share_one_process` (crates/slicefs-cli/tests/fuse_mount_tests.rs:645): the first `run_mount` (the branch of this host) is the store process; the second (`b2`, on its own thread) joins it through the spool. Each mount reads its own files (a small file and 1 MiB in B) and not the other's; B has the seed of its tag; the unmount of B leaves A working; both `run_mount` calls return Ok. `run.sh cli-test fuse_mount_tests two_roots_of_one_store_share_one_process`: 1 passed; with `--nocapture` the output shows `SliceFS mounted at /tmp/.tmp…/mnt` and `…/mnt-b` and no SKIP line. The ONE_MOUNT note says why the other tests run one `run_mount` at a time.

## Fact rows added (troubleshooting.facts)

F39 D3 refusal (store_host.rs:88), F40 its option line (:81), F41 MULTI-05 (:191), F42 older release (ctl.rs:1496), F43 ending (store_host.rs:68), F44 a program that embeds SliceFS adds no mounts (ctl.rs:471), F45 D4(a) (store_host.rs:199), F46 and F47 the `slicefs gc` guard (ctl.rs:1345, :1354), F48 the timer skip (store_host.rs:183), F49 `MAX_ROOTS` = 64 (store_host.rs:63), F50 the options of one mount (cli.rs:197). F11 has a new claim (a program that embeds SliceFS starts a mount beside another mount). R4 of reporting-bugs.facts has the new report text; the moved R lines were fixed.

## Phase gates (final tree)

| Command | Exit | Time | Result |
|---|---|---|---|
| `scripts/storage-inventory.sh --gate` | 0 (after the rule fix 82d7548a; first run 1: `session_point` unclassified) | 21 s | unclassified=0 |
| `scripts/time-inventory.sh --gate` | 0 | 8 s | unclassified=0, unmarked=0 |
| `scripts/safety/unsafe-count.sh` | 0 | 5 s | files=37 tokens=174 result=ok |
| `scripts/safety/clippy.sh` (macOS, 1.100.0, `-D warnings`) | 0 | 25 s | CLIPPY result=ok |
| `cargo test -q --workspace` (macOS) | 0 | 2636 s | 211 test binaries ok, no failure |
| `run.sh all` (Linux: workspace tests, fuser lib, mt-linux, dedup-probe, roots-smoke, multi-mount, tag-cache, raw-names, tar-view, fixture-v11, quick-start) | 0 | 1995 s | 212 test results ok; `RESULT multi-mount: PASS`; fixture-v11 ok; quick-start: 9 commands ok |
| `run.sh pjdfstest` | 0 | 328 s | Files=237, Tests=8792, Result: PASS |
| `run.sh cli-test fuse_mount_tests` | 0 | 53 s | 6 passed (with the two-root test) |
| `run.sh cli-test sigterm_mount_tests` | 0 | 48 s | 1 passed |
| `scripts/macos-mount-test/multi-mount.sh` (debug build, this host) | 0 | 14 s | `RESULT multi-mount-fskit: PASS` |
| `scripts/safety/coverage.sh` | 0 | 572 s | 3207 tests passed; `COVERAGE tests workspace=95.51`; `COVERAGE floor=95.00 result=ok`; merged 95.52 |
| `git diff --quiet origin/develop -- scripts/safety/coverage-floor.txt` | 0 | - | floor file unchanged |
| `grep FORMAT_NUMBER crates/slicefs/src/header.rs` | - | - | `pub const FORMAT_NUMBER: u32 = 11;`; ctl `SCHEMA: u32 = 1` |
| docs-check: `commands`, `facts` (troubleshooting, 50 rows), `facts` (reporting-bugs, 17 rows), `index`, `pages` (all user pages, README.md, both design pages), `selftest`, `summary` (this file, origin/develop..HEAD) | 0 | - | all ok |

## af:plain

| file | kind | af:plain | same-facts |
|---|---|---|---|
| docs/user/commands.md | changed (generated from the help of cli.rs) | yes | ok |
| docs/user/troubleshooting.md | changed | yes | ok |
| docs/user/reporting-bugs.md | changed | yes | ok |
| docs/user/roots.md | changed | yes | ok |
| docs/user/limits.md | changed | yes | ok |
| docs/design/limits.md | changed | yes | ok |
| docs/design/store-format.md | changed | yes | ok |
| docs/design/storage-many-writers.md | changed (review fix dbdf98c7) | yes | ok |
| README.md | changed | yes | ok |

Two af:plain passes (writing-plainly rules), each on one draft file with a part per page; `docs-check.py same-facts` on draft and result: ok both times. The second pass (commit 74503550) took the README.md bullet, two bullets of store-format.md (the start of a later mount, `unmount --store` with several mounts), the exact list of the options of one mount (help, troubleshooting.md, limits.md) and the #740 sentence of troubleshooting.md.

## Deviations from Plan

**1. [Rule 1] The facts check needs each token once in its file.** The messages F42, F43, F44 and F45 were also in tests, word for word. The tests now compare the message on the path `/s` (and call the text function for the real store), so they still check the text.

**2. [Rule 2] README.md and two more bullets of store-format.md also stated the old one-mount rule** (README "only one mount of a store can run at a time"; spool "The mount refuses to start when a live mount … holds `ctl/mounted.lock`"; `unmount --store` waits for the store lock only). They were updated.

**3. [Rule 3] The storage inventory gate found `session_point` (60-07) unclassified.** The rule of the mount point dir in scripts/storage-inventory.sh now names it (commit 82d7548a). The inventory was not run in 60-07.

**4. F11 claim changed.** `slicefs mount` no longer prints F11 (a later mount joins, or gets the ending text). The text stays for a program that embeds SliceFS (its `start()`), as the plan said. A `slicefs mount` beside such a program gets F44.

**5. [Review] The help said that all options except the root, `--read-only` and the mount point belong to the whole store.** That was wrong: `--temp`, `--tar`, `--follow-interval`, `--force-takeover`, `--hash` and `--chunk-profile` travel with each root (`MountRoot`). The help, troubleshooting.md, limits.md and row F50 now give the exact list (74503550).

**6. [Review] #740 is now named** where a new branch meets `root commit` (troubleshooting.md, the comments on why `b2` is cloned first in the FUSE test and in the FSKit script, deferred-items.md). Not fixed in this phase.

**7. [Review] `own_servers` (60-07) joined the command line back with single spaces**, so a mount point with two spaces in a row never matched. Fixed in a22252df with a test case. After 74503550: clippy.sh ok, both inventories ok, the FSKit script PASS, `cargo test -p slicefs-cli --lib` 82 passed, all docs checks ok.

## Open owner questions

- #741 (`gc-runs-one-root` failed one time): it came in the first run with the stored-once step of 60-06 (hits of B on packs of A while A runs), so it is not shown to be older than 60-06. The issue has this note.
- The CI step "Multi-mount check (fskit)" has not run in CI yet (nothing was pushed). It passed on this host only.

## Known Stubs

None.

## Threat Flags

None new. T-60-22 (fact rows in CI), T-60-23 (no private names: "a program that embeds SliceFS"), T-60-24 (floor file unchanged against develop) are mitigated.

## Self-Check: PASSED

- Files and commits of this plan: FOUND (checked with git merge-base --is-ancestor).
