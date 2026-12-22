---
phase: 60-several-mounts
reviewed: 2026-12-21T08:53:28Z
depth: deep
files_reviewed: 27
files_reviewed_list:
  - crates/storage-engine/src/store.rs
  - crates/storage-engine/src/writer.rs
  - crates/storage-engine/src/lib.rs
  - crates/storage-engine/src/conformance/model.rs
  - crates/storage-engine/tests/siblings.rs
  - crates/slicefs/src/app.rs
  - crates/slicefs/src/opener.rs
  - crates/slicefs/src/collector.rs
  - crates/slicefs/src/ctl.rs
  - crates/slicefs/src/store_host.rs
  - crates/slicefs/src/mount.rs
  - crates/slicefs/src/filesystem.rs
  - crates/slicefs/src/fuset_watch.rs
  - crates/slicefs/src/gc.rs
  - crates/slicefs/src/unmount.rs
  - crates/slicefs/src/mount_target.rs
  - crates/slicefs/src/roots.rs
  - crates/slicefs/src/lib.rs
  - crates/slicefs-cli/src/cli.rs
  - crates/slicefs-cli/src/cmd/mount.rs
  - crates/slicefs-cli/tests/fuse_mount_tests.rs
  - scripts/docker-linux-test/multi-mount.sh
  - scripts/docker-linux-test/run.sh
  - scripts/macos-mount-test/multi-mount.sh
  - scripts/storage-inventory.sh
  - scripts/time-inventory.sh
  - .github/workflows/macos-mounts.yml
findings:
  critical: 2
  warning: 8
  info: 5
  total: 15
  necessity: 0
status: issues_found
fix_status: fixed_except_in01_in03_in05
fixed_at: 2026-12-21
---

# Phase 60: Code Review Report

**Reviewed:** 2026-12-21T08:53:28Z
**Depth:** deep (cross-file: ctl spool -> StoreHost -> start_in/MountJoiner -> unmount; App -> Store -> Writer sibling lookup -> collector protocol)
**Files Reviewed:** 27 (source, scripts, CI). The docs were read only to look for wrong facts.
**Status:** issues_found

## Summary

Base: `origin/develop...gsd/phase-60-several-mounts`. I checked the areas that the owner asked about:

- **60-06 sibling lookup and GC (data loss): no data-loss path found.** A hit from a sibling goes through the same path as a hit from the store index: `map_hit -> load_pack -> State::hit`. B's own `excluded`/`noted` checks (A7, A23) decide whether the hit counts. `Core::durable_pack` only gives a pack *name*, and it never gives a name for an id in `fresh`. B's hit is noted in `hits`, so `saved()` keeps the pack in each round until B's commit names it (A21/A22). The collector's copy step uses `store_new`, not `put`, so it never takes a sibling hit. The collector writer (`open_bare`) joins the sibling set, but its index holds only packs that it wrote itself. Lock order: the `Siblings` lock is released before any `State` lock is taken (`store.rs` `find`: the guard is a temporary of the `let`). `locate` holds no state lock of its own. The holder of a `State` lock takes no other writer lock. So no cycle is possible.
- **Lock order between roots and the StoreHost join path:** I found no deadlock. `maybe_close` holds `reg` while it takes `inner.thread`, so `reg` is not a strict leaf (IN-04). No path takes `thread` and then `reg`.
- **#741:** The probable cause is the 60 s kill bound of the step, not the guard (CR-02). In the join thread, `Started::stop()` removes B's record and calls `host.leave()` *before* `write_mount_end` and `lock.release()` (`mount.rs:2369-2396`). The client exits only after the lock is free, so `roots_here` counts 1 when `slicefs gc` starts. Each collector round of `slicefs gc` beside a live writer waits for that writer's renewal twice (step 2 `expire`, step 7 `wait`). A run with garbage needs at least two rounds. The 2d step adds a 16 MiB file in each root, which makes garbage likely.
- **GC guard:** It checks and then acts (WR-01). In several cases it fails *open* (WR-02).
- **`fuset_watch`:** The child filter is correct in practice. One contrived suffix match remains (IN-01).
- **Store format 11 / ctl schema 1:** No change to the shared store. `Op::Mount`/`Reply::Mounted` are added under schema 1 (D2), and the new `.end` JSON has its own `schema: 1`. OK.
- **Public text:** No home paths, e-mails, license text or work-side names in the non-planning diff.
- **Per-file memory:** No new per-file state. The siblings, the registry entries and `kept` lines are per root or per location (IN-05).
- **Real sleeps in tests:** The new waits are annotated real-time spool polls and `recv_timeout` watchdogs (the ctl spool is real time by design). The watcher bound test uses `ManualClock`. I have no finding here.

Two blockers: one environment-dependent correctness bug that makes every join fail, and the CI flake of #741.

## Critical Issues

### CR-01: A joined mount is ended at once on hosts where `ps -o stat= -p` is not available

**File:** `crates/slicefs/src/mount.rs:2319` (with `crates/slicefs/src/unmount.rs:417-426`)
**Issue:** `client_gone = || !crate::unmount::runs(client_pid)`. `runs()` spawns `ps -o stat= -p <pid>` and returns `false` on `Err` (no `ps` binary) and on empty output. Empty output comes from BusyBox `ps`, which in most builds has no `-p`. On Linux `ready` calls `client_gone()` (`mount.rs:2345-2353`); on macOS `on_mounted` calls it. When it is true, the store process unmounts the new root at once and answers "the client of this mount (pid N) ended before the mount was made". Minimal container images (debian-slim without procps, Alpine/BusyBox; the docs name musl as a fallback build) therefore can never add a second mount, and the error message names the wrong cause. The CI image (`rust:1.100.0-bookworm`) has procps, so no test catches this. Before Phase 60, a missing `ps` only shortened an `unmount` wait (fail-soft). Here it fails hard.
**Fix:** Do not depend on an external tool for a liveness check of a process of the same user. PD-15 already guarantees the same euid:
```rust
fn pid_alive(pid: u32) -> bool {
    let Ok(p) = libc::pid_t::try_from(pid) else { return false };
    if p <= 1 { return false; }
    // SAFETY: signal 0 checks existence and permission only.
    let r = unsafe { libc::kill(p, 0) };
    r == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}
```
On Linux, also read `/proc/<pid>/stat` state `Z` to treat a zombie as gone. Use `ps` only as a fallback.

### CR-02: `gc-runs-one-root` (#741) fails when `slicefs gc` beside a live writer runs past its 60 s kill bound

**File:** `scripts/docker-linux-test/multi-mount.sh:173` (also `:161` `gc_refused`, and the header comment "no step waits longer than 60 s")
**Issue:** `slicefs gc` runs while mount A (a live branch writer) is up. Each round of `run_rounds_checked` (`collector.rs:222`) runs engine step 2 `expire()` (`storage-engine/src/collect.rs:1721-1750`). That step polls until every writer lease *changes*. `look()` proves a live writer on the same kernel neither dead nor done (`collect.rs:1553-1583`), so the wait lasts until A's next renewal. Step 7 `wait()` (`collect.rs:1754`) then waits again until A has *seen* the round. The default `Tuning::renew` is 30 s (`store.rs:419`). A round that freed packs makes `run_rounds` run another round (`worked()` -> no return; `MOST_ROUNDS` = 16). So the time is about 2 x (0 to 1 renewal period) per round, with at least 2 rounds when there is garbage. That is regularly above 60 s. Step 2d adds a 16 MiB file in A and in B, with timed commits and flusher writes in between, so garbage is now likely. `timeout -s KILL 60` then gives status 137. This matches "failed once, passed on rerun", and it explains why the failure began when step 2d was added. The guard cannot explain it: B's record and registry entry are gone before B's lock is freed (`mount.rs:2369` `started.stop()` runs before `:2393` `write_mount_end` and `:2396` `lock.release()`), and the client exits only after the lock is free (`ctl.rs:1433-1444`). Other scripts give a gc beside a mount much more time: `boost.sh:194` uses `STEP_TIMEOUT` (3600). `crash.sh` uses 60 s, but only for an offline gc. This step is in `run.sh smoke` and `all`, so it is a CI-gate flake (owner rule: a flake seen once gets fixed now).
**Fix:** Give the step a bound above the worst case, for example `timeout -s KILL 300`, and keep the printed status and output. Or run it on a lease with a short renew period, if the test can set one. Or assert the guard part only, with `slicefs gc --dry-run`-like semantics if such a mode exists. Then update #741 with this analysis (status 137 expected) and close it with the fix.

## Warnings

### WR-01: The GC guard is check-then-act: a round that is already running continues while a second root joins

**File:** `crates/slicefs/src/collector.rs:222` and `:320`; `crates/slicefs/src/mount.rs:1030-1040`; `crates/slicefs/src/store_host.rs:452-466`
**Issue:** `refuse_more_roots`/`guard_of` run only *before* a round. A round can take minutes (step 2 and step 7 wait for renewals, and a grace applies to the timer collector). A join that `accept()` lets in during a round of the root's own collector thread, or during a `slicefs gc` in another process, runs beside that round, and nothing stops or waits for the round. The docs say the opposite as a fact: `docs/user/limits.md` "While more than one root of a store is mounted on this machine, no GC runs", and `docs/design/limits.md` "the timer of each root skips its GC round". The engine protocol (leases, noted hits) still protects the data, so this is not data loss. But the interim guard (ROADMAP criterion 5, PD-19/20) does not hold as written.
**Fix:** In process: have the host's `accept()` set a flag that the root's collector reads through the `stop.flag()` it already passes to `collect_with`, or let `accept()` wait (bounded) for a running round of a root of the host. Across processes, `slicefs gc` could hold a shared `ctl/` lock (for example a `gc.lock` flock) for its run, and `accept()` could refuse while it is held. At least, change the docs to "no GC round *starts* while ...".

### WR-02: `roots_here` fails open in several cases, though the docs say it fails closed

**File:** `crates/slicefs/src/ctl.rs:1279-1299` (`probe_file(...).is_live()` at 1288 and the `mounted.lock` probe), `:1283`
**Issue:**
1. `Server::Unknown` (a lock file that exists but cannot be opened or try-locked, for example `EACCES`, `EIO` or `ENFILE`) counts as *not live* for each per-mount lock and for `mounted.lock`. The count is too low, and GC runs.
2. A missing `ctl/` returns `Ok(0)`. For a `s3://` store, `ctl/` is in `journal_dir(at, local)` (`app.rs:219-223`), and `ctl_dir_in` always passes `local = None` (`ctl.rs:369-372`). A `slicefs gc` whose config has a different `local_dir` than the store process (an option of the whole store that the mount may have taken from a flag) looks in an empty place and counts 0.
3. On a file system with no `flock`, every probe is `Absent`, so the count is 0. `choose_role` also returns `Own` for each mount there, so two store processes can run (the old F4 limit). Under the interim rule, GC then runs beside two roots.

The module docs and `docs/design/limits.md` say "When `ctl/` cannot be read, GC is refused too". That is true only for a `read_dir` error.
**Fix:** Map `Server::Unknown` to an error (fail closed) in `roots_here`/`live_mount_locks`. In `refuse_more_roots`, refuse when the store has a header that needs a writer and `ctl/` is not there while `mount_live` cannot be decided. For URL stores, use the configured `local_dir` of the command, and document that `slicefs gc` must use the same `--local-dir`. Document the no-`flock` case in the guard text.

### WR-03: D4(d) has a check-then-register gap; two concurrent joins of one branch with `--force-takeover` make the process take the lease from itself

**File:** `crates/slicefs/src/mount.rs:1257-1262` (check) and `:1511` (register); `crates/slicefs/src/store_host.rs:299-305`
**Issue:** `check_not_writable` reads the registry before `open_branch_io_with`. The entry is only added by `register` at the very end of `start_in`, after the lease, a possible long write-log replay, and the thread starts. Two `Op::Mount` requests of branch X run on two join threads at the same time, and both pass the check. Without `--force-takeover`, the second one gets the engine `BranchBusy` text, not the D4(d) text (a small UX bug). With `--force-takeover` (a per-root option that is forwarded in `MountRoot`), the second one evicts the lease of the first *in the same process*. The research and the PD-17 comment at `mount.rs:1253-1256` explicitly rule this out ("the process never takes the lease from itself"). The first root then gets `LeaseLost` on its next swap, and its RAM state is lost until the write log replays.
**Fix:** Reserve the name under the registry lock before the branch open. For example, add `StoreHost::reserve_writable(name) -> Result<Reservation, String>` that inserts a placeholder `Entry { writable: true, name, fs: Weak::new(), .. }` (or a separate `starting: HashSet<String>`) that `register` turns into the real entry and whose drop removes it on a failed start.

### WR-04: The signal stop of the store process misses joins that are still starting, and the process keeps accepting joins after the first signal

**File:** `crates/slicefs/src/mount.rs:1864-1873`; `crates/slicefs/src/store_host.rs:307-309`, `:452-466`
**Issue:** `on_stop` unmounts only the roots that `sessions()` lists, that is, roots after `set_session` (`mount.rs:2303`). A join that is in `start_in` (lease wait, replay) or between `register` and `set_session` is not stopped. Also, nothing sets `closing`: `accept()` lets new joins in after SIGTERM as long as such a join or another root is pending. Then `run_mount` prints "serves more mounts" and waits in `host.wait_end()`. To the user, the first SIGTERM looks ignored. The second signal calls `process::exit(128+sig)` with no final commit for *every* root of the store (`signals.rs`), including roots that were working normally.
**Fix:** In `on_stop`, set a `stopping` flag in the registry. `accept()` then refuses with `ending_text`, and each join thread checks the flag after `set_session`/before `serve`: it unmounts at once and answers the client with an error. Print which roots are still starting.

### WR-05: A joined mount whose client process dies keeps running, with no owner

**File:** `crates/slicefs/src/mount.rs:2319-2360`; `crates/slicefs/src/ctl.rs:1409-1444`
**Issue:** The store process checks `client_pid` only once, at `ready`/`on_mounted`. After the answer, the client can die: `kill -9`, OOM, or a SIGHUP/SIGTERM before `crate::signals::install` runs in `on_mounted` (default action: exit). The mount then stays served by the store process with nobody in the foreground. `slicefs unmount <mp>` without `--store` finds no daemon by `ps` and returns at once. The `.end` that the join thread writes later is never read, and it stays until the next `prepare`. Before Phase 60, killing the `slicefs mount` process ended its mount (the FUSE connection broke). Scripts and supervisors that stop a mount by killing its process (the EXIT trap of `multi-mount.sh` does this, and it only works because it also runs `umount -l`) now leave a live writer of that branch behind.
**Fix:** Let the join thread watch the client while the session runs, for example by giving `fuset_watch` (macOS) or a small watcher thread a `pidfd`/`kill(pid,0)` poll on the store clock. When the client is gone, `try_soft_unmount` the mount point and `stop.stop()`. Or document the new behaviour as a limit, and remove `.end` when no client is left.

### WR-06: `mount_lock_of` can pick a stale, free lock file, so `unmount --store` stops waiting too early

**File:** `crates/slicefs/src/ctl.rs:1239-1258`; `crates/slicefs/src/unmount.rs:411`, `:490-508`
**Issue:** The search returns the *first name-sorted* `mount-<id>.lock` whose content equals the mount point, live or not. Only `prepare` of a new store process removes free lock files. A read-only mount alone (`count_read_only_alone` -> `ensure_dir`, no cleanup) that was killed leaves `mount-<old>.lock` with the same content. A later read-only mount at the same mount point adds a second file. If the stale name sorts first, `wait_lock_free` returns at once, `serving` is false, and the wait falls back to the `ps`-found daemons only. If `ps` finds nothing (for example a mount point spelled differently), `unmount --store` returns while the mount is still ending. That breaks the #433 promise that `--store` waits.
**Fix:** Prefer a *live* lock: filter with `probe_file(path).is_live()` first, and fall back to a free one only when no live one matches. Or remove free matching files on the way.

### WR-07: `prepare` of a new store process can delete the `.end` of a joined mount before its client reads it, and the client then reports an unclean end

**File:** `crates/slicefs/src/ctl.rs:315` (`keep` keeps only `.lock`/`.json` of live mounts) and `:1445-1448`
**Issue:** The order is: the join thread writes `.end`, releases the lock, and the last `Busy` drop ends the host and frees `server.lock`. The process exits. A new `slicefs mount` of the store (any root) then runs `prepare`, which removes every `.end`. The waiting client polls every `POLL` (200 ms). If that poll comes after the cleanup, it sees `NotFound` and returns `ended()`: "the store process of S ended before this mount ended; the next mount of this root replays its write log". The client exits 1 although the mount ended cleanly with its final commit. This is a narrow window, but scripts that unmount and remount at once hit it, and the text sends the user after a replay that does not exist.
**Fix:** In `prepare`, keep `mount-<id>.end` files that are younger than a few `POLL` (or keep them always, and let the client remove them; `prepare` could remove only `.end` files older than, say, 1 hour). Or have the client probe for `.end` before it decides on `ended()`.

### WR-08: GC refusal texts say "waits", but `slicefs gc` exits 1

**File:** `crates/slicefs/src/ctl.rs:1344-1345`, `:1354`; `docs/user/troubleshooting.md` (the same text)
**Issue:** "slicefs gc waits until one root is left (#92)" and "slicefs gc waits until they can (#92)". The command does not wait: it returns an error (`gc.rs:180`, and `run_rounds_checked` returns at the first failed check). A user or a cron script reads "waits" as "will run later by itself". This is a wrong fact in public text, and the timer variant (`MORE_ROOTS_SKIP`) has the same wording.
**Fix:** "... is refused while more than one root is mounted; run slicefs gc again when one root is left (#92)". Update the troubleshooting page and its `.facts` file together.

## Info

### IN-01: `own_servers` matches by suffix, so a mount point with a space can select the server of another root

**File:** `crates/slicefs/src/unmount.rs:241-247` (used by `crates/slicefs/src/fuset_watch.rs:61-73`)
**Issue:** `cmd.strip_suffix(p).is_some_and(|head| head.ends_with(' '))` accepts a command line `go-nfsv4 ... /x/q /m/b` for the point `/m/b` when another root is mounted at the directory `/x/q /m/b` (a name with a space). The unmount watcher of `/m/b` would then SIGKILL the FUSE-T server of the other root. This is contrived, but the parent filter does not help here, because both servers are children of the store process.
**Fix:** Match the exact last argv element. Read the argv of the pid (`sysctl KERN_PROCARGS2` on macOS) instead of splitting `ps` text, or check that `head` minus the program and its known flags has no extra path part.

### IN-02: The test comment says a second `signals::install` "only warns", but it replaces the first handler

**File:** `crates/slicefs-cli/tests/fuse_mount_tests.rs:41`; `crates/slicefs/src/signals.rs:96-101`
**Issue:** `install` stores a new `PIPE_WRITE` and starts a second thread, so signals go only to the joined client's handler. The first mount's `on_stop` is orphaned in `two_roots_of_one_store_share_one_process`. The test does not send signals, so it still passes, but the comment is wrong. Production is not affected (the join is a separate process, and PD-13 (a) joins before `install`).
**Fix:** Correct the comment, or make `install` return an error when `PIPE_WRITE >= 0`.

### IN-03: The same-process dedup path does not share the known bad copies (#719)

**File:** `crates/storage-engine/src/writer.rs:2992-3003`; `crates/storage-engine/src/store.rs:643`
**Issue:** `BadCopies` is a new set per `Store::new`/`open_store`, so root B's `hit(id, false)` does not know the bad copies that root A found. A's `durable_pack` normally gives A's *new* good place (`State::add` prefers it), so the risk is small. But the comment on `Siblings` ("as for each other hit") implies a shared view that does not exist.
**Fix:** Let `App` hand one `BadCopies` per location to each open, like `siblings`, or note the limit in the `Siblings` doc.

### IN-04: The "registry lock is a leaf" rule is not quite true

**File:** `crates/slicefs/src/store_host.rs:26-29`, `:469-478`
**Issue:** `maybe_close` takes `inner.thread` while it holds `reg`. No path takes the two locks in the other order today, so there is no deadlock. But a later change that reads the registry while it holds `thread` would create one, and the stated rule would not warn about it.
**Fix:** Take the handle after the `reg` guard is dropped (store a `closing` decision, then lock `thread`), or document the order `reg -> thread`.

### IN-05: `App::siblings` never removes the entry of a location

**File:** `crates/slicefs/src/app.rs:181-186`
**Issue:** One `Arc<Siblings>` stays for each location that the `App` ever opened. It is bounded by the number of stores, so a long-running program that embeds SliceFS and opens many temporary stores keeps one small entry per store. This is not a per-file cost.
**Fix:** Optional: remove an entry when `Siblings::is_empty()` at `leave`, or keep a `Weak` in the map.


## Fix Status (2026-12-21)

| Finding | Status | Commits | Note |
|---|---|---|---|
| CR-01 | fixed | fc44289e, a4b9f6e7 | `runs()` uses `kill(pid, 0)` and the kernel state (Linux `/proc/<pid>/stat`, macOS `proc_pidinfo`); `ps` only as fallback. Test: live, zombie, reaped. |
| CR-02 | fixed | 47521028, fe04a56a, 429de0ea | Cause confirmed (gc step 54.6/70.5/55.3/69.4 s in 4 runs; 2-3 rounds, each waits for A's 15 s renewal two times). The bound was not raised. The renew thread of a writable folder-store mount reads `gc/state` each poll and renews at its next two reads after each new counter (bounded: a dead or waiting collector gives no more renewals). After: 6.3-6.5 s. ManualClock test: 46 s before, < 15 s after. #741 commented, left open for the merge. |
| WR-01 | fixed | 6f5068d1 | A watcher runs the guard each poll during a round and stops the round (engine safe point). The store host counts a join from its accept. ManualClock test. Docs say a round stops in a few seconds. |
| WR-02 | fixed (partly by decision) | 1d0ef2fb | An unreadable/unprobeable lock and a file system with no `flock` now fail closed with a message that names the file and cause. A missing `ctl/` stays 0: each mount makes `ctl/` before it serves, so for a folder store the count is reliable. For an `s3://` store, `ctl/` is under `--local-dir`; docs now say gc must use the same `--local-dir` (see owner question 1). |
| WR-03 | fixed | f1e247d7 | `StoreHost::reserve_writable` reserves the branch name under the registry lock until the end of the start. Test with `--force-takeover`. |
| WR-04 | fixed | 52aaea21, 1b20d17c | Signal stop sets `stopping`: accept/register refuse; `set_session` returns false; `ready`/`on_mounted` end a mount made after the signal. Tests for both windows. |
| WR-05 | fixed | 2e8d1ade | The join thread watches the client each second (store clock) after the answer; when it is gone, it unmounts, ends the session (final commit), writes no `.end`, logs the end. ManualClock test. |
| WR-06 | fixed | f6b44c6b | `mount_lock_of` prefers a live lock. Test. |
| WR-07 | fixed | cfc8019d | `prepare` keeps a `.end` younger than 1 h. Tests. |
| WR-08 | fixed | 2f04e317 | Texts now say "slicefs gc does not run then; run slicefs gc again when ..."; timer text "the timer skips its GC rounds until one root is left". Docs and facts updated. |
| IN-01 | skipped | - | Not trivial (needs argv of a pid via `KERN_PROCARGS2`). |
| IN-02 | fixed | f8666d03 | Comment corrected. |
| IN-03 | skipped | - | Not trivial (shared `BadCopies` per location); small risk, as the review says. |
| IN-04 | fixed | f8666d03 | Lock order `reg -> thread` documented. |
| IN-05 | skipped | - | Optional; bounded per store. |

Design docs: dbdf98c7 (storage-many-writers.md for CR-02; store-format.md for WR-05 and WR-07).

Checks after the fixes: clippy 1.100.0 `-D warnings` workspace exit 0; `cargo test -p slicefs --lib` 653 passed; `cargo test -p slicefs-cli` on macOS: all 82 test files and the lib/bin tests exit 0 (run one file at a time, each call under 590 s); time and storage inventories `--gate` exit 0; docs-check selftest, pages, index and both facts checks ok; Linux `run.sh multi-mount` PASS, `run.sh smoke` 3 times PASS (`gc-runs-one-root: ok` each), `run.sh cli-test fuse_mount_tests` 6 passed; macOS `scripts/macos-mount-test/multi-mount.sh` (FSKit) PASS.

Owner questions:
1. WR-02: for an `s3://` store a missing `ctl/` under the `--local-dir` of `slicefs gc` counts as no mount (refusing would stop a collector on a machine with no mount). A mount with another `--local-dir` is not seen. Keep this (documented), or refuse?
2. WR-02: on a file system with no `flock`, `slicefs gc` is now always refused once `ctl/` has a lock file (each mount leaves `server.lock`/`mounted.lock`). OK as fail-safe?
3. CR-02: the faster answer is only for stores in a folder; a mount of an `s3://` store would pay one GET of `gc/state` each 2 s. Keep the fixed renew time there?

---

_Reviewed: 2026-12-21T08:53:28Z_
_Reviewer: Claude (gsd-code-reviewer)_
_Depth: deep_
