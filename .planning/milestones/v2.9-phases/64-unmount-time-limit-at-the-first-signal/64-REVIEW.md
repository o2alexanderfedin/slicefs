---
phase: 64-unmount-time-limit-at-the-first-signal
reviewed: 2026-12-22T14:42:44Z
depth: deep
files_reviewed: 19
files_reviewed_list:
  - .github/workflows/macos-mounts.yml
  - crates/slicefs-cli/src/cli.rs
  - crates/slicefs-cli/src/cmd/mount.rs
  - crates/slicefs-cli/src/config_file.rs
  - crates/slicefs-cli/tests/signal_tests.rs
  - crates/slicefs/src/config.rs
  - crates/slicefs/src/fuset_watch.rs
  - crates/slicefs/src/mount.rs
  - crates/slicefs/src/signals.rs
  - crates/slicefs/src/store_host.rs
  - crates/slicefs/src/unmount.rs
  - docs/user/README.md
  - docs/user/commands.md
  - docs/user/config.md
  - docs/user/install.md
  - docs/user/troubleshooting.facts
  - docs/user/troubleshooting.md
  - scripts/docker-linux-test/multi-mount.sh
  - scripts/macos-mount-test/multi-mount.sh
findings:
  critical: 1
  warning: 3
  info: 4
  total: 8
  necessity: 0
status: resolved
resolved: 2026-12-22
---

# Phase 64: Code Review Report

**Reviewed:** 2026-12-22T14:42:44Z
**Depth:** deep
**Files Reviewed:** 19 (`git diff origin/develop...HEAD -- crates scripts .github docs`, worktree `slicefs-wt-64`, branch `gsd/phase-64-unmount-limit`)
**Status:** resolved (see "Resolution" at the end)

## Summary

The new engine (`stop_all`, `UnmountWorker`) is sound in its own terms:
- Each mount gets its own worker.
- The stop thread never joins a worker. It waits on `done` in steps of one poll, up to `limit + force`.
- A worker that never returns cannot hold back the other mounts.
- The `named` mutex makes sure there is at most one late line, and that the line comes before the session stop.
- `ticks.stop()` releases the poll waits.
- A report sent after `stop_all` returned is dropped safely.
- A program that runs past its limit is killed, and another thread reaps it (`stdout_within`).
- The second signal still exits at once: `on_stop` runs on the `signal-stop` thread, and the reader thread still exits on the next byte (`signals.rs`, test `a_second_signal_exits_while_the_stop_still_waits`).

**Tests.**
- The engine tests in `store_host.rs` use `ManualClock::drive`, which has a limit in virtual time and a limit on real-time settling. They have no real sleeps and no path that can hang.
- Four tests start real child processes:
  - the two `stdout_within` tests;
  - `the_bounded_runner_takes_the_first_program_that_works` and `a_command_over_its_limit_is_killed_and_counts_as_failed` (caps of 30 s and 1 ms);
  - `a_mount_point_that_is_not_mounted_counts_as_gone_at_a_signal` in `mount.rs`, which runs the real unmount programs (see IN-04).
- These tests are bounded by their caps.

**CI bounds.**
- The existing step "Multi-mount check (fskit)" is unchanged at `timeout-minutes: 24`. The bound comment of the script still sums to 1400 s + 20 s. In the default mode, rounds 1-7 have no busy mount at a signal, so the new limit adds no wait.
- The new step "Signal limit check (fskit)" sums correctly: 30+15+60+40+5+30+140 = 320 s, plus 20 s for the EXIT trap = 340 s, less than 360 s.

**The `fuset_watch.rs` fix (vfsidlist).** I found no defect in this diff. I checked these points:
- `fsid_t` is two `i32` values, so the `transmute` to `[i32; 2]` has the same size and layout.
- The first `sysctlbyname` call gives the size in bytes. The buffer has 16 more entries, and the result is truncated to the bytes that came back.
- When the sysctl fails, the result is `None`, and the table alone decides (the old behavior).
- `seen_id` stays across polls (`by_name.or(seen_id)`), so a volume that `getfsstat` hides keeps its id.
- The unit tests cover each branch of `still_mounted`.

**Docs.** The pages match the code:
- the default of 5 s and the 1-or-more range;
- `SLICEFS_MOUNT_UNMOUNT_LIMIT` and no flag;
- the refusal of a later mount with another value (`store_options`);
- the lazy unmount on Linux and the forced unmount on macOS;
- the text of the new line (F55).

The worst case to the last session stop is `limit + FORCE_LIMIT` (7 s) plus the final commit. The docs give the 10 s of Docker as a fit, which holds unless the final commit is slow.

**The judged question: yes.** On macOS, `unmount::in_mount_table` still reads `getfsstat` only. The stop workers call it in `unmount_or_gone_within` and in `force_after_limit`.
- `getfsstat` does not show a volume while an unmount of it runs, also an unmount that then fails. This is the same gap that the `fuset_watch.rs` fix closes for the watcher.
- If a worker reads the table in that gap, a busy mount counts as gone. The worker stops its session early: no late line, and no forced unmount.
- This conclusion comes from reading the source. I did not reproduce it on a real mount.

## Narrative Findings (AI reviewer)

## Critical Issues

### CR-01: macOS — a busy mount can count as gone during the getfsstat gap: no late line, no forced unmount, and the FUSE-T session does not end

**File:** `crates/slicefs/src/mount.rs:2071-2072` (called from `crates/slicefs/src/store_host.rs:777-780`; table read at `crates/slicefs/src/unmount.rs:112-117`)

**Issue:**
`unmount_or_gone_within` returns `soft_unmount_within(mp, left) || in_mount_table(mp) == Some(false)`. On macOS, `in_mount_table` is `fuset_watch::is_mounted`, which reads `getfsstat` only. In the phase's own words (`fuset_watch.rs:72-76`), `getfsstat` skips a mount while an unmount of it runs, and a soft unmount of a busy FSKit volume takes about 60 ms before it fails. Two paths can put the table read in that window.

1. **A single unmounter: a try is killed at its cap.**
   - `run_within` gives `umount` the cap `left()`.
   - At the cap, `stdout_within` calls `child.kill()` and returns `Ran::TimedOut` at once (`unmount.rs:605-608`). It does not wait for the child, which can still be in `unmount(2)`. `kill()` returns before the target has handled the signal, and an unmount in progress can go on until it returns.
   - `unmount_or_gone_within` then reads `getfsstat` at once.
   - The last try with a non-zero cap starts at some point before the deadline. That point depends on the time of each try (the `umount` time plus the 200 ms poll plus the cost of the process starts), which I did not measure. When that point is less than the `umount` time before the deadline, the try is killed while it runs. This can happen with any limit, including the 2 s of CI and the default of 5 s. The CI run passing is no proof against it.
2. **A second unmounter.**
   - A signal to the process group (Ctrl-C in a terminal, `kill -TERM -pgid`, a service manager) also reaches the joined client. Its `on_stop` in `run_joined` (`mount.rs:2353-2358`) runs a soft unmount of the same mount point at about the same time.
   - The store worker's table read can then fall in the window of the client's `umount`. If XNU refuses a second concurrent unmount at once with EBUSY, the window is easier to hit, because the store's own `umount` returns before the client's ends. I did not check this in the XNU source.
   - `slicefs unmount`, Finder or `diskutil` run by a user cause the same race.
   - The 64-03 summary (open item) records three passing manual runs of this case. That does not prove the race is absent.

**Result.**
- The worker takes `unmounted = true` (`store_host.rs:778-780`) and calls `self.stop.stop()`.
- It names no late line and does not run `ops.force`.
- The stop thread sees the report and does not stop the mount at the bound either.
- On macOS the session stop does not reach a FUSE-T session (`mount.rs:1951-1955`, `mount.rs:2564-2568`).
- The watcher does not end the server, because after the phase's own fix it sees the fsid in `vfs.generic.vfsidlist` and keeps the volume as mounted. The soft unmount then fails, and `getfsstat` shows the volume again.
- So nothing ends the FUSE-T server. The busy mount keeps serving, and the store process does not exit until a second signal. With the second signal, that mount loses its final commit.

This breaks D-01 ("each session ends in bounded time, and `destroy` does its final commit") on the one platform where the force step is what ends the session.

**Fix:** In the stop path, use the fsid rule of the watcher. Do not change the meaning of the CLI caller at `unmount.rs:60`, where "not mounted" decides whether to run the kill step. Proposed change:

```rust
// fuset_watch.rs (macOS): reuse mounted_fsid / fsid_listed / still_mounted.
pub(crate) type Fsid = [i32; 2];
/// The mount table state of `path` for a stop worker that saw the id `seen`
/// before (or while) it unmounts: mounted while the table shows the path, or
/// while the kernel list still has `seen` (an unmount of it runs).
pub(crate) fn mounted_or_unmounting(path: &Path, seen: &mut Option<Fsid>) -> bool {
    let by_name = mounted_fsid(path);
    let mounted = still_mounted(by_name, *seen, fsid_listed);
    *seen = by_name.or(*seen);
    mounted
}
```

In `mount.rs`, keep a seen-id per mount point for the whole stop. Read it **before** the first soft unmount, so that a worker's own `umount` cannot hide it:

```rust
#[cfg(target_os = "macos")]
fn unmount_or_gone_within(mp: &Path, left: &Left<'_>, seen: &mut Option<Fsid>) -> bool {
    // over unmount::table_points(mp)
    if seen.is_none() { let _ = fuset_watch::mounted_or_unmounting(mp, seen); }
    crate::unmount::soft_unmount_within(mp, left) || !fuset_watch::mounted_or_unmounting(mp, seen)
}
```

The worker owns its seen-id: for example, an `Option<Fsid>` field of `UnmountWorker`, or a closure that each worker makes from a `StopOps` factory.

The first read can itself fall in another unmounter's gap, so that `seen` stays `None`. For that case, use a conservative rule: count the mount as gone only when every fsid in `vfsidlist` is also in `getfsstat` (no volume is hidden at that moment). When `vfsidlist` cannot be read, give "unknown", and count unknown as busy, not gone.

Add a unit test of the decision with injected readers (as `a_volume_hidden_by_a_failed_unmount_is_still_mounted`). Also run round 8 in CI a second time with `kill -TERM "$PA" "$PB"`, and once with the default limit of 5 s.

## Warnings

### WR-01: macOS — `force_after_limit` can skip `end_own_server` during the same getfsstat gap

**File:** `crates/slicefs/src/mount.rs:2082-2087`

**Issue:**
- `force_after_limit` calls `end_own_server` only when `in_mount_table(mp) == Some(true)`.
- The fallback is needed when the forced unmount did not complete in its time. In that case, `diskutil unmount force` was killed at the `FORCE_LIMIT` cap, and `umount -f` then gets a cap of zero and is not started (`run_within`, `unmount.rs:373-385`).
- As far as I know, killing `diskutil` does not cancel the unmount that `diskarbitrationd` runs for it. So that forced unmount can still be in progress, and `getfsstat` does not show the volume. `in_mount_table` returns `Some(false)`, and `end_own_server` is skipped.
- The watcher also keeps the volume as mounted, because its fsid is still in `vfsidlist`.
- If that slow forced unmount then fails, nothing ends the FUSE-T server, and the session does not end in bounded time. The fallback fails in the one case it exists for.
- A concurrent unmounter (CR-01, path 2) causes the same skip.

**Fix:** Use the same fsid rule as CR-01, with the seen-id that the worker kept from its unmount loop: `if fuset_watch::mounted_or_unmounting(mp, &mut seen) { end_own_server(..) }`. When the state is unknown, run `end_own_server`: a `go-nfsv4` server whose volume is really gone is ended by the watcher anyway, so an extra end does no harm.

### WR-02: A worker that cannot start: its mount is stopped with no unmount and no force step, and on macOS it does not end

**File:** `crates/slicefs/src/store_host.rs:710`, `crates/slicefs/src/store_host.rs:719-741`

**Issue:**
- When `spawn_loop` fails, the `UnmountWorker` is dropped without a report. Its `open` count is never decremented, so `done` never fires.
- `stop_all` then waits up to `limit + force` (7 s), also when every started worker has already reported.
- After the wait, it names the mount late and calls `stop.stop()`. It never tried the unmount and never ran `ops.force`.
- When no worker starts at all (`started == 0`), there is no wait: every mount gets the line "did not unmount in N s" at t = 0. That line is false.
- On Linux, a session stop with the mount still in the table leaves a dead mount point. The D-01 force step exists to prevent exactly that.
- On macOS, the session stop does not reach FUSE-T, so the mount does not end.
- A thread spawn fails rarely (resource limits), but this fallback is the only path for that case, and it breaks the guarantee of the phase.

**Fix:** When `spawn_loop` fails, decrement `open`. Then run the mount's steps inline on the calling thread, after the started workers are done or at the deadline: `ops.unmount` with the time left, else `name_late`, then `ops.force` with the time to `bound`, then `stop.stop()`. Do not name the mount late before it was tried.

### WR-03: Linux check — the holder is not known to be in B when SIGTERM is sent (flaky `signal-busy-limit` and `second-signal-during-limit`)

**File:** `scripts/docker-linux-test/multi-mount.sh:542-544`, `scripts/docker-linux-test/multi-mount.sh:566-568`

**Issue:**
- `(cd $R/b && exec 3<$R/b/sig-b.bin && exec sleep 60) &` is followed at once by `kill -TERM $PA`.
- Nothing waits until the holder has its folder and open file in B. If the store worker's first `fusermount3 -u` runs before the subshell's `cd`, B unmounts at once, and these checks fail:
  - `signal-busy-limit` has no late line, and the time is less than 2000 ms.
  - In `second-signal-during-limit`, A exits 0 before the second signal, so `second-store-waits-for-b` fails.
- The macOS round 8 waits for a `busy-held` marker (`scripts/macos-mount-test/multi-mount.sh`, `signal_busy_limit`). The Linux script does not.

**Fix:** Do the same as macOS:

```bash
rm -f $R/held
(cd $R/b && exec 3<$R/b/sig-b.bin && : > $R/held && exec sleep 60) &
for i in $(seq 25); do [ -e $R/held ] && break; sleep .2; done
```

Fail the check if the marker is still missing after 5 s.

## Info

### IN-01: `stdout_within` — the `child.wait()` after stdout EOF has no bound

**File:** `crates/slicefs/src/unmount.rs:600-603`

**Issue:**
- The Ok branch waits for the child with no limit after the reader thread sent its output.
- The reader thread also sends when `read_to_end` fails (its result is ignored). A child that closes its stdout or passes it on, and then blocks (for example in an `unmount(2)` that does not return), keeps this wait open past the cap.
- This is the only wait with no bound on the signal path, which promises that each program "is killed at the cap" (D-05/D-07). The case is unlikely for `umount`, `fusermount3` and `diskutil`.

**Fix:** Poll `child.try_wait()` until the time left of the cap is used up. Then kill the child, reap it on a thread, and return `Ran::TimedOut`.

### IN-02: `end_own_server` returns with no log line when `ps` does not start or times out

**File:** `crates/slicefs/src/fuset_watch.rs:133-136`

**Issue:**
- When `ps` returns `Ran::TimedOut` or `Ran::NotStarted`, `end_own_server` returns with no line. The server is then not ended.
- This path is now also the force fallback of the signal stop (`mount.rs:2085-2086`). A stop that stays open would leave no trace in the log.
- Its time is `PS_LIMIT` (2 s) and not the `left` of the stop. That is acceptable, because nothing waits for the worker.

**Fix:** On `TimedOut` or `NotStarted`, print `[unmount-watch] <mp> <why>; cannot list the FUSE-T servers (ps gave no answer)`.

### IN-03: The `with_limit` line has the wrong indent

**File:** `crates/slicefs/src/store_host.rs:642`

**Issue:** The line `pub(crate) fn with_limit` is indented 8 spaces in a 4-space `impl` block. It looks like a hand edit that `rustfmt` did not format. CI does not run `cargo fmt --check`, so nothing caught it.

**Fix:** Run `cargo fmt -p slicefs`, or fix the indent by hand.

### IN-04: A unit test runs the real forced-unmount programs on a temp folder of the host

**File:** `crates/slicefs/src/mount.rs` (test `a_mount_point_that_is_not_mounted_counts_as_gone_at_a_signal`)

**Issue:**
- `force_after_limit(dir.path(), &ample)` runs `FORCE_PROGRAMS` for real: `diskutil unmount force <tmp>` and `umount -f <tmp>` on macOS, or `fusermount3 -uz`, `fusermount -uz` and `umount -l` on Linux. It also runs the soft programs.
- Each program has a cap of 30 s, so the test can take minutes in real time.
- On a folder that is not a mount point these programs fail. Still, a unit test runs forced-unmount commands on the host, on a developer machine and in Docker as root.
- `run_within` is already covered with harmless programs (`true`, `false`, `sh -c "exec sleep 60"`). I checked only that `diskutil info` does not resolve a plain folder (`Could not find disk`). I did not run `unmount force`.

**Fix:** Test `unmount_or_gone_within` and `force_after_limit` with an injected program list or injected table readers. If the real-program test stays, give it a short cap (1-2 s).

---

_Reviewed: 2026-12-22T14:42:44Z_
_Reviewer: Claude (gsd-code-reviewer)_
_Depth: deep_

## Resolution

All 8 findings are fixed on branch `gsd/phase-64-unmount-limit`.

- **CR-01** (20cae94d): The stop reads the fsid of each volume before its first unmount, and keeps it (`fuset_watch::StopVolume`, one entry for each mount point in `mount::StopMemories`). A mount is gone only when `getfsstat` does not show the path and `vfs.generic.vfsidlist` does not have that fsid. With no fsid, a mount is gone only when no volume is hidden at that moment. When a table cannot be read, the mount counts as busy. The readers (`mount_table`, `mount_ids`, `still_mounted`) are shared with the watcher. `slicefs unmount` (`unmount.rs:60`, `in_mount_table`) is unchanged. The one try of a joined client (`run_joined`) also keeps the bare table (38be36dd): at a signal to the process group, the unmount of the store process hides the volume, and the fsid rule would make the client print the busy line for a mount that then unmounts. Tests: `fuset_watch::tests::the_stop_counts_a_volume_as_gone_only_when_the_kernel_list_agrees`, `a_stop_keeps_the_id_that_it_read_before_the_unmount`, `mount::tests::a_volume_that_an_unmount_hides_is_busy_at_a_signal` (fake tables).
- **WR-01** (20cae94d): `force_after_limit` ends the FUSE-T server unless the same rule says "gone". So it also ends the server when the state is unknown. Test: `a_volume_that_an_unmount_hides_is_busy_at_a_signal`.
- **WR-02** (ce938318): When a worker thread cannot start, the stop thread runs the steps of that mount. It tries the unmount every poll until the limit. Then it names the mount, runs the force step with the rest of the bound, and stops the session. The `open` count goes down, so the stop does not wait to the bound. `stdout_within` starts its reader and reap threads with `thread::Builder` (38be36dd): when no thread can start, the command counts as not started and nothing panics, so this path still reaches the late line, the force step and the session stop. Tests: `mounts_with_no_worker_thread_unmount_at_once`, `a_busy_mount_with_no_worker_thread_is_tried_then_forced_at_the_limit`, `a_worker_that_cannot_start_does_not_hold_the_stop` (an injected start that fails; virtual time).
- **WR-03** (a1e9fe1b): `hold_b` in the Linux script waits up to 5 s for the marker of the holder before the signal, in both rounds. It fails the step if the marker is missing.
- **IN-01** (20cae94d): `stdout_within` counts the limit from the start of the command, and the exit after stdout EOF is in that limit (a `try_wait` poll of 5 ms). At the limit, the child is killed and reaped on a thread. The time-inventory row of `stdout_within` now lists these hits. Test: `a_command_that_closes_its_stdout_and_stalls_is_killed_at_the_limit`.
- **IN-02** (20cae94d): `end_own_server` prints `[unmount-watch] <mp> <why>; cannot list the FUSE-T servers (ps gave no answer)` when `ps` does not start or times out.
- **IN-03** (ce938318, 1102acc9): The indent of `with_limit` is fixed by hand (no `cargo fmt`). The doc comment of `stop_text` now says which process prints which form.
- **IN-04** (20cae94d): The stop tests inject the programs (`true`, `false`) through `mount::StopEnv`, and on macOS the tables and the end of the server too. No unit test runs `diskutil`, `umount` or `fusermount` now.

`a_volume_that_an_unmount_hides_is_busy_at_a_signal` also checks that the force step ends the server when the kernel list cannot be read (38be36dd).

Also fixed: the unsafe count of `fuset_watch.rs` (2 since aeae9733; the doc said 1), with a new entry for `mount_ids` (1086a9ac). The line hints of F52 and F55 are updated (bdda995d).

