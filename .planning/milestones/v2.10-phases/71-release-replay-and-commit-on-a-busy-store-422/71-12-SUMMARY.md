---
phase: 71-release-replay-and-commit-on-a-busy-store-422
plan: 12
subsystem: slicefs (mount end and start, joined mounts, rehash), slicefs-cli (exit codes, help), metadata (rehash error)
tags: [rel-02, rel-03, q2, exit-code, ex-tempfail, mount, joined-mount, rehash, gc, help, mutation]
status: complete

requires:
  - phase: 71-09
    provides: SliceFsFilesystem::final_failure_is_busy, the busy record of the final unit
  - phase: 71-11
    provides: cmd::EX_TEMPFAIL, cmd::exit_code, slicefs::is_busy_error, ctl::Outcome::Busy, ctl::Failed, the typed recover_pending
provides:
  - "mount::end_result (doc hidden, pub): StopReport::result, typed busy (MetaError::Busy as the source) when the busy kind is set"
  - "Started::stop_with_busy (pub(crate)): the StopReport and final_failure_is_busy, read before the drop of the file system; Started::stop and StopReport keep their v2.9.2 shape"
  - "ctl::MountEnd.busy (serde default, schema 1) and ctl::Joined.busy; run_joined gives a typed busy error for a busy record"
  - "the joined start answers Outcome::Busy for a busy start error (start_failure); the joined end and its no-answer path go through ctl::Failed"
  - "every fail( call of the CLI commands passes exit_code (scrub keeps its own codes); gc gives 3 before 75"
  - "rehash keeps the error of a step as the source of its stop error (StepFailed); metadata RehashError::Write has its chunk-store error as its source"
  - "BUSY_EXIT_HELP on mount, seed, import, rehash, root commit, root keep, store create; a 75 line in GC_EXIT_HELP; docs/user/commands.md regenerated"
affects: [71-13, 71-14]

tech-stack:
  added: []
  patterns:
    - "A crate-private stop that also gives a fact of the file system, so a released public struct keeps its shape"
    - "A joined-mount test through the real ctl::join client and ctl::serve_once of the ctl test rig (held_server), with the production mapping functions of mount.rs"
    - "A source check of the CLI call sites (include_str!), with its own negative controls and a count of the calls it found"

key-files:
  created:
    - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-12-red-exit.log
    - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-12-mutations.log
    - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-12-suites.log
    - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-12-suites-first-run.log
  modified:
    - crates/slicefs/src/mount.rs
    - crates/slicefs/src/ctl.rs
    - crates/slicefs/src/rehash.rs
    - crates/slicefs/src/patient_wait_tests.rs (two tests on the rel03 rig)
    - crates/metadata/src/rehash/mod.rs (one #[source])
    - crates/slicefs-cli/src/cmd/mod.rs
    - crates/slicefs-cli/src/cmd/mount.rs
    - crates/slicefs-cli/src/cmd/offline.rs
    - crates/slicefs-cli/src/cmd/store.rs
    - crates/slicefs-cli/src/cli.rs
    - docs/user/commands.md

key-decisions:
  - "gc: exit 3 wins over 75 (reversible). gc_exit_code checks IndexStepFailed first, else exit_code(e, 1). Today an IndexStepFailed has no source, so no error is both; the order holds the decision for a later cause"
  - "StopReport and final_failure() keep their v2.9.2 shape. The CLI gets the busy kind through the crate-private Started::stop_with_busy and the doc-hidden end_result"
  - "The busy end error and the busy record of a joined end use one type (ctl::busy_error, the BusyReply of Plan 71-11): its text is the text of StopReport::result, its source MetaError::busy_unknown()"
  - "A session error of a joined root is never busy, also when its stop gave the busy kind (end_failure)"
  - "BUSY_EXIT_HELP is also on root keep: Plan 71-11 made a busy keep exit 75"

requirements-completed: []

duration: 145min  # wall clock 07:13-09:38 UTC, with a network stop in the second suite job
completed: 2026-12-29

actuals:
  tokens: 17760  # chars/4 of the crates and docs diff fa6d3ffb..HEAD (71043 chars)
  tasks: 3
  commits: 15  # measured from the ledger before the last docs commit (this summary)
plan_head_before: fa6d3ffb2df2d6d30f126c0dac6b920a3bb87ee8
plan_head_after: 651da2b5487bf2982c0b2878c6ab82aed5bce4d4
---

# Phase 71 Plan 12: Exit code 75 for a busy mount end, a busy mount start and the other commands Summary

**A mount whose final unit gives up on a busy store now ends with an error that has `MetaError::Busy` as its source, so `slicefs mount` exits 75. A joined mount keeps the busy fact at its start (a busy reply) and at its end (`MountEnd.busy`). Seed, import, rehash, stats, report and store create pass their errors through `exit_code`; gc gives 3 before 75. The help of each command that can end busy lists 75, and `docs/user/commands.md` is regenerated. The 71-09 gap is closed: a test asserts the busy record after a busy finalize of an open file gives up.**

## What changed

- `crates/slicefs/src/mount.rs`:
  - `#[doc(hidden)] pub fn end_result(report: &StopReport, busy: bool)`. With `busy` and a failed final commit it gives `ctl::busy_error(text)`: the text of `report.result()`, with `MetaError::Busy` as its source. Else it gives `report.result()`.
  - `Started::stop_with_busy(self) -> (StopReport, bool)` (`pub(crate)`). The bool is `shut_down && !committed && fs.final_failure_is_busy()`, read before the drop of `fs`, next to `final_failure()`. `Started::stop()` calls it and drops the bool; its signature and `StopReport` do not change.
  - `run_mount` ends with `end_result(&report, busy)` in place of `report.result()`.
  - The joined start: the `failed` closure takes a `ctl::Failed` and calls `answer_failed`. The `start_in` error goes through `start_failure` (`ctl::Failed::of`: busy when `is_busy_error`). The other start errors are text, as before.
  - The joined end: `end_failure(served, end_result(&report, busy))` gives the failure (a session error first, never busy). It goes into `MountEnd::new`, into the no-answer path (`answer_failed`, so a busy end there is a busy reply), and into the log line of a client that is gone.
  - `run_joined` returns `joined_result(joined)`: a typed busy error when the record says busy.
- `crates/slicefs/src/ctl.rs`: `MountEnd.busy` with `#[serde(default)]` (`END_SCHEMA` stays 1); `MountEnd::new(Option<Failed>, lines)` sets it from the failure; `Joined.busy`; `Failed::of` is `pub(crate)`, and `Failed::text()` is new; `busy_error(text)` builds the `BusyReply` of Plan 71-11. The test module is `pub(crate)` and `held_server`, `wait_for_request` and `mid` are `pub(crate)` for the joined tests of `mount.rs`.
- `crates/slicefs/src/rehash.rs`: `StepFailed { text, source }` and `step_failed`. The stop error of a step keeps the error of the step as its source, with the same text: the sync of the copy (`cs_dst.sync()`, the plan site), the copy of the values (`rehash_roots`, not a stop), the tar views (`copy_view`), the commit objects (`w.result()`) and the switch commit (`commit_branch`). The close at about 1020 and 1030 already passed the typed error with `?`.
- `crates/metadata/src/rehash/mod.rs`: `RehashError::Write(#[source] chunk_store::Error)`. Without it, the chunk-store error of a busy put was not in the chain, so a busy put of a rehash exited 1.
- `crates/slicefs-cli/src/cmd/*.rs`: `mount`, `unmount`, `seed`, `import` (both sites; the input open passes its `io::Error`, never busy), `rehash`, `stats`, `report` and `store create` call `fail(.., exit_code(..))`. `gc_exit_code` gives 3 for `IndexStepFailed`, else `exit_code(e, 1)`. `scrub` is not changed.
- `crates/slicefs-cli/src/cli.rs`: a 75 line in `GC_EXIT_HELP` (and "the code is 3 also when the store is busy"); `BUSY_EXIT_HELP` (0, 1, 2, 75) on `mount`, `seed`, `import`, `rehash`, `root commit`, `root keep` and `store create`. The lines went through the plain-English skill. That rewrite named `--stall-limit` after "the stall limit"; only `mount` takes that flag, so `11c82d5d` took the flag name out (the help of the other commands would name an option that they refuse).
- `docs/user/commands.md`: regenerated from `--help` (27 command paths). `docs-check.py commands` and `pages` both say ok. It has 8 lines that start with `75`.

The unmount client gets no typed busy fact; the `slicefs mount` daemon exits 75. `run_unmount` waits for the daemon to end and reads no final-commit result (`grep -cE "final_commit|MountEnd" crates/slicefs/src/unmount.rs` is 0), so `slicefs unmount` keeps its codes. Its `fail` call passes `exit_code(&*e, 1)` only so that the source check sees no literal code.

## Red results (`71-12-red-exit.log`)

| Part | State | Test | Red reason |
|------|-------|------|------------|
| Task 1 | stub commit `8987c6c3` (`end_result` drops the busy kind, `stop_with_busy` gives false, `MountEnd.busy` has no serde default and is never set, `start_failure` and `joined_result` drop the busy fact) | `the_end_of_a_mount_whose_final_commit_gave_up_busy_is_a_typed_busy_error` | "the end of a busy give-up has no busy type" |
| Task 1 | same | `exit_code_of_a_busy_mount_end_is_75` | `left: 1, right: 75` |
| Task 1 | same | `a_mount_whose_final_commit_gives_up_busy_reports_it` | "the stop must give the busy kind": the real give-up at 7 s, a busy text, no busy kind |
| Task 1 | same | `a_mount_whose_open_file_meets_a_busy_store_at_the_unmount_reports_it_busy` (the 71-09 gap) | "the stop must give the busy kind"; the record part (busy, the text names inode 3) passed already: Plan 71-09 made it |
| Task 1 | same | `a_mount_end_record_carries_the_busy_fact` | "a busy failure must give a busy record: ... busy: false" |
| Task 1 | same | `a_joined_mount_whose_start_gives_up_busy_returns_a_typed_busy_error` | "the error of a busy joined start has no busy type" (through the real `ctl::join` client) |
| Task 1 | `8984cec2` (rig fix) | `a_joined_mount_whose_final_commit_gives_up_busy_returns_a_typed_busy_error` | first run: a rig failure (mount ID `ggg..` is not hex, a wrong reason); fixed in `8984cec2` and run again: "busy kind true: ... left: false, right: true" |
| Task 2 | `9bfc4b85` (the Task 1 code + the Task 2 tests; `step_failed` a stub) | `gc_exit_code_index_step_wins_over_busy` | `left: 1, right: 75` (a busy gc) |
| Task 2 | same | `every_fail_site_passes_exit_code` | `offline.rs`: six calls with the literal code 1 (seed, import two times, rehash, stats, report); `store.rs` had the seventh. 7 literal sites at the Task 1 commit, not 8: Task 1 changed the two sites of `cmd/mount.rs` |
| Task 2 | same | `a_busy_rehash_sync_keeps_the_busy_type`, `a_busy_rehash_copy_keeps_the_busy_type` | "a busy sync / a busy put of the copy must keep its busy type" |
| Task 2 | same | `exit_code_of_a_busy_seed_close_is_75` | passes: a guard of the error type of the seed close (Plan 71-11 made `exit_code` know it). Its red record is the source check (the seed site had the literal 1) |
| Task 3 | `86b01106` (the help tests, no 75 line) | `gc_help_lists_each_exit_status`, `busy_exit_help_is_on_each_command_that_can_be_busy` | no `"\n  75   the store is busy"`; `slicefs mount` had no "Exit status:" block |

`a_mount_start_whose_replay_gives_up_busy_returns_a_typed_busy_error` was not written in that form; the guard `a_mount_start_keeps_the_typed_error_of_its_recovery` takes its place (deviation 4). It passes at its first run (a guard); its red record is the mutation X-start-text. No red showed loss or damage of acknowledged bytes, so no bug issue.

## Tests

| Test | Level | File |
|------|-------|------|
| `the_end_of_a_mount_whose_final_commit_gave_up_busy_is_a_typed_busy_error` | unit | `crates/slicefs/src/mount.rs` |
| `exit_code_of_a_busy_mount_end_is_75` | unit (CLI, R3-W18) | `crates/slicefs-cli/src/cmd/mount.rs` |
| `a_mount_end_record_carries_the_busy_fact` (round trip, old record, the real `join` client reads `busy`) | unit + integration | `crates/slicefs/src/ctl.rs` |
| `a_joined_mount_whose_start_gives_up_busy_returns_a_typed_busy_error`, `a_joined_mount_whose_final_commit_gives_up_busy_returns_a_typed_busy_error` | integration of the mapping (the real `ctl::join` client and `ctl::serve_once`, the production `start_failure`, `end_result`, `end_failure`, `MountEnd::new`, `joined_result`) | `crates/slicefs/src/mount.rs` (`join_tests`) |
| `a_mount_start_keeps_the_typed_error_of_its_recovery` (guard: the start error is the `RecoveryFailed` of the recovery, with the `MetaError` of the commit as its source) | integration (a real `start` whose commit after the replay fails) | `crates/slicefs/src/mount.rs` |
| `a_mount_whose_final_commit_gives_up_busy_reports_it` | e2e (a started mount, the rel03 rig, a give-up at the stall, `stop_with_busy`, `end_result`, a new mount replays and reads back) | `crates/slicefs/src/patient_wait_tests.rs` |
| `a_mount_whose_open_file_meets_a_busy_store_at_the_unmount_reports_it_busy` (the 71-09 gap) | e2e (an open file at the unmount, the busy finalize gives up at the stall; busy record, the text names the busy reason, the inode, the replay and `LEASE_STAYS`; no commit; the lease stays; the stop is busy; a new mount replays and reads every byte) | `crates/slicefs/src/patient_wait_tests.rs` |
| `gc_exit_code_index_step_wins_over_busy`, `exit_code_of_a_busy_seed_close_is_75` | unit | `crates/slicefs-cli/src/cmd/offline.rs` |
| `every_fail_site_passes_exit_code` (with negative controls: a literal code, a call over lines, `exit_code(` passes, the `fn fail(` item, and the count of 12 calls found) | source check | `crates/slicefs-cli/src/cmd/mod.rs` |
| `a_busy_rehash_sync_keeps_the_busy_type`, `a_busy_rehash_copy_keeps_the_busy_type` | unit | `crates/slicefs/src/rehash.rs` |
| `gc_help_lists_each_exit_status` (extended), `busy_exit_help_is_on_each_command_that_can_be_busy` | unit | `crates/slicefs-cli/src/cli.rs` |

Each `slicefs`-crate test of the busy chain asserts `crate::is_busy_error`; the CLI test asserts `exit_code(&*e, 1) == 75` (R3-W18).

## Mutations (`71-12-mutations.log`)

| Mutation | Break | Result |
|----------|-------|--------|
| M26 | `end_result` gives a text error for the busy kind | red: `the_end_of_a_mount_whose_final_commit_gave_up_busy_is_a_typed_busy_error`, `exit_code_of_a_busy_mount_end_is_75` |
| M31 | `gc_exit_code` asks `exit_code` before the index-step check | **equivalent**: no test fails, and no test can fail. `IndexStepFailed` has no source and `outcome()` makes it only at the end of a run with no other error, so no error is both index-step and busy (`is_busy_error(IndexStepFailed)` is false). A test cannot build an error whose top is `IndexStepFailed` and whose chain is busy. The plan gate `RESULT M(26|31|42): red` count 3 therefore gives 2. Strongest killing forms: |
| M31k1 | `gc_exit_code` has no index-step check (`exit_code` only) | red: `gc_exit_code_index_step_wins_over_busy` (3 became 1) |
| M31k2 | `gc_exit_code` ignores the busy store (1 as before) | red: `gc_exit_code_index_step_wins_over_busy` (75 became 1) |
| M42 | `joined_result` (what `run_joined` returns) ignores `MountEnd.busy` | red: `a_joined_mount_whose_final_commit_gives_up_busy_returns_a_typed_busy_error` |
| X-stop-busy | `stop_with_busy` never gives the busy kind | red: both e2e tests |
| X-start-failure | the joined start answers a busy start error as text | red: `a_joined_mount_whose_start_gives_up_busy_returns_a_typed_busy_error` |
| X-end-record | the store process never writes `MountEnd.busy` | red: the ctl test and the joined end test |
| X-serde-default | no `#[serde(default)]` on `MountEnd.busy` | red: `a_mount_end_record_carries_the_busy_fact` (the old record does not parse) |
| X-finalize-busy | the busy kind only for a busy commit (`matches!(busy, FinalBusy::Commit(_))` in `final_gave_up`) | red: `a_mount_whose_open_file_meets_a_busy_store_at_the_unmount_reports_it_busy` only. `a_mount_whose_final_commit_gives_up_busy_reports_it` and `rel03_the_final_commit_with_no_progress_gives_up_at_the_stall_and_keeps_the_write_log` stay green: before this plan no test killed this mutation (the 71-09 gap) |
| X-rehash-source | `step_failed` drops the error of the step | red: both rehash tests |
| X-write-source | `RehashError::Write` has no source again | red: `a_busy_rehash_copy_keeps_the_busy_type` |
| X-exit-mount | `slicefs mount` fails with the literal 1 | red: `every_fail_site_passes_exit_code` |
| X-start-text (round 2, after the review) | the mount start turns the error of `recover_pending` into text (`.map_err(\|e\| e.to_string())?`) | red: `a_mount_start_keeps_the_typed_error_of_its_recovery` |

After each revert `git diff --quiet -- <file>` exited 0 (14 of 14). The tree was clean after the round.

## The gc precedence decision

Decided (reversible): for `slicefs gc`, exit 3 wins over 75, because the store-index step has its own contract (the next gc tries it again). A busy gc with no index-step failure exits 75. `gc_exit_code` holds it by the order of its checks.

Facts found on the way, not changed (not in this plan; for the owner or a later plan):
- An `IndexStepFailed` never carries a cause, so today the order is not visible (M31 is equivalent).
- `gc_with` turns a round error into text (`.map_err(|e| format!("gc: {e}"))`), and the error of a collector round is a `storage_engine::Error`, which `is_busy_error` does not walk. The collector (`storage-engine/src/collect.rs`) gives no `Error::Busy` today, so no busy gc path was found. If one comes, that line loses the type and gc exits 1.
- A run whose early round fails the index step and whose later round fails gives the later error (the `?`), not 3.

## Gates

- `cargo check --workspace --all-targets`: exit 0.
- `scripts/time-inventory.sh --gate`: exit 0 (`unmarked=0`, `unclassified=0`), also after the clippy fix.
- `bash scripts/storage-inventory.sh --gate`: exit 0.
- `scripts/fault-ledger.sh --strict`: `LEDGER ok rows=22 kept=20 retired=2 pending=0`.
- `RUST_STABLE=stable scripts/safety/clippy.sh`: the first run found `doc_lazy_continuation` (a doc line that starts with "1)") and `bool_assert_comparison` in the new tests; fixed in `117be794`; then `CLIPPY os=Darwin toolchain=stable result=ok`, `UNSAFE files=38 tokens=184 result=ok`. The fix came before the suite job.
- `git diff --quiet "$(cat PD/71-base.txt)" -- Cargo.lock crates/*/Cargo.toml`: exit 0 (no new dependency).
- `python3 -I scripts/docs-check.py commands target/debug/slicefs`: `commands: ok`; `pages docs/user/commands.md`: `pages: ok`; `index`: `index: ok` (also after `11c82d5d`). No mode compares the gc codes of `docs/user/roots.md` with the help; that page has no 75 yet (see the owner questions).
- Acceptance greps: `StopReport` public fields 3; `pub fn stop(self) -> StopReport` 1; `final_failure_is_busy()` in `mount.rs` 1; `busy: bool` in `MountEnd` 1; `const END_SCHEMA: u32 = 1;` 1; `exit_code(&*e, 1)` in `cmd/mount.rs` 2; `final_commit|MountEnd` in `unmount.rs` 0; the literal-code grep of `cmd/` prints nothing (exit 1); `fn every_fail_site_passes_exit_code` 1; `fn gc_exit_code_index_step_wins_over_busy` 1; `BUSY_EXIT_HELP` in `cli.rs` 8 (the const and 7 `after_help`); lines that start with `75` in `commands.md` 8; `fn busy_exit_help_is_on_each_command_that_can_be_busy` 1.
- Plan log gates: the six Task 1 reds (count 6) and the two Task 3 reds (count 2) exit 0. The mutation gate (`M26|M31|M42` red, count 3) gives 2: M31 is equivalent (see above).

## Suite job (`71-12-suites.log`)

`71-suites.sh 71-12-suites.log 150 "-p slicefs --lib" "-p slicefs-cli"` at `efbc50cc` (all crate commits of this plan, with the review changes):

- `-p slicefs --lib`: 943 passed, 0 failed, 0 ignored (252 s). `exit=0`.
- `-p slicefs-cli`: 91 test binaries (with the doc tests), 1327 passed, 0 failed, 15 ignored (the child-process helpers and the by-hand spikes, as before). `exit=0`.
- `SUITES runs=2 failed=0`. The suite check exits 0 (no crate file changed after the run). The log paths were made `<repo>` and `<tmp>` after the run.

The first job ran at `117be794`, before the review changes: 942 + 1327 passed, 0 failed, `SUITES runs=2 failed=0`. It is kept as `71-12-suites-first-run.log` (stale for the suite check: crate files changed after it).

Earlier focused runs: `cargo test -p slicefs --lib mount::` 130 passed; `ctl::` 41 passed; `-p slicefs-cli --lib` 95 passed (Task 2), and `cli::` 54 passed (Task 3); `-p slicefs --lib rehash` 9 passed; `-p metadata --lib rehash` 22 passed.

Linux: not run in this plan (the plan does not ask for it; Plan 71-14 runs the full set).

## Flakes and issues

No flake was seen: no test failed in the suite job, the focused runs or the mutation round, except the named reds and the mutations. None of #864, #865, #866 or #867 failed, so there are no new facts for them. No new issue was needed.

## Deviations from Plan

**0. [Process] The owner rules file was missing.** The orchestrator named a scratchpad `rules.md` that did not exist. The executor followed the tooling facts of Plan 71-01, CLAUDE.md and the project memory. It did not use a `rules.txt` of another session (it belongs to another project). Commits went onto the phase branch `gsd/phase-71-busy-store`, as for Plans 71-01 to 71-11 (one executor at a time on the phase worktree; no agent branch).

**1. [Rule 2 - Missing type] `RehashError::Write` had no source.** `metadata/src/rehash/mod.rs` was not in `files_modified`. The busy put of a rehash copy is `RehashError::Write(chunk_store::Error)`, and thiserror makes a field a source only with `#[source]`, `#[from]` or the name `source`. So `is_busy_error` did not find it, and a busy rehash copy exited 1. One attribute fixes it; the text does not change. Test: `a_busy_rehash_copy_keeps_the_busy_type`; mutation X-write-source. Commit `761eb259`.

**2. [Rule 2 - Missing type] More rehash steps than the sync keep the busy type.** The plan names the sync (about 979) and the close (1020, 1030). The close sites already passed the typed error with `?`. The copy of the values (`rehash_roots`), the tar views, the commit objects and the switch commit turned their errors into text too; they now use the same `step_failed`. Commit `761eb259`.

**3. [Rule 2] `root keep` also gets `BUSY_EXIT_HELP`.** Plan 71-11 made a busy `root keep` exit 75 (its deviation 3), so its help lists 75 too. The help test checks it.

**4. [Replaced by a guard] `a_mount_start_whose_replay_gives_up_busy_returns_a_typed_busy_error`.** The guard `a_mount_start_keeps_the_typed_error_of_its_recovery` replaces the test that the plan names. A start-level busy replay needs helpers that hold both upload slots of the writer that the start opens. The REL-02 rig (`rel02_run`) and the #847 test hold a `ChunkStore` that the test opened itself, and the upload slots (`Flight`) belong to each writer. `StoreOpener::open_store` gives a `storage_engine::Store`, not the branch writer, so a wrapper of the services cannot reach it either. A start-level rig needs a new production seam; the executor did not add one. In its place the guard fails the commit after the replay of a real `start` with a store error (the rig of `a_start_whose_commit_after_the_replay_fails_keeps_the_lease_and_a_later_start_replays`) and asserts that the start error is the `RecoveryFailed` of the recovery, with the `MetaError` of the commit as its source. So the start does not turn the typed error into text (X-start-text is red). The busy part of the error is covered by the typed `recover_pending` tests and M27 of Plan 71-11; the joined start test covers the answer of a typed start error. The guard was green at its first run (commit `5e20a619`, after the code).

**5. [File placement] The two started-mount tests are in `patient_wait_tests.rs`, not in `mount.rs`.** The plan names the `mount.rs` tests and the `ReplayHook::hold_writes` rig. The rel03 rig of `patient_wait_tests.rs` (`rel03_mount`, `busy_store`, `free_at_give_up`, `destroy_on`, `read_back_replayed`, `lease_of_the_branch`) is the rig of Plan 71-09 for exactly this give-up, and the 71-09 gap test needs its open-file setup. That file was not in `files_modified`. The `mount::` verify filter does not run them; they ran by name, in the mutation round and in the suite job.

**6. [Unit form, as the plan allows] The two joined-mount tests.** The join rig of `mount.rs` (`host`, `ServeStep`) has a clock that nobody moves, and the store process opens its own writer, so a busy replay or a busy final unit of a joined root cannot be made there (the reason of deviation 4). The tests use the real `ctl::join` client and `ctl::serve_once` of the ctl test rig with the production mapping functions (`start_failure`, `end_result`, `end_failure`, `MountEnd::new`, `joined_result`). A call site that went back to `e.to_string()` in place of `start_failure(&*e)` would not be seen by them; the summary says so here.

**7. [Rule 1 - Test] The negative controls of the source check matched the plan grep.** The test strings `fail(json, "seed", &e, 1)` and `.len(), 0)` matched the acceptance grep `fail\(json, .*, [0-9]+\)[;,]`. Commit `d87d1377` changed them; the grep prints nothing now.

**8. [Rule 1 - Rig] The first run of the joined end test failed on a mount ID that is not hex** (`mid('g')`): a wrong reason. Fixed in `8984cec2` and run again for its red record.

**9. M31 is equivalent.** See the mutation table. The plan gate that counts `RESULT M31: red` cannot pass honestly.

**10. [Review] Two changes after the first suite job.** The help lines lost the flag name `--stall-limit` (`11c82d5d`), and the start guard came in (`5e20a619`). Both change crate files, so clippy and the gates ran again (ok), the first suite log is kept as `71-12-suites-first-run.log` (at `117be794`: 942 + 1327 passed, 0 failed, `SUITES runs=2 failed=0`), and the suite job ran again. The 13 mutations of round 1 did not need a new run: their lines did not change.

## Known Stubs

None. The stubs of the red commits (`8987c6c3`, `9bfc4b85`) were replaced in `e70fd325` and `761eb259`.

## Threat Flags

None new. `MountEnd.busy` is T-71-22: an additive field with `serde(default)`, the schema stays 1 (grep gate), and an old record parses as not busy (unit test and X-serde-default). No new endpoint or file. The busy text names the stall limit and no path.

## Owner questions

- (Open, not mine) A typed busy field in `StopReport` for a program that embeds SliceFS. This plan does not change `StopReport`; such a program reads the busy text in `StopReport::failure`.
- (New, small) gc: a busy collector round would lose its type at `gc_with` (`format!("gc: {e}")`), and `is_busy_error` does not walk `storage_engine::Error`. Today the collector gives no busy result, so nothing is wrong now. Do you want a guard (keep the type there) in a later plan?
- (New, docs) `docs/user/roots.md` lists the gc codes ("the same codes" says the comment of `GC_EXIT_HELP`); it has no 75 yet. Plan 71-13 (D-25 docs) is the place.

## Self-Check: PASSED

- Files: `71-12-red-exit.log`, `71-12-mutations.log`, `71-12-suites.log`, `71-12-suites-first-run.log` and the regenerated `docs/user/commands.md` exist.
- Commits `8987c6c3`, `8984cec2`, `e70fd325`, `9bfc4b85`, `761eb259`, `d87d1377`, `86b01106`, `e2161591`, `83b9b0aa`, `117be794`, `eb8e6749`, `11c82d5d`, `5e20a619`, `efbc50cc` and `651da2b5` are ancestors of HEAD (15 of 15).
- Verify gates: the six Task 1 reds and the two Task 3 reds, the suite check, the docs check and the gates of rule 7 exit 0. The mutation gate gives 2 of 3 (M31 is equivalent; deviation 9).
