---
phase: 68-stall-primitive-and-progress-sources
fixed_at: 2026-12-24T00:00:00Z
review_path: .planning/phases/68-stall-primitive-and-progress-sources/68-REVIEW.md
iteration: 1
findings_in_scope: 4
fixed: 4
skipped: 0
status: all_fixed
---

# Phase 68: Code Review Fix Report

**Fixed at:** 2026-12-24
**Source review:** .planning/phases/68-stall-primitive-and-progress-sources/68-REVIEW.md
**Iteration:** 1

**Summary:**
- Findings in scope: 4 (WR-01, WR-02, WR-03, IN-03)
- Fixed: 4
- Skipped: 0
- Not changed by decision: 2 (IN-01, IN-02)

Fixes were made in the main working tree on branch `gsd/phase-68-stall`
(no worktree, as the owner asked). The tests ran in the same tree.

## Fixed Issues

### WR-01: User text said a wait ends after the stall limit, but no wait uses the limit yet

**Status:** fixed
**Files modified:** `crates/slicefs-cli/src/cli.rs`, `docs/user/commands.md`, `docs/user/config.md`
**Commit:** 54db3b6c, 9f5dbaf7 (shorter wording)
**Follow-up:** remove the "no wait uses it yet" sentence in the phase that moves the first wait (69-72), in `cli.rs`, `config.md` and `commands.md`.
**Applied fix:** The `--help` text of `--stall-limit`, `docs/user/config.md` and `docs/user/commands.md`
now say: the value is checked (1 to 66, default 60), it is an option of the whole store (a later mount
with another value is refused), and in this release no wait uses it. A later release uses it as the time
with no store progress after which a wait ends with an error. `commands.md` was regenerated with
`python3 -I scripts/docs-check.py commands --write target/debug/slicefs`. The `commands` check and the
`pages` check for both pages pass.

### WR-02: `Unwound::drop` counted a second time inside an unrelated unwind

**Status:** fixed: requires human verification (a logic fix; the reviewer's fix applied as written)
**Files modified:** `crates/storage-engine/src/writer.rs`, `crates/storage-engine/tests/progress.rs`
**Commit:** b17a5580
**Applied fix:** `Unwound` has a `counted: Cell<bool>` flag. `Core::upload` sets it right after the
normal `fetch_add`. `Unwound::drop` returns when the thread is not panicking or when `counted` is set,
so each upload end counts once.
**Test:** `an_upload_end_inside_an_unwind_counts_once` (in `tests/progress.rs`). A guard flushes the
writer in its `drop` while a `panic!` unwinds inside `catch_unwind`. The flush uploads one pack
normally. The test checks one new pack and a count of `before + 1`. I ran it against the old code
(`!panicking()` only): it fails with `left: 2, right: 1`. It uses no real sleep and no clock; the
upload runs on the calling thread (default tuning, no background upload), so the unwind is on the
same thread as the upload.

### WR-03: A `--tar` mount ended without setting the own stop flag

**Status:** fixed
**Files modified:** `crates/slicefs/src/mount.rs`
**Commit:** 23dd2533, 69cacf81 (test name)
**Applied fix:** The closure that `set_on_destroy` gets is now the function `tar_destroy_hook(fs)`.
It calls `fs.stop_flag().stop_own()` first, then `fs.shutdown()`. `TarViewFs::destroy` runs this hook
at entry, so the own flag is set before the shutdown, as in `MountedFs::destroy`.
**Test:** `mount::tests::the_end_of_a_tar_mount_sets_the_own_stop_flag` runs the
hook on a real file system and checks: flag clear before, own flag set and file system shut down
after (the order holds by the two lines of the hook), process part still clear. A full `TarViewFs` needs a store with a tar view commit and a FUSE
session; the hook holds all the changed code, so the test calls the hook.
Note: the review also names "any end of a mount that does not pass through `MountedFs::destroy`,
such as `Started::stop` after a start that fails". That case was not in the scope that the owner
gave, and it is not changed here.

### IN-03: The busy-mark comment block in `chunk-store` was not next to what it describes

**Status:** fixed
**Files modified:** `crates/chunk-store/src/lib.rs`
**Commit:** 46566fc8, a551cbf0 (removed a claim about waits that was not checked)
**Applied fix:** The plain `//` block is removed. Its text is now in the doc comments of
`mark_store_busy`, `clear_store_busy` and `take_store_busy`. The doc of `take_store_busy` states the
accepted effect: each `timed_out` on the thread sets the mark, also when the code that got the error
handled it, so an error that was not marked before is now seen as busy by the existing retries,
within their own limits. Only comments changed. `#[doc(hidden)]` on `mark_store_busy` was not added
(it is optional in the review, and the function is `pub` API).

## Not changed (by decision)

### IN-01: The final commit runs with the stop flag set

**Status:** not changed. This is deferred to Phase 70 in CONTEXT: Phase 70 decides how the final
commit uses the flag (a handle that ignores the own part, or a copy of the flag). No code in
Phase 68 reads the flag in a wait, so there is no effect now.

### IN-02: The 1..=66 bound is enforced only at the builder

**Status:** not changed. This is accepted: all public entry points go through the one check
(`check_stall_limit`). The builder is the path of the composition root (ADR 0002).

## Verification

Where it ran: the main checkout `/Users/alexanderfedin/projects/slicefs`, branch
`gsd/phase-68-stall`. See the section "Test results" below.

## Test results

| Command | Result |
|---|---|
| `cargo test -p storage-engine` | exit 0, all 46 result lines ok, 0 failed (includes the new `an_upload_end_inside_an_unwind_counts_once`) |
| `cargo test -p chunk-store --lib` | 79 passed, 0 failed |
| `cargo test -p slicefs --lib` | 741 passed, 0 failed (includes the new tar test) |
| `cargo test -p slicefs-cli --lib` | 87 passed, 0 failed |
| `cargo test -p slicefs-cli --test store_busy_tests` | 10 passed, 0 failed |
| `scripts/time-inventory.sh --gate` | exit 0 |
| `RUST_STABLE=1.100.0 scripts/safety/clippy.sh` | exit 0 |
| `docs-check.py commands` and `pages docs/user/config.md docs/user/commands.md` | ok |

The storage-engine run was made after the WR-02 commit and before the three small follow-up
commits (text, doc comment and test name only). Those touch other crates and are covered by the
later runs.

---

_Fixed: 2026-12-24_
_Fixer: Claude (gsd-code-fixer)_
_Iteration: 1_
