---
phase: 71-release-replay-and-commit-on-a-busy-store-422
plan: 11
subsystem: slicefs-cli (exit codes), slicefs (control socket, replay, recovery)
tags: [rel-02, rel-03, q2, exit-code, ex-tempfail, control-socket, replay, busy-store, mutation]
status: complete

requires:
  - phase: 71-04
    provides: MetaError::Busy, chunk_store::test_busy_error, the busy rehash error shape
  - phase: 71-07
    provides: the typed replay retry (GiveUp::Stalled / Stopped) and the D-11 give-up texts
  - phase: 71-08
    provides: commit_retrying (a busy give-up is MetaError::Busy with the stall limit), the commit after replay as one retried unit
  - phase: 71-09
    provides: the final unit and the typed commit retry of the stress harness (the suite job runs it)
provides:
  - "slicefs::is_busy_error (doc hidden): the one walk of an error chain (MetaError::Busy or a busy chunk-store error, also inside an io::Error)"
  - "cmd::EX_TEMPFAIL (75) and cmd::exit_code(e, default); root and pin exit with it"
  - "ctl::Outcome::Busy on the control socket (\"busy\", schema 1, additive, A9); the server writes it for a request that gave up on a busy store; the client error prints the server text and has MetaError::Busy as its source"
  - "oplog::ReplayError and oplog::replay_log_typed (public, additive); replay_log, replay, replay_stream keep Result<_, String>"
  - "recover_pending keeps the replay error or the commit error as the source of its error (texts, kept log and #849 lease path unchanged)"
  - "root keep keeps the busy source of a replay that gave up"
affects: [71-12, 71-13, 71-14]

tech-stack:
  added: []
  patterns:
    - "A typed error for the CLI: a small struct with the text as Display and the cause as source(), so the text does not change and exit_code finds the busy fact"
    - "A test of a request thread that is not a clock thread: a real-time event wait until the thread waits on the clock (ManualClock::describe), advance_until an engine-side fact next to the clock read (busy_limit), then a real-time event wait for the reply or the child exit, with no clock move"

key-files:
  created:
    - crates/slicefs-cli/tests/busy_exit_codes.rs
    - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-11-red-exit.log
    - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-11-mutations.log
    - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-11-suites.log
    - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-11-suites-first-run.log
  modified:
    - crates/slicefs-cli/src/cmd/mod.rs
    - crates/slicefs-cli/src/cmd/refs.rs
    - crates/slicefs/src/lib.rs
    - crates/slicefs/src/ctl.rs
    - crates/slicefs/src/store_host.rs
    - crates/slicefs/src/oplog.rs
    - crates/slicefs/src/mount.rs
    - crates/slicefs/src/roots.rs
    - crates/slicefs/src/patient_wait_tests.rs (rig items pub(crate); root_commit maps the typed failure to text)

key-decisions:
  - "A9 settled as planned: Outcome::Busy(String) is an additive wire value, SCHEMA stays 1"
  - "The server decides busy with crate::is_busy_error on the whole error of the request, not only on MetaError::Busy of the commit: a busy chunk-store error of the expiry pass or of the tag of the same request also gives Outcome::Busy (exit 75), as exit_code would for it. The commit error keeps MetaError::Busy as its source (CommitFailed); its text stays 'commit failed: <error>'"
  - "Responder::answer keeps Result<Reply, String>; the new answer_failed takes the typed ctl::Failed of handle"
  - "Only GiveUp::Stalled gives a busy ReplayError (MetaError::busy(Some(stall_limit), None)); Stopped, ShutDown, Deadline and errors with no give-up have no source"

requirements-completed: []

duration: 260min
completed: 2026-12-28

actuals:
  tokens: 22905  # chars/4 of the crate diff fa8b0c60..HEAD (91621 chars)
  tasks: 3
  commits: 9  # measured from the ledger before the last docs commit (the suite log and this summary)
plan_head_before: fa8b0c60151b6fea06e996e700ab24753d4f0147
plan_head_after: 4ebf9275baf95b56afd6c5c9029892d847f9c066
---

# Phase 71 Plan 11: Exit code 75 for a busy root commit, the typed busy reply and the typed replay error Summary

**`slicefs root commit` exits 75 (`EX_TEMPFAIL`) when it gives up on a busy store: on a mount through the new `Outcome::Busy` reply of the control socket, and offline or at a mount start through a typed replay and recovery error. A stop by a signal is not busy and keeps its code. The texts do not change.**

## What changed

- `crates/slicefs/src/lib.rs`: `#[doc(hidden)] pub fn is_busy_error(e)`. It walks the chain with `source()`, and at each `io::Error` it also walks on from `get_ref()`. It is true at a `MetaError::Busy { .. }` or where `chunk_store::is_store_busy` is true.
- `crates/slicefs-cli/src/cmd/mod.rs`: `pub const EX_TEMPFAIL: i32 = 75;` (comment cites `sysexits.h` and owner answer Q2) and `pub fn exit_code(e, default)`: 75 when `slicefs::is_busy_error(e)`, else `default`. `fail` keeps its signature.
- `crates/slicefs-cli/src/cmd/refs.rs`: `fail(json, name, &e, exit_code(&*e, 1))`. A broken pipe still exits 0.
- `crates/slicefs/src/ctl.rs`:
  - `Outcome::Busy(String)` (`"busy"` on the wire, `SCHEMA` stays 1, doc names A9).
  - `Failed { text, busy }`: the typed error of `handle`. `Failed::of(e)` takes the text and `crate::is_busy_error(e)`. A busy failure goes out as `Outcome::Busy`, every other one as `Outcome::Error`.
  - `CommitFailed(MetaError)`: the error of `commit_retrying` in `commit`, with the same text "commit failed: <error>" and the `MetaError` as its source (the plain `format!` lost the type).
  - `Responder::answer` keeps `Result<Reply, String>` (all old callers compile). The new `Responder::answer_failed` takes the `Failed` of `handle`.
  - Client (`take_response`): `Outcome::Busy(text)` prints the notes as for `Error` and gives `BusyReply`: `Display` is the server text (it names the stall limit), `source()` is `MetaError::busy(None, None)`.
- `crates/slicefs/src/store_host.rs`: the `Op::Commit` route calls `answer_failed`. This is the one production path of `ctl::handle`.
- `crates/slicefs/src/oplog.rs`:
  - `pub struct ReplayError { text, busy: Option<MetaError> }`, with `Display` (the text) and `source()` (the busy error).
  - `pub fn replay_log_typed`. `replay_log` calls it and maps the error with `to_string()`. `replay` and `replay_stream` keep `Result<_, String>`.
  - The replay steps return `ReplayError`. `failed_text` is now `failed_error`. Only `GiveUp::Stalled` gets the source `MetaError::busy(Some(fs.stall_limit()), None)`. The texts do not change.
- `crates/slicefs/src/mount.rs`: `recover_pending` calls `replay_log_typed`. It returns `RecoveryFailed { text, source }` for a failed replay and for a failed commit after replay. The text is the same as before (the prefixes "write log replay failed: " and "commit after replay failed: ", and the `LEASE_STAYS` end). The source is the `ReplayError` or the `MetaError` of the commit. The `keep` closure of #849 runs on each error path before the return, as before. `recover_pending_log` (`mount_target.rs`), `roots::commit` offline and the mount start pass the error on with `?`, so they did not need a change.
- `crates/slicefs/src/roots.rs`: `root keep` turned the error of `recover_pending_log` into text. It now gives `Caused` (the same text, with the recovery error as its source). See deviation 3.

## Red results (`71-11-red-exit.log`)

| Part | State | Test | Red reason |
|------|-------|------|------------|
| Task 1 | plan start `fa8b0c60` + tests, `exit_code` = `todo!()`, `Outcome::Busy` stub (never written, client maps it as `Error`), real `is_busy_error` | `exit_code_of_meta_error_busy_is_75`, `exit_code_finds_busy_deep_in_a_chain`, `exit_code_of_a_stop_is_not_75`, `exit_code_of_other_errors_is_the_default` | the `todo!()` panic (accepted by the review, I8) |
| Task 1 | same | `a_busy_reply_keeps_the_text_of_the_server` | "the error has no MetaError::Busy in its chain" (the stub client gives a text error) |
| Task 1 | same | `root_commit_on_a_busy_mount_gives_a_typed_busy_reply` | "the error of the client has no MetaError::Busy in its chain ... commit failed: the store is busy: it made no progress for 7 s ...": the real give-up at 7 s, as a plain text |
| Task 2 | Task 1 commit `1ceb02e0` + the Task 2 tests | `recover_pending_gives_a_typed_busy_error_when_the_replay_gives_up` | "has no busy error in its chain": "write log replay failed: the release of inode 3 ... the store made no progress for 7s ..." |
| Task 2 | same | `recover_pending_gives_a_typed_busy_error_when_the_commit_after_replay_gives_up` | "has no busy error in its chain": "commit after replay failed: the store is busy: it made no progress for 7 s ..." |
| Task 2 | same | `recover_pending_after_a_stop_gives_no_busy_type` | passes: a guard (R3-W17). Its red record is M40 |
| Task 3 | Task 2 commit `da1ee93d` + `busy_exit_codes.rs` | `root_commit_on_a_busy_mount_exits_75` | green at its first run (it was written after the code it needs). Its red record is M23: the process exits 1 |

Each red is an assert on the cause, not a compile error, a rig panic or a clock limit. No red showed loss of acknowledged bytes, so no bug issue.

## Tests

| Test | Level | File |
|------|-------|------|
| `exit_code_of_meta_error_busy_is_75`, `exit_code_finds_busy_deep_in_a_chain`, `exit_code_of_a_stop_is_not_75`, `exit_code_of_other_errors_is_the_default` | unit | `crates/slicefs-cli/src/cmd/mod.rs` |
| `a_busy_reply_keeps_the_text_of_the_server` (wire form, text, source; a plain error reply stays not busy) | unit | `crates/slicefs/src/ctl.rs` |
| `only_a_give_up_at_the_stall_is_a_busy_replay_error` | unit | `crates/slicefs/src/oplog.rs` |
| `a_keep_whose_replay_gave_up_on_a_busy_store_keeps_the_busy_source` | unit | `crates/slicefs/src/roots.rs` |
| `root_commit_on_a_busy_mount_gives_a_typed_busy_reply` (real control socket of a started mount, `ctl::send` on its own thread) | integration | `crates/slicefs/src/mount.rs` |
| `recover_pending_gives_a_typed_busy_error_when_the_replay_gives_up`, `..._when_the_commit_after_replay_gives_up` (also #849: `LEASE_STAYS` end, the lease stays at the drop of the front, the log stays, a new start reads back) | integration | `crates/slicefs/src/mount.rs` |
| `recover_pending_after_a_stop_gives_no_busy_type` | integration (guard) | `crates/slicefs/src/mount.rs` |
| `root_commit_on_a_busy_mount_exits_75` (the real `slicefs` binary; exit 75; the error line names 7 s; no stdout) | e2e | `crates/slicefs-cli/tests/busy_exit_codes.rs` |
| The #850 lease tests (`a_failed_recovery_keeps_the_lease_at_the_drop_of_the_front`, `a_failed_commit_after_a_replay_keeps_the_lease_at_the_drop_of_the_front`, `temp_branch_tests::a_start_whose_replay_fails_keeps_the_lease`, `a_start_whose_commit_after_the_replay_fails_keeps_the_lease`), the rel02 and rel03 tests | regression | green by name, unchanged texts |

The two tests that move the clock for a thread that is not a clock thread (the e2e binary, and the lib filter of the mount test with the three `recover_pending_` tests) passed:
- 15 of 15 serial runs each before the fix of deviation 1;
- after the fix, a bounded load loop of 4 parallel workers x 10 rounds of both, 80 of 80 runs, at a machine load average of about 125.

`root commit` offline has no run through the binary. The typed `recover_pending` tests, the `?` path through `recover_pending_log` and `roots::commit`, and the source check of Plan 71-12 cover it.

## Mutations (`71-11-mutations.log`)

| Mutation | Break | Red test |
|----------|-------|----------|
| M17 | `is_busy_error` looks only for the chunk-store busy error | `exit_code_of_meta_error_busy_is_75` (its errors have no store source, so only the type tells busy) |
| M23 | `Failed::outcome` always writes `Outcome::Error` | `root_commit_on_a_busy_mount_gives_a_typed_busy_reply`, and the e2e test: "the process must exit 75": `exit Some(1)` |
| M27 | `recover_pending` turns the replay error into text again | `recover_pending_gives_a_typed_busy_error_when_the_replay_gives_up` |
| M40 | `GiveUp::Stopped` gets a busy source too | `recover_pending_after_a_stop_gives_no_busy_type` and `only_a_give_up_at_the_stall_is_a_busy_replay_error`. `exit_code_of_a_stop_is_not_75` builds the stop error of a commit, not a replay error, so it does not run the mutated code |
| M41 | the error of the commit after replay goes back to text | `recover_pending_gives_a_typed_busy_error_when_the_commit_after_replay_gives_up` |
| X-keep-text | `root keep` gives the error text as the source again | `a_keep_whose_replay_gave_up_on_a_busy_store_keeps_the_busy_source` |

Round 2: the killers of M23 changed with deviation 1, so all five numbered mutations ran again at `82824db4`, and each was red again (the e2e test: `exit Some(1)`).

No mutation was equivalent. After each revert `git diff --quiet -- <file>` exited 0. The tree is clean.

## Gates

- `cargo check --workspace --all-targets`: exit 0.
- `scripts/time-inventory.sh --gate`: exit 0 (`unmarked=0`, `unclassified=0`).
- `bash scripts/storage-inventory.sh --gate`: exit 0.
- `scripts/fault-ledger.sh --strict`: `LEDGER ok rows=22 kept=20 retired=2 pending=0`.
- `RUST_STABLE=stable scripts/safety/clippy.sh`: `CLIPPY os=Darwin toolchain=stable result=ok`, `UNSAFE files=38 tokens=184 result=ok`. After the fix of deviation 1 it found `clippy::question_mark` in the new duration parse; fixed in `a765745b`, then `result=ok` again. `cargo check --workspace --all-targets` and the time inventory gate also passed again after the fix.
- `git diff --quiet "$(cat PD/71-base.txt)" -- Cargo.lock crates/*/Cargo.toml`: exit 0 (no new dependency).
- `grep -c "const SCHEMA: u32 = 1;" crates/slicefs/src/ctl.rs` is 1; `grep -c "Busy(String)"` is 1; `grep -c "Result<ReplayStats, String>" crates/slicefs/src/oplog.rs` is 4.

## Suite job (`71-11-suites.log`)

`71-suites.sh 71-11-suites.log 150 "-p slicefs --lib" "-p slicefs-cli"` at `4ebf9275` (all crate commits of this plan, with the fix of deviation 1):

- `-p slicefs --lib`: 934 passed, 0 failed, 0 ignored (314 s). `exit=0`.
- `-p slicefs-cli`: 91 test binaries (with the doc tests), 1322 passed, 0 failed, 15 ignored (child-process helpers and the by-hand spikes, as before). `exit=0`.
- `SUITES runs=2 failed=0`. The suite check exits 0 (no crate file changed after the run). The log paths were made `<repo>`, `<target>`, `<tmp>` after the run.

The first job ran at `bf13b363`, before the fix of deviation 1. It is kept as `71-11-suites-first-run.log`: 933 + 1322 passed, 0 failed, `SUITES runs=2 failed=0`. The fix changed crate files, so that log is stale for the suite check, and the job ran again.

## Flakes and issues

No flake was seen in this plan. None of #864, #865, #866 or #867 failed in the suite job, the loops or the targeted runs, so there are no new facts for them. No new issue was needed.

## Deviations from Plan

**1. [Rule 1 - Clock race of the plan rig] A gated `advance_until` in place of one `advance_until` on the reply.** The plan moves the clock with `advance_until(.., || <the channel has a result>)` (mount test) or `|| <the child has exited>` (e2e). The reply goes through the spool files, the 200 ms real-time poll of the client and the exit of a process. None of them waits on the clock, so `advance_until` would use its whole virtual bound in a few milliseconds and panic.

The request thread `slicefs-ctl` is also not a clock thread. Between two of its waits (after a flush stall, before the pause of the retry) the clock knows nothing of it. The first version of the tests moved the clock until `busy_limit` grew, and on a loaded machine it could run past that thread to its limit (found in the review before the report, commit `82824db4`).

Both tests now do this:
  1. Before each step of `advance_until(STEP, 4 * 7 s, ..)`, the condition waits in real time (bounded) until one of two things is true. Either `slicefs-ctl` has a sleep or slice wait with a deadline after now (`waits_on_clock`, one read of `ManualClock::describe()`), or its retry gave up (`busy_limit` grew). The condition is true when `busy_limit` grew.
  2. Then they wait in real time for the reply or the child exit, with no clock move.
  3. The rig check `waits_on_clock_sees_a_sleep_of_the_named_thread_only_before_its_deadline` tests the parse.

  The start signal is not the slot-wait count or `Pause::CommitGateWait`. `busy.slot_wait` moves only at the busy end of a wait. In this rig the pre-gate sync ends each try before the gate, so `CommitGateWait` never comes (71-08).

**2. [Rule 3 - Rig] The mount test uses the rel03 rig of `patient_wait_tests.rs`.** `root_commit_on_a_busy_mount_gives_a_typed_busy_reply` is in `mount::tests`, as the plan says. It uses `rel03_mount`, `Helpers`, `fill_open_pack`, `seeded`, `rt`, `STEP` and `REL03_STALL`, the rig of 71-08 for this exact case (a root commit on a store with no progress). It does not use a new `ReplayHook::hold_writes` rig. These items are now `pub(crate)`. The test is `#[cfg(not(loom))]` because that module is. Also, the helper `root_commit` of that file now maps the typed `ctl::Failed` to text. `patient_wait_tests.rs` was not in `files_modified`. `rig()` and the g839 tests did not change.

**3. [Rule 2 - Missing type] `root keep` lost the busy type.** `roots::keep` turned the error of `recover_pending_log` into text. The plan says to change such a place in `roots.rs`. The fix (`keep_replay_failed`, `Caused`) and its unit test went in one step, so its red record is the mutation `X-keep-text`. There is no end-to-end test of `root keep` on a busy store: it needs the REL-02 rig with a temporary branch. Plan 71-12 adds the source check of all `fail(` sites. Commit `b779bf2c`.

**4. [Rule 3 - Test rig] The REL-02 rig reads the type before the text.** `Rel02Run` got a `typed` field (`is_busy_error` and the stall of the first `MetaError::Busy`), read before `to_string()`. The eight full destructure patterns of `Rel02Run` got `..`.

**5. Extra unit test:** `oplog::tests::only_a_give_up_at_the_stall_is_a_busy_replay_error`, a unit-level killer of M40. The existing unit test of the give-up text now calls `failed_error(..).to_string()`.

The e2e fallback of the plan was not needed: the real `slicefs` binary exits 75.

## Known Stubs

None.

## Threat Flags

None. `Outcome::Busy` is in the threat model (T-71-20): an additive value, the schema stays 1, and an unknown value fails the parse with a message. The busy text names the limit and no path.

## Owner questions

None new. `StopReport` and `final_failure()` do not change. The joined-mount start path (`failed(responder, e: String)` in `mount.rs`) still answers with text. Plan 71-12 changes it.

## Self-Check: PASSED

- Files: `crates/slicefs-cli/tests/busy_exit_codes.rs`, `71-11-red-exit.log`, `71-11-mutations.log` and `71-11-suites.log` exist.
- Commits `1ceb02e0`, `da1ee93d`, `1feaff19`, `b779bf2c`, `bf13b363`, `82824db4` and `a765745b` are ancestors of HEAD.
- Verify gates: the six named reds, `RESULT M17/M23/M27/M40/M41: red`, and the suite check all exit 0.
