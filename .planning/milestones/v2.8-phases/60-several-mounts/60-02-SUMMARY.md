---
phase: 60-several-mounts
plan: 02
subsystem: mount / store process
tags: [several-mounts, store-host, ctl, fuse, tracer]
status: complete
requires:
  - phase: 60-01
    provides: Op::Mount, Responder, ctl/mount-<id>.lock and .end, ctl::join
provides:
  - StoreHost (store_host.rs): ctl/ locks, request thread, registry of roots, per-root request lock
  - start_in(.., HostRole) and the private host of start()
  - run_mount role choice (HOST or JOIN), the joined client, the join thread of the host
  - scripts/docker-linux-test/multi-mount.sh and run.sh mode multi-mount (also in smoke and all)
affects: [60-03, 60-04, 60-05, 60-07, 60-08]
actuals:
  tokens: 27300
  tasks: 2
  commits: 4
plan_head_before: 8c602c0142c549b7e1ef407e18065e30a609aedb
plan_head_after: d977e9330d61149da33e1bf2fbb6bbb8cc412ec3
tech-stack:
  added: []
  patterns:
    - "Store process: the first mount opens the host at the point of ctl::prepare; later roots register in it"
    - "Per-root request lock (RootGate, not ranked): the request thread holds it per request; stop_ctl closes it"
key-files:
  created:
    - crates/slicefs/src/store_host.rs
    - scripts/docker-linux-test/multi-mount.sh
  modified:
    - crates/slicefs/src/mount.rs
    - crates/slicefs/src/ctl.rs
    - crates/slicefs/src/filesystem.rs
    - crates/slicefs/src/lib.rs
    - scripts/docker-linux-test/run.sh
    - scripts/storage-inventory.sh
    - docs/user/troubleshooting.facts
    - docs/user/reporting-bugs.facts
key-decisions:
  - "One stop_ctl for both hosts: the request thread ends when no root is open and no join runs, so one root behaves as before (server.lock free after shutdown); with several roots the thread lives on"
  - "The run_mount host opens inside start_in at the point of ctl::prepare (not before the start), so a --read-only mount and a store this release can only read take no ctl/ lock, and the refusal order does not change"
  - "A join is counted from its accept on the request thread to the end of its thread (.end written, lock removed); the host ends only when no root and no join is left, and run_mount waits for that end, not for the root count"
  - "Commits are routed by the engine name of the root's ref (branch, or tag/pin of a fixed commit), not by the note ID: a new branch with no commit has a note ID that the ref map does not know"
  - "A --read-only mount does not join in this plan: it keeps its own process (60-03 adds read-only joins)"
  - "The joined client sends its default branch only with no --root and no --commit; the host takes the branch of the client, not its own"
requirements-completed: []
duration: 95min
completed: 2026-12-21
---

# Phase 60 Plan 02: the store process (tracer) Summary

A later `slicefs mount` of another branch of a store now joins the process of the first mount of that store. One process serves both mounts; the later command stays in the foreground until its own mount ends and exits with the result of the final commit of its root. A mount of one root alone works as before.

## What was built

| Item | Where (at d977e933) |
|---|---|
| `trait Joiner` | crates/slicefs/src/store_host.rs:48 |
| `struct StoreHost` (`prepare`, `register`, `leave`, `wait_end`, `start_server`, `route`, `target`, `maybe_close`) | store_host.rs:60, 112, 150, 193, 200, 210, 245, 291, 319 |
| `struct RootGate` (`close`: no new request, wait for the request in flight, close the host when it was the last open root) | store_host.rs:363, 404 |
| `enum HostRole { Own(Option<Arc<dyn Joiner>>), Joined(&StoreHost) }`, `start_in` | crates/slicefs/src/mount.rs:963, 978 |
| `run_mount` (role choice by `ctl::probe`: Live gives JOIN, Absent gives HOST, Unknown gives the `ctl::mode` text) | mount.rs:1577 |
| `prepare_mountpoint`, `run_joined` (the joined client) | mount.rs:1817, 1838 |
| `MountJoiner` (the join thread of the host: `start_in` with the host, `mount-<id>.lock`, the session, the answer, `Started::stop`, `.end`, the lock release) | mount.rs:1891 |
| `serve_root` (pool, retry park, tar view, `serve`; the first mount and each join) | mount.rs:1994 |
| `SliceFsFilesystem::stop_ctl` / `ctl_state` on the request lock of the root | crates/slicefs/src/filesystem.rs |

`ctl::start_server` is gone: the host owns the `slicefs-ctl` thread (real time, its own clone of the app). `Started` lost `ctl_lock`; it holds a link to its host and its mount ID. The host frees `mounted.lock` when its last root has left.

## run.sh multi-mount (Linux FUSE, Docker)

Run at 06c88f3b (`run.sh multi-mount`, exit 0), again inside `run.sh smoke` at 0319e55f, and again (`run.sh multi-mount`, PASS) on the tree of d977e933:

```
  fuse fds: process A 2, process B 0
  a-fuse-fds: ok
  b-fuse-fds: ok
  b-runs: ok
  b-joined-line: ok
  sha256 a/small: want c973863e...b3fdf4 got c973863e...b3fdf4
  sha256 a/big:   want 66d20fbe...fe34352 got 66d20fbe...fe34352
  sha256 b/small: want ecf32b19...91d46b0f got ecf32b19...91d46b0f
  sha256 b/big:   want db05b40b...3d63ad1f got db05b40b...3d63ad1f
  a-no-b-files: ok
  b-no-a-files: ok
  b-unmount: ok / b-exit: ok / b-status: ok
  (A reads its files again, takes after.txt) a-runs: ok
  a-unmount: ok / a-exit: ok / a-status: ok
  ctl-clean: ok   (ctl: mounted.lock server.lock)
  each root alone again: every sha256 ok, a-after-kept: ok, both exit status 0
RESULT multi-mount: PASS
```

## Tests added (crates/slicefs/src/store_host.rs, manual clock)

- `two_roots_in_one_host_keep_their_own_files` (MULTI-01 in one process; also a new start of each root alone)
- `the_host_ends_after_its_last_root` (registry 2 then 1; `mounted.lock` and `server.lock` held while root b runs, free after the end)
- `a_request_of_an_ending_root_gets_ending_and_the_other_root_is_served` (F2 for each root, T-60-04)
- `a_bare_start_makes_a_private_host` (refuses `Op::Mount`, request thread ends at the shutdown as before, `mounted.lock` free after the stop)
- `a_join_that_runs_keeps_the_host_after_its_first_root` (a join that is in its start keeps the request thread and `mounted.lock` after the end of the first root; the host ends after the join)

## Inventory classes used

- Storage inventory: the existing rule `mount.rs@run_mount@mountpoint@not-storage@the mount point dir` now names `prepare_mountpoint|run_joined|run_mount` (the pre-flight moved; `canonicalize` of a mount point is the same class). store_host.rs has no file-system call (it uses ctl.rs, whose rule `ctl.rs@*@*@host-local` covers the lock and end files).
- Time inventory: no new production hit. The request thread waits on `StopSignal::wait(POLL)` as before (no hit). The joined client poll is `ctl::join` (class `other-process`, from 60-01). The test helper `send` uses `recv_timeout(..).expect(..)` (class `test-event-wait`).

## Checks run

- `cargo test -p slicefs --lib -- store_host:: ctl:: mount::`: 90 passed.
- `cargo test -p slicefs-cli --test ctl_spool_tests --test report_tests`: 12 + 8 passed, no assertion changed.
- `cargo +1.100.0 clippy --locked --workspace --all-targets -- -D warnings -D clippy::allow_attributes_without_reason` (the CI pin, macOS): exit 0. The default nightly toolchain finds two `nonminimal_bool` errors in benchmarks/prolly-bench (from before this phase, not on the CI pin). The Linux arm of `run_mount` was compiled in Docker (`cargo build`, `cargo test`), not linted: the Docker image has no clippy.
- Both inventory gates: exit 0; storage-inventory `--self-test`: ok.
- Both facts checks: ok.
- `run.sh multi-mount`: PASS (twice). `run.sh smoke`: first run exit 1, second run exit 0 (see Issues). `run.sh cli-test fuse_mount_tests`: 5 passed; `run.sh cli-test sigterm_mount_tests`: 1 passed (both drive `run_mount` and the signal stop).
- `SCHEMA: u32 = 1` and `FORMAT_NUMBER: u32 = 11` unchanged.

## Deviations from Plan

**1. [Rule 1 - Bug, in 60-01 code] `ctl::join` gave "the store process ended" for a clean end.** The mount lock and the server lock were probed in two steps; a host that wrote `.end`, freed the lock and ended between them gave the error. Fix: a free server lock ends the wait, and only a missing `.end` gives the error. Test `join_reads_the_end_when_the_store_process_ends_after_it`. Commit 18c91f1e.

**2. [Plan step 4, smallest change] One form of `stop_ctl` for both kinds of host.** The plan says that `stop_ctl` marks the root closed and waits for the request in flight. The single-root suites also need `server.lock` free right after `shutdown()` or `stop_ctl()` of a bare `start()`. So the request thread ends when no root is open and no join runs. With one root this is the old order; with several roots the thread lives on.

**3. [Plan step 3 / PD-06] The host of `run_mount` opens inside `start_in`, not through a `StoreHost::open` before the start.** This keeps F7 (a `--read-only` mount and a read-only store take no `ctl/` lock) and the order of the refusals. A `--read-only` mount does not probe and does not join (60-03 adds read-only joins).

**4. [Rule 1] Commit routing by engine name, not by the ID of the note.** A branch that has no commit yet has a new random note ID, which the ref map does not know. The first test run showed this: the request went to the wrong root and got `ENDING`.

**5. [Rule 2] A start that fails after its record was written removes the record (`RecordGuard`).** A joined root runs in a host that lives on, and `report` reads the records while `mounted.lock` is held.

**6. Order in run_mount.** The role choice comes after the `--workers` check and before the `Workers:` and `Allocator:` lines, so a joined client does not print the values of its own process.

**7. [Rule 1] Fixes after the review of the tracer (d977e933).** (a) `run_mount` waited only while the host had roots; a join in its start, or one that writes its `.end`, is not a root, so the process could end under it. It now waits for the end of the host. (b) The lock of the first mount holds the canonical mount point, as the contract of 60-01 says (the path to `Session::new` is not changed; that is 60-07). (c) The joined client sent its default branch also with `--root` or `--commit`, and the host fell back to its own branch; `mount_target::resolve` refuses a branch that differs from the one `--root` names. Now the client sends a branch only when it counts, and the host takes it as sent.

**8.** `ctl::write_mount_record`, `Prepared::dir`, `Responder::id` and `ctl::at_once` are `#[cfg(test)]` now (only tests use them); the dead-code marks of 60-01 are gone.

## Issues

- **Flake #662 seen again (not fixed here).** In the first `run.sh smoke`, `tag-cache.sh` failed: round 2 sent 6 read requests and 2 readdir requests (getattr 0, lookup 0). This is the open issue #662 (first seen in 53-09). New facts for #662: this time also the listing was dropped, and the run came while a full workspace clippy ran on the macOS host (high memory use). `run.sh tag-cache` alone and the second `run.sh smoke` passed with 0 reads. Dropped pages and a dropped listing, with entries and attributes kept, look like memory reclaim in the Docker VM, not like an open reply with no keep-cache flag. No public comment was written from here.

## Known Stubs

None.

## Threat Flags

| Flag | File | Description |
|------|------|-------------|
| threat_flag: new request handler | crates/slicefs/src/store_host.rs | `Op::Mount` makes the store process mount a path from a request file. The mitigation of T-60-01 for now is the 0700 `ctl/` of the user of the mount; 60-03 adds the uid check of the request file and the mount namespace check. |

## Deferred

See deferred-items.md: #662 seen again, the nightly-only lint in prolly-bench, and `slicefs unmount <first mount point>` while another root is mounted (60-03).

## Self-Check: PASSED

- crates/slicefs/src/store_host.rs: FOUND
- scripts/docker-linux-test/multi-mount.sh: FOUND
- 18c91f1e, 06c88f3b, 0319e55f, d977e933: FOUND
