---
phase: 68-stall-primitive-and-progress-sources
reviewed: 2026-12-24T00:00:00Z
depth: standard
files_reviewed: 23
files_reviewed_list:
  - crates/storage-engine/src/stall.rs
  - crates/storage-engine/src/lib.rs
  - crates/storage-engine/src/store.rs
  - crates/storage-engine/src/writer.rs
  - crates/storage-engine/src/conformance/model.rs
  - crates/storage-engine/tests/progress.rs
  - crates/storage-engine/tests/seal.rs
  - crates/chunk-store/src/engine.rs
  - crates/chunk-store/src/lib.rs
  - crates/slicefs/src/app.rs
  - crates/slicefs/src/opener.rs
  - crates/slicefs/src/config.rs
  - crates/slicefs/src/filesystem.rs
  - crates/slicefs/src/fuse_callbacks.rs
  - crates/slicefs/src/mount.rs
  - crates/slicefs/src/store_host.rs
  - crates/slicefs-cli/src/cli.rs
  - crates/slicefs-cli/src/cmd/mount.rs
  - crates/slicefs-cli/src/config_file.rs
  - crates/slicefs-cli/tests/store_busy_tests.rs
  - docs/user/config.md
  - docs/user/commands.md
  - docs/design/adr/0002-composition-root.md
findings:
  critical: 0
  warning: 3
  info: 3
  total: 6
  necessity: 0
status: issues_found
---

# Phase 68: Code Review Report

**Reviewed:** 2026-12-24
**Depth:** standard
**Files Reviewed:** 23
**Status:** issues_found

## Summary

I reviewed the diff from `fb684d9b` to HEAD for the 23 listed files. I did not run the tests. I traced each area named in the request:

- **Count of upload ends.** Every normal end, ok or error, passes through the one block in `Core::upload`. This holds for the inline path, the upload thread and the flush retry. `write_pack` is the only caller of the backend write. A panic reaches `Unwound::drop`, which counts once, because the panic skips the block in `upload`. One case can count twice (WR-02).
- **`Stall` boundary.** `observe` returns true at exactly `limit` and not before. Any change of the count restarts the time. The stop flag is checked before the count is read. This is correct, and the unit tests cover both sides of the boundary.
- **Stop flag of one mount.** Each mount root calls `open_store`, so each mount has its own `Store`, its own own-part and its own count. The process part is shared only inside one `App`. The own part of one mount cannot end another mount's waits.
- **Order of the stop flag.** In `signal_stop`, `stop_process` is the first statement. In `destroy`, `stop_own` is the first statement after the log line, before both drains. A `--tar` mount does not go through this `destroy` (WR-03).
- **Range 1..=66.** The check is one function, `check_stall_limit`. It runs in the clap parser, in the key table through `parse_stall_limit`, and in `ConfigBuilder::build`. The message names the bound. The derived maximum is (200 - 1) / 3 = 66, which is correct. Precedence flag > env > TOML > default holds, and the tests cover it. The mismatch refusal is wired through `store_options`.
- **Statics.** No static was added. The thread-local busy mark only moved.
- **Real sleeps in tests.** No new test uses a real sleep. The real-time waits that exist are watchdogs, and they are labelled.

There are no blockers. The main concern is that the new user text describes behavior that does not exist yet (WR-01).

## Warnings

### WR-01: User text says a wait ends after the stall limit, but no wait uses the limit yet

**File:** `docs/user/config.md:100`, `docs/user/commands.md:309`, `crates/slicefs-cli/src/cli.rs:360`
**Issue:** Phase 68 moves no wait onto `Stall`. The only reader of `stall_limit(config)` is `store_options` (`crates/slicefs/src/mount.rs:2089`). Both `--help` and `config.md` say that a wait for the store "ends with an error" when no pack upload ends for this time. That is false in this phase. A user who sets `--stall-limit 5` sees no effect. The value is still compared between mounts, so a different value on a later mount can refuse that mount. If this phase ships alone, for example in a patch release, the text is wrong.
**Fix:** Either ship the text together with the phase that moves the first wait (69-72), or say in the text that the option has no effect yet. For example: "This release reads and checks this value. No wait uses it yet." Remove that sentence in the phase that moves the first wait.

### WR-02: `Unwound::drop` counts a second time when an upload ends normally while the thread is already panicking

**File:** `crates/storage-engine/src/writer.rs:443-460` (with `Core::upload` at about line 3178)
**Issue:** `Unwound::drop` decides "this upload panicked" only with `std::thread::panicking()`. That flag is true for any unwind on the thread, not only a panic inside this upload. `ChunkStore::drop` (`crates/chunk-store/src/engine.rs:990`) calls `w.close()`. `close()` can seal and upload the last pack. If the owner of the `ChunkStore` is dropped during an unwind, an upload that ends fine increments the count in the block of `upload`. Then `Unwound::drop` runs with `panicking()` true and increments it again. The doc comment says "`Core::upload` did not reach its block, so this end counts once". That is only true when the panic came from inside the upload. The old code had the same wrong test, but its effect (clearing `busy` on a pack that is already removed) was harmless. The new increment is a visible effect: a false step of progress makes a `Stall` restart its time. The effect is small and rare, because a panic in a request thread aborts the process by the abort hook. It still breaks the rule "exactly once per upload end".
**Fix:** Make the count and the guard agree by recording that the block ran:
```rust
struct Unwound<'a> { core: &'a Core, seq: u64, background: bool, counted: Cell<bool> }
// in upload(), right after the fetch_add inside the block:
_unwound.counted.set(true);
// in Drop:
if !std::thread::panicking() || self.counted.get() { return; }
```
Add a test that runs an ok upload inside a `catch_unwind` that is already unwinding, or at least a unit test of the guard.

### WR-03: A `--tar` mount ends without setting the own stop flag

**File:** `crates/slicefs/src/mount.rs:1555-1559`, `crates/slicefs/src/tar/mount.rs:234-238`, `crates/slicefs/src/fuse_callbacks.rs:373`
**Issue:** The own part is set only in `MountedFs::destroy`. A `--tar` mount serves `TarViewFs`. Its `destroy` runs `on_destroy`, which calls only `fs.shutdown()`. So the own flag of a tar mount is never set at the end of its mount. The doc comments in `fuse_callbacks.rs` and `filesystem.rs` say the own part is "set at the entry of `destroy`" for each mount. Tar mounts are read-only, so no upload wait is lost today. But the later phases that read this flag (69-72) will find it clear for a tar mount, and the final commit that follows `shutdown` is a wait on the store. The same applies to any end of a mount that does not pass through `MountedFs::destroy`, such as `Started::stop` after a start that fails.
**Fix:** Set the flag in the shared place that every end passes through, or in the tar closure:
```rust
view.set_on_destroy(Box::new(move || {
    fs.stop_flag().stop_own();
    fs.shutdown();
}));
```
Add a test like `destroy_sets_the_stop_flag_before_the_drain` for the tar path.

## Info

### IN-01: The final commit runs with the stop flag set, and `Stall::check` lets the flag win over the time

**File:** `crates/slicefs/src/fuse_callbacks.rs:367-373`, `crates/storage-engine/src/stall.rs:57-64`
**Issue:** `destroy` sets the own flag before the drains. The final commit of the same `destroy` then runs with the flag set. `check` returns `Stopped` at once when the flag is set. If Phase 70 moves the final-commit waits onto `Stall` with this flag, each such wait ends at the first call, with no wait of up to the stall limit. A busy store would then fail the final commit at once instead of after the limit. The comment says "Phase 70 decides". This is a design risk, not a defect of this phase.
**Fix:** In Phase 70, give the final commit a `StopFlag` handle that ignores the own part, or take a copy of the flag for the final commit. Record the decision in the Phase 70 plan so it is not found late.

### IN-02: The 1..=66 bound is enforced only at the builder, and `Stall::new` accepts a zero limit

**File:** `crates/slicefs/src/mount.rs:2089`, `crates/storage-engine/src/stall.rs:38`
**Issue:** `Config` and `MountConfig` have public fields. A program that embeds SliceFS can set `config.mount.stall_limit = Some(0)` or `Some(100)` and skip `ConfigBuilder::build`. `stall_limit()` then returns that value with no check. A limit of zero makes `Stall::observe` return true on the first call, so every wait would end at once. A limit above 66 breaks `SUBMIT_WAIT > 3 x stall_limit`. The ADR 0002 path uses the builder, so this is a robustness gap only.
**Fix:** Clamp or check in `stall_limit()` (return `Result`, or `debug_assert!` plus `min`). Optionally add `debug_assert!(!limit.is_zero())` in `Stall::new`.

### IN-03: The busy-mark comment block in `chunk-store` is not next to what it describes

**File:** `crates/chunk-store/src/lib.rs:106-113`
**Issue:** The `//` comment about the busy mark sits after the closing brace of the `thread_local!` block and before `mark_store_busy`. It is a plain comment, not a doc comment, so it does not appear in the docs of the three public functions. `mark_store_busy` is `pub` production API, but its doc says tests of the retry loops use it. The accepted behavior change (the mark now also set for a busy error whose caller dropped the error) is not stated in the docs of `take_store_busy`.
**Fix:** Turn the block into doc comments on `take_store_busy`, and state there that any `timed_out` on the thread sets the mark, also when the caller later handled that error. Consider `#[doc(hidden)]` on `mark_store_busy`.

---

_Reviewed: 2026-12-24_
_Reviewer: Claude (gsd-code-reviewer)_
_Depth: standard_
