---
phase: 36-rehash-crash-tests-and-docs
fixed_at: 2026-12-02T07:45:00Z
review_path: .planning/phases/36-rehash-crash-tests-and-docs/36-REVIEW.md
iteration: 1
findings_in_scope: 6
fixed: 6
skipped: 0
status: all_fixed
---

# Phase 36: Code Review Fix Report

**Fixed at:** 2026-12-02T07:45:00Z
**Source review:** .planning/phases/36-rehash-crash-tests-and-docs/36-REVIEW.md
**Iteration:** 1
**Branch:** `fix/phase-36-review` (from `origin/develop`, with the review commit picked)

**Summary:**
- Findings in scope: 6 (3 Warning, 3 Info; scope "all", as the owner asked)
- Fixed: 6
- Skipped: 0

## Fixed Issues

### WR-01: The `commit_rule` weak pass accepts a rollback of `main` past the acknowledged commits

**Status:** fixed: requires human verification (a change of the oracle logic)
**Files modified:** `crates/metadata/src/store.rs`, `crates/metadata/tests/commit_tests.rs`,
`crates/slicefs-cli/src/filesystem.rs`, `crates/slicefs-cli/examples/crash_load/refs.rs`,
`crates/slicefs-cli/examples/crash_load/main.rs`, `scripts/docker-linux-test/crash.sh`,
`docs/design/write-log.md`, `docs/user/limits.md`
**Commit:** 5ad2619
**Applied fix:** The rule now passes only with a proof that the acknowledged commit H is the
target of `main` at the crash or an ancestor of it. Proof 1: H is in the chain of `main` in the
crashed copy, or H is the pruned parent at its end. Proof 2: past the pruned parent, the parent
links in `mount.log` lead to H. Each commit of a mount now logs its link: the `[commit-cut]` line
has `commit=<hash> parent=<hash>`, and `CommitOutcome` has the new field `parent`. `refs-check`
reads the links with `--mount-log`. The rule fails in these cases:
- the commit before the request is in the chain, or on the links before H;
- the chain or the links end before H.

The field `weak=` is now `linked=`. This is stronger than the reviewer's "older hashes" rule:
that rule still passes when neither the chain nor the pruned key is a known hash.
`limits.md` now says only what the check proves. Tests:
- the rollback case of the review;
- `[x, (pruned h)]` with `h == before`;
- the walk through the links, and a loop in the links;
- the parse of the log lines;
- `CommitOutcome::parent`, and the log line.

### WR-02: A kill between the daemon check and the command makes the actor run offline on the crashed store

**Status:** fixed
**Files modified:** `scripts/docker-linux-test/crash.sh`, `crates/slicefs-cli/examples/crash_load/refs.rs`,
`docs/design/write-log.md`
**Commit:** 0831989
**Applied fix:** The fix is in the test tooling only. `crash.sh` has the new function
`freeze_actor`. It sends SIGSTOP to the process group of the actor. Then it waits until each
process of the group is stopped (`T`) or a zombie (`Z`) in `/proc`. The wait is necessary because
a process in a system call stops only when the call returns. The driver calls it before each kill
of the daemon: the time kill, and the kill on sight in the pipe reader. If the group does not
stop within 2 s, the round ends with `HANG step=refs-freeze`. After the load ends, the driver
kills the group with SIGKILL and never sends SIGCONT. The actor must end with status 137 (that
kill). If the actor ended before the freeze, the round fails. So no command of the actor starts
or continues after the kill. A check in a Linux container showed these results:
- a busy group with a child stops;
- a process outside the group does not stop;
- without the SIGSTOP, the wait fails after 2 s.

The docs (`write-log.md`, "The ref actor" and "A round") now describe the freeze.

### WR-03: `root log` shows a missing chunk of a live parent as `(pruned)`

**Status:** fixed: requires human verification (a change of the walk logic)
**Files modified:** `crates/slicefs-cli/src/roots.rs`, `crates/slicefs-cli/tests/scrub_report_tests.rs`,
`crates/slicefs-cli/src/cli.rs`, `docs/user/roots.md`, `docs/design/registry.md`
**Commit:** ff2dfeb
**Applied fix:** `run_log` gives `walk_log` the set of live commits: the ref targets and the head
commit, at most `MAX_REFS` + 1 keys. If a live parent is not in the store, the error is
`commit <hash> is not in the store, but a ref or the head names it; run slicefs scrub`. If a live
parent is gone only in part, the error is the "does not read" error. Only a parent that is not
live can be `(pruned)`. Tests:
- the fake store: a live parent that is gone in whole, and one that is gone in part;
- the 36-04 store, with the chunk of a live parent freed;
- a CLI test: a GC with wrong roots frees the target of a tag, and that target is the parent of
  `main`. Before the fix, this test failed with `(pruned)` and exit 0. With the fix, it passes.

The text `roots.md` asked for is added, and the help of `root log` is updated.

### IN-01: After the early stop of the path pass, `files_total` and `corrupted_roots` count less than the docs say

**Status:** fixed (docs, as the review recommended)
**Files modified:** `docs/user/scrub.md`, `crates/slicefs-cli/src/scrub.rs`
**Commit:** c8ab0a8
**Applied fix:** The numbers do not change: the early stop exists to save the walks. These docs
now say that the two fields are lower bounds when `damaged_truncated` is true:
- the field table in `scrub.md`;
- the `(N more files not listed)` line in `scrub.md`;
- the doc comments of `ScrubReport::corrupted_roots` and `Damaged::files_total`.

### IN-02: The relog comment says that the relog starts background syncs, but `unpaced` starts none

**Status:** fixed
**Files modified:** `crates/slicefs-cli/src/filesystem.rs`
**Commit:** 92352ce
**Applied fix:** The comment now says: no background sync starts and nothing waits under the
gate; the next write-out after the commit starts the sync of these bytes.

### IN-03: The commits that a rehash collects can need about 1.2 GB of RAM at the registry cap

**Status:** fixed
**Files modified:** `crates/slicefs-cli/src/rehash.rs`, `docs/design/chunk-store.md`, `docs/design/registry.md`
**Commit:** b70a68c
**Applied fix:** A live commit is now kept as `LiveCommit`: its key, its tree, and the indices of
its live parents. The keys come from the registry with no read. `collect_old` reads each commit
once. The rewrite reads each commit again, one at a time, and keeps only the old-to-new map.
`parents_first` walks the live-parent indices. RAM bound: about 100 bytes per live commit, plus
4 bytes per live parent. That is at most about 20 MB at the registry cap, and about 3 MB when
each commit has one parent. The bound is in `chunk-store.md` ("Memory and disk"), in
`registry.md`, and in the doc comment of `Old`. Tests:
- the parents-first order on the new form;
- a live commit keeps only its live parents, in order.

The 33 rehash integration tests still pass. They check that time, node and message stay the same.

## Verification

- **Where:** the gates ran in the main checkout of the fix branch (the worktree of this agent),
  not in a temporary worktree.
- **Before each commit:**
  - `cargo test --workspace`: 0 failed. The passed count went from 2318 to 2320 over the fixes.
  - `scripts/safety/clippy.sh` (toolchain 1.100.0): `result=ok`, and `UNSAFE ... result=ok`.
- **Crash run** (WR-01 and WR-02 changed the crash tooling):
  - command: `CRASH_ROUNDS=10 scripts/docker-linux-test/run.sh crash kill`, with separate
    volumes for this run;
  - build `0831989`, `dirty=no`, base seed `f86766be31cedd42`;
  - result: **PASS**, 10/10 rounds in 527 s;
  - `live=yes` in 6 of 10 rounds (`clone` 2, `commit` 1, `pin-ref` 1, `pin-rm` 1, `snapshot` 1);
  - `scrub=clean` and `ro=ok` in every round;
  - in the 4 rounds with an online GC, 28 acknowledged commits passed through the links of the
    mount log (`linked=10, 9, 1, 8`);
  - no round ended with `refs-freeze`.

  `docs/design/write-log.md` "Results" records this run (commit cb73373).
- **Docker `run.sh test`** at `b70a68c` (all fixes), with separate volumes for this run:
  - final run: PASS, 2435 passed and 0 failed (the workspace and the `fuser` lib tests),
    exit 0;
  - first try: it ran at the same time as the local gate (CPU load), and 3 timing tests of
    `chunk-store` failed with `StoreWaitTimeout` (10 s) or a wait timeout:
    `index_tests::a_spilled_idx_is_the_same_as_one_from_ram`,
    `lock_tail_tests::gc_begin_waits_for_a_record_write_with_no_lock` and
    `lock_tail_tests::put_and_read_pass_a_held_keep_cap_wait`;
  - no fix touches `chunk-store`. Run again with nothing else running, all of them passed.

---

_Fixed: 2026-12-02T07:45:00Z_
_Fixer: Claude (gsd-code-fixer)_
_Iteration: 1_
