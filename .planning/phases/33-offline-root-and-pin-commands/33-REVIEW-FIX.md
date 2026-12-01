---
phase: 33-offline-root-and-pin-commands
fixed_at: 2026-12-01T03:21:08Z
review_path: .planning/phases/33-offline-root-and-pin-commands/33-REVIEW.md
iteration: 1
findings_in_scope: 9
fixed: 9
skipped: 0
status: all_fixed
---

# Phase 33: Code Review Fix Report

**Fixed at:** 2026-12-01T03:21:08Z
**Source review:** `.planning/phases/33-offline-root-and-pin-commands/33-REVIEW.md`
**Iteration:** 1

The scope was set by the owner. The scope was WR-01, WR-03, the necessity finding IN-05 (as a code fix), the doc mismatches of `docs/user/roots.md`, the cheap Info items IN-06, IN-07 and IN-08, and the test gaps IN-11 (a) and (b). WR-02 goes to Phase 34. IN-01 stays as recorded (only its doc text was corrected).

**Summary:**
- Findings in scope: 9 (WR-01, WR-03, IN-05, the roots.md doc lines, IN-06, IN-07, IN-08, IN-11 a, IN-11 b)
- Fixed: 9
- Skipped: 0

## Fixed Issues

### WR-01: A ref name shadows the ID prefix that `root list` shows

**Files modified:** `crates/metadata/src/registry.rs`, `crates/slicefs-cli/tests/root_commands_tests.rs`, `docs/user/roots.md`
**Commit:** 0119f8f
**Applied fix:** `Registry::short_prefix_lens` makes a prefix longer, one digit at a time, until no name of any ref is equal to it. The rule comes from `resolve`: step 2 is an exact, case-sensitive name match, and step 1 (a full ID) comes first, so the loop stops at 32 digits. All printers (`root list`, `pin list`, `id_short`) use this function. Name before prefix (D16) and `resolve_name_before_prefix` are unchanged. Tests: `shown_prefixes_are_never_a_name` (every shown prefix resolves to its own ref, also with an accept of one kind only) and `a_name_never_shadows_a_listed_prefix` (CLI: `root delete <shown prefix>` deletes the listed ref). Both failed before the fix.

### WR-03: On a full disk, the expiry pass makes offline `gc` fail before it frees anything

**Files modified:** `crates/slicefs-cli/src/gc.rs`, `crates/slicefs-cli/tests/pin_expiry_tests.rs`, `docs/user/roots.md`
**Commit:** dacedce
**Applied fix:** In `gc_report`, the open, the pass and the finish are one step that can fail. On an error the command prints `note: expiry skipped: <error>; the GC runs with the refs that the store has`, scans again and runs the GC. The pending-log skip and the mount start are unchanged. Test `offline_gc_goes_on_when_the_expiry_pass_fails`: `<store>/roots` is a regular file, so the lock of the ended pin cannot be made. The fault fires in the `run_pass` branch; a failure inside `open_offline` takes the same error path. The test checks exit 0, the note, the pin kept with its data, the garbage freed, and the pin removed by the next `gc`. It failed before the fix (exit 1, "File exists").

### IN-05 (necessity): a bad `expires` value

**Files modified:** `crates/metadata/src/registry.rs`, `crates/slicefs-cli/src/expiry.rs`, `crates/slicefs-cli/src/roots.rs`, `crates/slicefs-cli/tests/pin_expiry_tests.rs`, `docs/user/roots.md`
**Commit:** 0fb5be8
**Applied fix:** This is a code fix, as the owner asked, not only the doc change. The changes:
- `RefEntry::decode` (and the debug assert of `encode`) checks only the layout limits. `validate` (`put_ref` and the commands) still refuses a bad value on write.
- A loaded bad value means no end time (`has_bad_expires`).
- Each expiry pass prints a note with the repair.
- `root list` shows the value in PROPS.
- `root delete` of a default branch with a bad value is refused in `decide`, before the owner-NIL commit. Without this check, it would fail half-way at the `put_ref` that clears `default`.

The unit assert that decode refuses `expires=abc` was changed on purpose to the new contract. Tests: `a_bad_stored_expires_loads_and_never_ends` (unit) and `a_bad_stored_expires_value_never_stops_the_store` (CLI with a raw `RefPut`: list, create plus commit plus rescan, gc, mount start, the refused `root set`, the `root unset` repair, and the refused default delete). The CLI test failed before the fix: the scan reported "a RefPut does not decode". A mutation of the delete check also makes it fail.

### roots.md doc mismatches ("writes nothing", exit codes)

**Files modified:** `docs/user/roots.md`
**Commit:** 62c2abb (writes-nothing lines); 0dc0a1a (exit status)
**Applied fix:** A new section, "What a refused command writes", describes the code:
- A refusal in the first check writes nothing.
- A refusal after the pass removed a ref keeps the removals, and the command commits them as usual.
- A refusal after the open (target check, registry limit, lock race) can leave one empty segment file (IN-01).

Each "writes nothing" line now points to the section. The exit-101 mismatch was a code bug: see IN-07.

### IN-06: `root --json log` leaves truncated JSON after an error

**Files modified:** `crates/slicefs-cli/src/roots.rs`, `docs/user/roots.md`
**Commit:** 28fa98f
**Applied fix:** The walk output moved to `write_log(out, …)`, a writer seam. When an error comes after the first commit, the object ends with `"pruned":null,"error":"…"`, and the command still fails with exit 1. A closed pipe adds no tail. The output still streams. Test: `json_log_is_whole_after_an_error`. It failed before the fix with "EOF while parsing".

### IN-07: `println!` panics on a closed pipe (exit 101)

**Files modified:** `crates/slicefs-cli/src/roots.rs`, `crates/slicefs-cli/src/pins.rs`, `crates/slicefs-cli/src/main.rs`, `crates/slicefs-cli/tests/root_commands_tests.rs`, `docs/user/roots.md`
**Commit:** 0dc0a1a
**Applied fix:** All stdout lines of the root and pin commands go through `print_line`, which returns the `io::Error`. `main` ends a root or pin command with exit 0 and no message when the error is `BrokenPipe`. The exit table of `roots.md` says so. Test: `a_closed_stdout_exits_0` uses a pipe whose read end is closed before the start, so the result does not depend on timing. It covers list, JSON list, pin list, log, JSON log, create and pin add. It failed before the fix with exit 101.

### IN-08: `Started` field order contradicts its comment

**Files modified:** `crates/slicefs-cli/src/mount.rs`
**Commit:** e20a2ab
**Applied fix:** `root_lock` is now declared before `lock` and `store_lock`, so an implicit drop releases the locks in the order of `stop()`. There is no test, because the drop order cannot be seen without a hook between the drops.

### IN-11 (a): no CLI test of the "not whole" refusal of `pin add <hash>`

**Files modified:** `crates/slicefs-cli/tests/pin_expiry_tests.rs`
**Commit:** b00e084
**Applied fix:** Test `pin_add_refuses_a_commit_that_is_not_whole` uses the `gc_sparing` method of `ref_race_tests.rs`: a GC roots the head and reads the old commit object. The commit object stays, and objects of `a.bin` go. `pin add <old hash>` then gives exit 1, "is not whole in the store" and the pin name, and the state is the same as before. The test covers existing code, so it passed at once. A mutation proves that it can fail: when `verify_closure` skips the tree walk, the test fails.

### IN-11 (b): no test of the pass of a root/pin command on a store with a pending log

**Files modified:** `crates/slicefs-cli/tests/pin_expiry_tests.rs`
**Commit:** b00e084
**Applied fix:** Test `a_command_removes_an_ended_pin_beside_a_pending_log` plants the pin, leaves a crash log, then runs `root create`. It checks these results:
- The pin is gone from the scan.
- The log is still there, and no old segment was deleted.
- The mount start replays `late.txt`, and the removal stays through its commit.

The test passed at once. A mutation proves that it can fail: when `Offline::finish` commits with a pending log, the test fails. The crash-log setup is now one helper, which `offline_gc_skips_the_pass_while_a_write_log_is_pending` also uses.

## Not fixed (out of scope or a design change)

| Finding | Reason |
|---|---|
| WR-02 | Deferred to Phase 34 by the owner. |
| IN-01 (code) | Kept as recorded. Only the doc claims were corrected. |
| IN-02 | A behavior change of the delete commands (exit 0 for a ref that the pass removed). Not in the fix scope. |
| IN-03 | The pass runs after the first check. A change of the order is a design change. Not in the fix scope. |
| IN-04 | The high-water reset is out of scope. |
| IN-09 | The Phase 35 lock-file race is out of scope. |
| IN-10 | The "store in use" text match is out of scope. |
| IN-11 (c) | Needs a `#[cfg(test)]` failpoint hook inside `run_delete`. This is a design change, so it was not added. |
| IN-11 (d) | Cannot be tested, as the review records. |

## Verification

All gates ran in the main checkout (`workflow.use_worktrees` is `false`; no worktree was made), on the tree of the last fix commit `b00e084`.

- `scripts/safety/clippy.sh`: clean (`result=ok`, toolchain 1.100.0; the unsafe count is unchanged). The only warnings are the known ones of `vendor/fuser` and of unused workspace dependencies, which the gate does not count.
- `cargo test --workspace`: exit 0. 2080 tests passed, 0 failed and 17 ignored, over 102 test binaries.
- `scripts/docker-linux-test/run.sh test`: exit 0. 2189 tests passed and 0 failed (the workspace and the `vendor/fuser` lib tests on Linux). The first run failed six `chunk-store` lib tests with 10 s store-wait timeouts (`StoreWaitTimeout`). That run was in parallel with the host `cargo test`, and no file of `chunk-store` changed. The second run, alone, passed.

---

_Fixed: 2026-12-01T03:21:08Z_
_Fixer: Claude (gsd-code-fixer)_
_Iteration: 1_
