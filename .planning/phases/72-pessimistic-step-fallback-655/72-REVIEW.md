---
phase: 72-pessimistic-step-fallback-655
reviewed: 2026-12-30T09:30:33Z
depth: deep
files_reviewed: 23
files_reviewed_list:
  - crates/slicefs-cli/src/cli.rs
  - crates/slicefs-cli/src/cmd/mount.rs
  - crates/slicefs-cli/src/config_file.rs
  - crates/slicefs-cli/tests/config_file_tests.rs
  - crates/slicefs-cli/tests/lock_free_io.rs
  - crates/slicefs-cli/tests/step_fallback.rs
  - crates/slicefs-cli/tests/stress_harness.rs
  - crates/slicefs/src/app.rs
  - crates/slicefs/src/config.rs
  - crates/slicefs/src/filesystem.rs
  - crates/slicefs/src/handlers.rs
  - crates/slicefs/src/lib.rs
  - crates/slicefs/src/mount.rs
  - crates/slicefs/src/mount_target.rs
  - crates/slicefs/src/patient_wait_tests.rs
  - crates/slicefs/src/stats.rs
  - crates/slicefs/src/step_policy.rs
  - crates/slicefs/src/store_host.rs
  - crates/storage-engine/src/busy.rs
  - docs/releases/whats-new.md
  - docs/user/README.md
  - docs/user/commands.md
  - docs/user/config.md
findings:
  critical: 1
  warning: 4
  info: 6
  total: 11
  necessity: 1
status: issues_found
---

# Phase 72: Code Review Report

**Reviewed:** 2026-12-30T09:30:33Z
**Depth:** deep
**Files Reviewed:** 23
**Status:** issues_found

## Summary

Scope: every non-`.planning` file in `git diff 6bec6f9e...c48e2ed2`. I checked the four fallback sites against the old code (`git show 6bec6f9e:crates/slicefs/src/filesystem.rs`), the lock ranks (`chunk-store/src/sync.rs`), the stripe and cell lock sites, the flusher, the commit cut, the config, flag, variable and TOML parsing, the store-wide option check, and the tests.

The core design holds:
- The locked steps are rank-legal: Gate 1, then Cell 4, then Short 5, Apply 6 and Store 7.
- I found no lock cycle. The commit cut runs under the exclusive gate, and a request holds the gate shared for its whole callback, so no cut runs while a request holds a fallback.
- `CellGuard` gives the cell lock back on every path through RAII. Every locked branch either publishes, returns an error, or calls `wait_step` (which unlocks the cell). After `published()` the next turn is optimistic again, so no locked branch can loop while it holds the cell.
- `off` keeps the old EIO-at-16 rule and the old `step_tries` count. The only difference is a 16th drop caused by a retire in `drain_lined_up` (IN-02).
- Each counter moves exactly once per event: one per drop, one per locked step, and `step_tries` only in `off`.
- No globals: the policy goes from `App` to `set_step_policy`. Every writable production file system gets it: `start_in` (`mount.rs:1455`) and `recovery_fs` (`mount.rs:294`). `follow.rs:241` is read-only, and every other `SliceFsFilesystem::new` call is in a `#[cfg(test)]` module.
- Per-file memory stays bounded: a locked step does the same bounded copy as an unlocked one.
- The tests are not tautological. Each site has 15/16/17/1000 cases that check the end state (pending drained, cost under the cap, exact counter deltas). The real-fsync tests say openly that their errno part is a control. The spikes use the manual clock with bounded real-time watchdogs.

Concerns:
1. **CR-01.** The new locked twins copy two read paths that turn a store read error into "size 0" or "no content". The result is silent data loss, not an honest errno. The bug exists already in the unlocked twins. This phase adds three more call sites and claims SC1 ("a real store error still gives its honest errno"). That claim is not true for these steps.
2. **WR-01.** "Other files do not wait" (docs and SC4) is false through the namespace stripes. A chmod, utimens or xattr change of file A during A's locked step holds `stripe(A)`, and open, close, create and unlink of unrelated inodes in that stripe then wait for A's store I/O.
3. **WR-02.** The store-wide `--step-fallback` check reports the config key, not the policy that the host actually runs.
4. **WR-03.** `Config` gets a new public field, which breaks struct literals in embedding programs. The release notes do not say so.
5. **IN-06.** A stop signal does not end a wait on the cell lock behind a locked step. The research accepts this, but no test covers it.

## Public API changes

| Item | Kind | Breaks embedders? |
|---|---|---|
| `pub mod step_policy` with `STEP_TRIES` (was private), `STEP_FALLBACK_AFTER_DEFAULT`, `StepDecision`, `StepPolicy`, `Off`, `After(pub u32)`, `policy_of` | new | No. But `StepDecision` is not `#[non_exhaustive]` and `After.0` is public (IN-03). |
| `Config.write: WriteConfig` | new pub field on a type released in v2.9.2 (all fields pub, no `#[non_exhaustive]`) | **Yes**, for a struct literal or an exhaustive destructure (WR-03) |
| `WriteConfig`, `StepFallback` (+ `Display`) | new, re-exported from the crate root | No |
| `ConfigBuilder::write_step_fallback`, `config::check_step_fallback`, `config::STEP_FALLBACK_DEFAULT` | new | No |
| `AppBuilder::step_policy` | new | No |
| `HostPlaces::step_policy` | new provided trait method | No (it has a default body) |
| `SliceFsFilesystem::set_step_policy` | new | No |
| `SliceFsFilesystem::new` default behavior | changed: `After(3)` in place of the EIO-at-16 rule | Behavior only; the release note names it |
| `SliceFsFilesystem::steps_line` | two fields added at the end | No (the scripts copy the line; `mt-linux.sh:69` and `pool-bench.sh:169` only print it) |
| `BusyCounters`, `BusySnapshot` (`steps_dropped`, `step_fallbacks`) | new fields | No: `busy.rs` does not exist at `v2.9.2` |
| `stats::LiveStats` flat keys | new fields | No: not in `v2.9.2`; `#[serde(default)]` |
| CLI `--step-fallback`, `SLICEFS_WRITE_STEP_FALLBACK`, `[write] step_fallback` | new | No |

## Critical Issues

### CR-01: A store read error becomes "empty file" in the locked twins (pre-existing, copied into the locked twins): silent data loss, not an honest errno

**File:** `crates/slicefs/src/filesystem.rs:4381`, `:4435`, `:5659`; `:3390` (reached through `to_overlay_fallback`); `:3285-3288` (`has_content`)
**Issue:** The locked paths that this phase adds call two helpers that swallow store errors:
- The locked append size read is `self.meta.get_inode(ino).map_or(0, |m| m.size)` (4381). A failed inode read gives offset 0.
- `has_content` (3285) is `get_inode(..).is_ok_and(|m| m.size > 0) && get_manifest(..).is_ok_and(|m| !m.is_empty())`. A failed read gives "no content".
- `get_inode` goes to `load_meta` (`metadata/src/store.rs:905-911`), and `get_manifest` goes to `load_manifest` (`store.rs:1854-1856`). Both read tree nodes from the store on a cold node cache, so a transient S3 or disk read error reaches these helpers. The code base already models this case: `DictMetadataStore::test_fail_inode_reads` (`store.rs:1098`), added for #847.

Failure scenarios (a file with committed content of 64 KiB, opened again; the node cache is cold; one inode-tree read fails):
1. `O_APPEND` write of 4 KiB with the policy at `Locked`. The size read gives 0, so the write goes to offset 0. The next `has_content` read succeeds, the write switches to an overlay, and bytes 0..4096 are overwritten. The append is lost and the old data is corrupted. With two failed reads, `fresh = !has_content = true`, and the file streams from scratch. After the release the file holds only the 4 KiB.
2. A random write: the locked switch (`to_overlay_fallback` → `overlay_base`). At 3390 `None if self.has_content(ino)` is false, so the base is `(None, 0)`. Phase C then installs the empty manifest digest (`base.is_none()`), and the committed content is gone.
3. `setattr_size_open` (5659), when it extends a fresh stream: `!has` is true, so `extend` takes the stream path and keeps a file with no base.

The unlocked twins (`g.run_step(|| ...)` at 4383, 4437, 5661) have the same bug. It is older than Phase 72. But this phase copied it into three new call sites, and SC1 and `docs/user/config.md` now say "A real error keeps its errno". The SC1 test (`step_fallback_locked_steps_keep_the_errno_of_a_store_error`, `patient_wait_tests.rs`) passes only because the inode and the manifest node are still cached when `fail_reads` is on, so `has_content` is never reached with a read error.
**Fix:** Make both reads fallible and give the errno back, as #847 did for the replay:
```rust
/// Ok(true) if the committed file has bytes; a store read error is an errno.
fn has_content(&self, ino: u64) -> Result<bool, i32> {
    let size = match self.meta.get_inode(ino) {
        Ok(m) => m.size,
        Err(MetaError::NotFound(_)) => return Ok(false),
        Err(e) => return Err(meta_error_to_errno(&e)),
    };
    if size == 0 { return Ok(false); }
    match self.meta.get_manifest(ino) {
        Ok(m) => Ok(!m.is_empty()),
        Err(MetaError::NotFound(_)) => Ok(false),
        Err(_) => Err(libc::EIO),
    }
}
// write_in_cell append read (both twins):
let size = self.meta.get_inode(ino).map(|m| m.size).map_err(|e| meta_error_to_errno(&e))?;
```
Add a red test for each twin with `test_fail_inode_reads(ino, 1)` and `(ino, 2)` on a cold cache (an append, a random write, and a size extend of a reopened file). Each must give `EIO` and leave the file as it was. Per the owner rule "possible bug: act now", open a separate bug issue for the unlocked twins if this is not fixed in Phase 72.

## Warnings

### WR-01: A locked step of file A blocks unrelated files through the namespace stripe ("Other files do not wait" is false)

**File:** `crates/slicefs/src/filesystem.rs:4079-4085` (`with_inode_locked`); callers `setxattr_logged` (6695), `removexattr_logged` (6723), the fields part of setattr (6801); stripe users `open` (6542), `uncount` (3198), `new_entry` (4189), `lock_namespace` (4110)
**Issue:** `with_inode_locked` takes `stripe(ino)` (one of 256 stripes, `locks.rs:23-28`) and then blocks in `lock_cell`. Before this phase the cell of an open file was held only for memory-only phases. Now a locked fallback step holds it across store I/O: a stream push, `overlay_base`, the splice of `rebase_step_counted`, and `prepare_manifest`. The step is bounded only by the slot stall (`mount.stall_limit`, 60 s by default) or the 10 s hand-back.

Scenario:
- Thread 1 writes A and falls back. Its step waits for an upload slot.
- Thread 2 runs `touch A`, `chmod A`, or a macOS xattr write on A. It holds `stripe(A)` and waits for cell A.
- Thread 3 runs `open()` or `close()` of file B with `stripe(B) == stripe(A)`, or a create or unlink in a directory D with `stripe(D) == stripe(A)`. It blocks on that stripe until thread 1's step ends.

So the wait spreads to 1/256 of all inodes and directories. This contradicts the module rule in `locks.rs:12-14` ("a stripe ... is never held across content I/O"), the docs ("Other files do not wait": `config.md`, `commands.md`, `--help`, `whats-new.md`) and SC4. Spike (b) checks only a read of B, which takes no stripe. The research (72-RESEARCH.md, line 67 and line 212) lists the readers, fsync, flusher and release of the same file, but not this path.
**Fix:** Do not hold a stripe while you wait for a cell that may be in a locked step. For example, in `with_inode_locked`: `try_lock` the cell under the stripe. If the cell is held, drop the stripe, lock and unlock the cell with no stripe held (or wait on a per-cell "fallback running" flag), then take the stripe and the cell again in order. Add a test: A is parked in a locked step (the push hook, as in spike b), a chmod of A is in flight, and an `open` of an inode in the same stripe must end at once. If you choose to keep the behavior instead, say in the docs that it is a cost.

### WR-02: The store-wide `--step-fallback` check compares the config key, not the policy that the host runs

**File:** `crates/slicefs/src/mount.rs:921`, `:2146-2148`; `crates/slicefs/src/app.rs:530-532`
**Issue:** `store_options` reports `step_fallback(c)`, which reads `c.write.step_fallback` or the default 3. But `AppBuilder::build` lets an injected policy win over the key, and `start_in` installs `app.step_policy()` (`mount.rs:1456`). Example: an embedding program builds the host with `.step_policy(Arc::new(Off))` and the default config. The host then reports `--step-fallback: 3` while it runs `Off`:
- A CLI join with `--step-fallback off` is refused with "the store process has 3, this mount has off", which is wrong.
- A join with `--step-fallback 3` is accepted, but it gets `Off`.

The store-wide check exists so that a join gets the value it asks for, and here it does not.
**Fix:** Let the option come from the policy object. For example, add `fn describe(&self) -> Option<String>` to `StepPolicy` (`Off` → `off`, `After(k)` → `k`, a custom policy → `None` = "custom"). Make `store_options` show the host's effective policy, and refuse any given value when the host runs a custom one. Or, at least, report "injected" and refuse joins that give the flag.

### WR-03: The new public field `Config.write` breaks embedders' struct literals, and the release notes do not name it

**File:** `crates/slicefs/src/config.rs:18`; `docs/releases/whats-new.md` (section "Changes for programs that embed SliceFS")
**Issue:** At `v2.9.2`, `Config` is `pub struct Config { pub host, pub s3, pub mount, pub gc }`, with `#[derive(Default)]` and no `#[non_exhaustive]` (`git show v2.9.2:crates/slicefs/src/config.rs`). An embedding program that writes `Config { host, s3, mount, gc }` or `let Config { host, s3, mount, gc } = c;` no longer compiles after this change. `whats-new.md` calls the release "a patch release". Its embedder section names the `Tuning::slot_wait` break and `AppBuilder::step_policy`, but not this break.
**Fix:** Add a line to the embedder section: "`Config` has a new field `write` (`WriteConfig`). A struct literal of `Config` needs `write: Default::default()` or `..Default::default()`; an exhaustive pattern needs `write` or `..`." Also mark the enums that are new in this phase `#[non_exhaustive]` now, while it costs nothing (`StepFallback`, `StepDecision`), so the next variant does not repeat this break. Do not put it on `WriteConfig`: on a struct it also stops `..Default::default()` in another crate, and the sibling config structs do not have it.

### WR-04: Impossible-state guard — `g.stepping.is_some()` before each locked stream step

**File:** `crates/slicefs/src/filesystem.rs:4464`, `:4495`, `:4537` (write_in_cell gap, in-order and switch), `:3552` (`drain_lined_up`)
**Category:** necessity
**Issue:** The state cannot occur:
- In `write_in_cell`, a streaming turn first runs `if streaming && g.stepping.is_some() { g.wait_step()?; continue; }` (top of the loop). In a `Locked` turn nothing between that wait and these branches unlocks the cell: the append read and `has_content` are the locked twins.
- In `drain_lined_up`, the cell is held from the publish of the caller's step. `run_step` clears its token before it returns with the cell locked again.
- No other holder can set a token while the cell is held: stream writers, `setattr_size_open`, `rebase_cell` and `flush_step` all check the token or wait under the cell lock.

So `wait_step(); continue` never runs. `to_overlay_in` already has `debug_assert!(g.stepping.is_none())` for the same invariant.
**Fix:** Replace the four runtime branches with `debug_assert!(g.stepping.is_none(), "...")`, as `to_overlay_in` does, or keep them and note the invariant. This is a scope decision, not a defect.

## Info

### IN-01: The one flusher thread waits behind a locked step of A

**File:** `crates/slicefs/src/filesystem.rs:4865-4872`
**Issue:** `flush_step` takes the gate shared and then makes a blocking `lock_cell`. Before this phase it saw the token of an unlocked step and returned `Skipped`. Now it waits on the mutex for the whole locked step, so no other file is flushed meanwhile. The research accepts this (72-RESEARCH.md line 206: throttled writers end at `THROTTLE_WAIT`, 200 ms, and pay themselves). The docs line "Other files do not wait" still says too much.
**Fix:** In `flush_step`, use `cell.state.try_lock()` and return `FlushStep::Skipped` when the cell is held (the next pass tries again). Or change the docs to "other files can wait up to 200 ms for the flusher".

### IN-02: `off` in `drain_lined_up` differs from the old rule when the 16th drop is a retire

**File:** `crates/slicefs/src/filesystem.rs:3537-3545`
**Issue:** The old code returned EIO and counted `step_tries` right at the 16th drop. The new code checks `g.retired` first at the top of the next turn and returns `Ok(())` with no `step_tries`. The result is not visible (`write_in_cell` only prints the drain error), but `step_tries` can now be 1 lower than before. The doc says `off` "keeps the old behavior exactly".
**Fix:** Accept it and note it, or check `GiveUp` before `retired` in `drain_lined_up`.

### IN-03: The 0 refusal can be bypassed, so `After(0)` gives "always locked"

**File:** `crates/slicefs/src/step_policy.rs:60`; `crates/slicefs/src/app.rs:530-532`
**Issue:** `After(pub u32)` and the public `Config.write.step_fallback` field let a program build `After(0)` without `check_step_fallback`. `AppBuilder::build` does not check it again. `After(0).decide(0)` is `Locked`, so every step holds the cell across its I/O. That is safe, but the documented rule says 0 is refused.
**Fix:** Call `check_step_fallback` in `AppBuilder::build` (and return the `ConfigError`). Make `After`'s field private and add `After::new(k: NonZeroU32)`. It is new API, so the change is free now.

### IN-04: One locked turn can hold the cell across up to three store reads or writes

**File:** `crates/slicefs/src/filesystem.rs:4376-4382`, `:4432-4436`, then `:4499-4501`
**Issue:** The read-only locked steps (the append size read and `has_content`) do not call `published()`. So in the same turn, and in the same cell hold, the stream step also runs locked, and the hold covers three store operations (and counts three `step_fallbacks`). The doc of `CellState::stepping` and the stats docs say "that one step". The bound is still small (two metadata reads and one push).
**Fix:** Say it in the docs ("a fallback can lock the file for the reads of one write and its step"). Or merge the two reads into one locked read.

### IN-05: The trait doc of `HostPlaces::step_policy` describes the `App` implementation, not the default body

**File:** `crates/slicefs/src/app.rs:84-91`
**Issue:** The doc says "the policy that `AppBuilder::step_policy` gives, else the policy of `write.step_fallback` of the config". The provided body returns `policy_of(STEP_FALLBACK_DEFAULT)` and reads no config. Another implementer of `HostPlaces` gets `After(3)` whatever its config says.
**Fix:** Change the doc to "Default: `After(3)`. `App` returns the injected policy or the policy of `write.step_fallback`."

### IN-06: A stop does not end a wait on the cell lock behind a locked step

**File:** `crates/slicefs/src/filesystem.rs:2319-2324` (`lock_cell`), `:812-853` (`wait_step`)
**Issue:** A request that waits for the token of an unlocked step (`wait_step`) ends at once when the stop flag of the store is set. A request that waits in `lock_cell` behind a locked step has no stop flag and no deadline. The holder's slot wait does not read the stop flag either (`docs/user/config.md`). So after the first stop signal, the reader, fsync or release of file A can still wait up to `mount.stall_limit` (60 s by default) for the holder. Before this phase it got EIO within one second. The research accepts this ("a mutex waiter has no stop flag, deadline or `pool::tick()` of its own, so its bound is the bound of the holder", CONTEXT D-02). No test stops a mount during a locked step: spike (a) ends the step by the stall, not by a stop.
**Fix:** Add a test that sends the stop while a locked step is parked in a slot wait, and assert the unmount time bound. Or let the locked step's store wait read the stop flag.

---

_Reviewed: 2026-12-30T09:30:33Z_
_Reviewer: Claude (gsd-code-reviewer)_
_Depth: deep_
