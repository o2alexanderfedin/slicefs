---
phase: 34-mount-write-log-owner-and-temporary-branches
fixed_at: 2026-12-01T12:22:06Z
review_path: .planning/phases/34-mount-write-log-owner-and-temporary-branches/34-REVIEW.md
iteration: 1
findings_in_scope: 6
fixed: 5
skipped: 1
status: partial
---

# Phase 34: Code Review Fix Report

**Fixed at:** 2026-12-01T12:22:06Z
**Source review:** .planning/phases/34-mount-write-log-owner-and-temporary-branches/34-REVIEW.md
**Iteration:** 1

**Summary:**
- Findings in scope: 6 (CR-01, WR-01, IN-01, IN-02, IN-03, IN-04; the launcher put the four info items in scope)
- Fixed: 5
- Skipped: 1 (IN-01)

The work ran in the main checkout on `feat/phase-34-mount-roots`, because
`workflow.use_worktrees` is `false`. No worktree was made.

## Fixed Issues

### CR-01: The temp-ref and rescue end times use a clock that the code knows is behind

**Status:** fixed: requires human verification (a logic change)
**Files modified:** `crates/slicefs-cli/src/mount.rs`, `crates/slicefs-cli/src/mount_target.rs`, `crates/slicefs-cli/tests/temp_branch_tests.rs`, `docs/user/roots.md`, `docs/user/limits.md`, `docs/design/write-log.md`
**Commit:** c3d3138 (code, tests, docs) and e230f65 (a docs-only follow-up: the clock condition in five more end-time sentences in `roots.md` and `write-log.md`)
**Applied fix:** This follows the owner decision.
- `start` keeps the `PassReport` of the expiry pass. When `clock_behind` is set, it does not call `sweep_temp_refs`.
- `rescue_detached_head` uses the same test as the pass (`now.secs < registry.high_water()`). When the clock is behind, the rescue ref gets no `expires`.
- `rescue_note` takes `Option<u64>`. With `None` it prints:
  `note: the head commit <hash> was named by no ref; it is kept as temporary branch <id> with no end time, because the clock is behind; the next writable mount with a clock that is not behind gives it an end time 24 h after its start; keep it with: slicefs root set <store> <id> kind branch`
- The rescue ref is not the owner after the switch, and no process holds its lock. So the sweep of a later start with a good clock gives it the full 24 h.
- `kept_note` did not change. Its "the next writable mount gives ..." clause has an exception now, which is in the docs.

**Tests (failing first):**
- `a_clock_behind_gives_no_end_time_to_a_left_temp_ref` (an orphan temp ref).
- `a_clock_behind_gives_the_rescue_ref_no_end_time` (a detached head).

Each test raises the high-water time with a pass at now + 3 days and commits. Then it does a writable start and an unmount. It asserts that there is no `expires`, and that a pass at now + 3 days + 1 keeps the ref.

Before the fix, both tests failed with `left: Some(<now + 86400>)`, `right: None`. The unit test `rescue_note_text` now also checks the text with no end time.

### WR-01: A failed final commit counts as a clean unmount

**Status:** fixed: requires human verification (a logic change)
**Files modified:** `crates/slicefs-cli/src/filesystem.rs`, `crates/slicefs-cli/src/mount.rs`, `crates/slicefs-cli/src/mount_target.rs`, `crates/slicefs-cli/tests/temp_branch_tests.rs`, `docs/user/roots.md`, `docs/design/write-log.md`
**Commit:** 4061da3
**Applied fix:**
- `SliceFsFilesystem` has a new `final_commit_ok: AtomicBool`. `shutdown()` stores the result of `test_destroy` in it, and `final_commit_ok()` reads it.
- `Started::stop` passes `shut_down` and `committed` to `finish_temp`.
- `remove_temp` keeps the ref with the cause `the final commit failed` when the shutdown ran but its commit failed.
- The comment on `a_temp_mount_that_did_not_shut_down_keeps_its_ref` ("the shutdown flag decides") is now correct.

**Test (failing first):** `a_failed_final_commit_keeps_the_temp_ref`. It runs a `no-wal` temp mount with one write. Then `test_fail_next_commit_at(CommitFault::AfterApply)` makes the final commit fail, and `shutdown()` returns false. The test asserts `TempEnd::Kept`, and that the temp ref still owns the head. Before the fix, the result was `Some(Removed { .. })`.

**Not changed:** `run_mount` still exits 0 after a failed final commit. The review did not ask for this change. `roots.md` now says so.

### IN-02: `--hash` is recorded before some refusals

**Files modified:** `docs/user/roots.md`
**Commit:** 8afac05
**Applied fix:** The docs part of the fix only. The exception sentence after "A refused mount writes nothing" now says:
- the replay also records `--hash`, so a refused mount with `--hash` and a write log can change the hash of the store;
- on a damaged store, a refusal can also come after the record of `--hash`. The example text comes from `mount.rs:328` and `mount_target.rs:262`: `the commit <hash> of ref <id> cannot be read: <error>`.

The optional code reorder (read the target commit before `open_node_store`, and run `select_hash` after `load_read_only_at`) was not made. The launcher asked for a docs fix only.

### IN-03: The recovery error `sync after replay failed: <error>` is not in the docs

**Files modified:** `docs/user/roots.md`
**Commit:** 8fe3011
**Applied fix:** A third recovery message now follows the list of two, with the text from `mount_target.rs:233`: `sync after replay failed: <error>`. One sentence says that the replayed state can then already be committed, and the log can already be cut.

### IN-04: `roots-smoke.sh` leaves the daemon running on an early exit, and the tag check does not check the tree

**Files modified:** `scripts/docker-linux-test/roots-smoke.sh`
**Commit:** da9d159
**Applied fix:**
- `MP=` at the start, and an EXIT trap:
  `trap '[ -n "$MP" ] && kill -9 $MP 2>/dev/null; umount -l $R/mnt 2>/dev/null' EXIT`
- `unmount_wait` clears `MP` after the daemon exits, so the trap never stops a PID that the system gave to a new process.
- The new step `tag-no-file 5 test ! -e $R/mnt/new.txt` comes before the unmount of the tag mount.

A local bash check (a `sleep` as the fake daemon, no mount) showed two results. On `exit 1`, the trap stops the process. On a clean exit, the trap keeps the exit status 0.

## Skipped Issues

### IN-01: The root lock of the mounted ref is taken after the switch, the temp ref and the rescue are written

**File:** `crates/slicefs-cli/src/mount.rs:858-873` vs `803-819`
**Reason:** It is not a small, safe reorder. The change would have these effects:
- The lock would move into the `ReadWrite` arm, before the rescue. The read-only arms keep the lock where it is now. So the lock is taken in two places, and the drop order on each error path changes.
- A temp mount knows its ref ID only after `make_temp_ref`. So the rescue `RefPut` and the temp `RefPut` would still come before the lock. The reorder fixes only part of the finding.
- A start that is refused later would leave a `roots/<id>.lock` file.

No test can reach the path today: the exclusive store lock blocks every other holder. The launcher rule says "fix only if it is a small, safe reorder; otherwise record it as skipped". The review alternative (a comment that ties the order to #92) is also not done. Phase 35 (`ctl/` commands on a mounted store) must take this point again.
**Original issue:** The refusal `ref <id> is mounted by another process; unmount it first` comes after the rescue `RefPut`, the temp `RefPut` and `switch_head` are durable. This cannot occur today, but Phase 35 can make it possible.

## Verification

All gates ran on the tree at `da9d159`. The commit `e230f65` after it changes only two docs (`roots.md`, `write-log.md`), and no test reads them, so the gate results stand. The host gates ran in the main checkout. The Docker gates ran in the container of `scripts/docker-linux-test/run.sh`.

- `scripts/safety/clippy.sh`: `target/34-fix-gate-clippy.log`, `EXIT=0` (`CLIPPY ... result=ok`, `UNSAFE files=36 tokens=163 result=ok`).
- Host `cargo test --workspace`: `target/34-fix-gate-workspace.log`, `EXIT=0`, 104 `test result: ok`, 0 `FAILED`.
- Docker `run.sh roots-smoke`: `target/34-fix-roots-smoke.log`, `EXIT=0`. All steps are ok, also the new `tag-no-file`.
- Docker `run.sh test`: `target/34-fix-gate-docker.log`, `EXIT=0`, 105 `test result: ok`, 0 `FAILED`.
- `shutdown()` has one production caller (`destroy` in `fuse_callbacks.rs`), so `final_commit_ok` holds the result of that one final commit.
- No test covers "a later mount with a good clock gives the full 24 h" from start to end, because `start` has no clock input. The sweep tests (`orphan_temp_gets_a_ttl` and others) cover that mechanism.
- Targeted runs: `--test temp_branch_tests` gives 21 passed, and `--lib mount` gives 75 passed.
- The doc lines added by these fixes have no "-ing" words (checked with grep). Each quoted message matches a string literal in `crates/slicefs-cli/src`.

## Doc changes

**`docs/user/roots.md`:**
- "A head that no ref names": the clock-behind rule and the new note text, quoted.
- "At the unmount": the final-commit cause `the final commit failed`. With `no-wal`, or with `flush-on-fsync` or `periodic` and a log buffer that was not written out, the last writes are lost, and the exit status is 0.
- "The end time of a temp ref that a mount left": a mount whose clock is behind gives no end times.
- "At mount start and in `gc`": the same rule.
- "When the clock is behind": the effect on temp refs.
- "After a crash": the clock condition.
- The IN-02 exception sentence and the IN-03 third message.

**`docs/user/limits.md`:** the 24 h starts at the next writable mount whose clock is not behind.

**`docs/design/write-log.md`:**
- The rescue with no `expires` when the clock is behind.
- Step 9: no sweep on `clock_behind`, and why `max(now, high_water)` is not a correct base.
- `final_commit_ok` in the stop of a temp mount.
- The three new test names.

---

_Fixed: 2026-12-01T12:22:06Z_
_Fixer: Claude (gsd-code-fixer)_
_Iteration: 1_
