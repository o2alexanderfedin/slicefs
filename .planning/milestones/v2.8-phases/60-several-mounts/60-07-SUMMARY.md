---
phase: 60-several-mounts
plan: 07
subsystem: macOS mount (FUSE-T, FSKit)
tags: [several-mounts, MULTI-01, macOS, FSKit, fuset_watch, Pitfall 1, Pitfall 1b]
status: complete
requires:
  - phase: 60-06
    provides: stored once across two roots
provides:
  - fuset_watch::own_servers (pure selection of the go-nfsv4 servers of one mount point among the children of this process)
  - spawn_unmount_watcher with an on_mounted closure and an optional appear bound
  - session_point (canonical mount point for each FUSE session, both systems)
  - a joined root on macOS answers its client when the volume appears (bound 30 s)
  - scripts/macos-mount-test/multi-mount.sh and its CI step "Multi-mount check (fskit)"
affects: [60-08, 61]
actuals:
  tokens: 6128
  tasks: 2
  commits: 4
plan_head_before: 7ff02d76465c4d9cdeda1092e86e1de84b57243e
plan_head_after: b6271b7c
tech-stack:
  added: []
  patterns:
    - "One answer slot (Arc<Mutex<Option<Responder>>>) for the exits of a join: volume seen, bound passed, session ended, client gone"
key-files:
  created:
    - scripts/macos-mount-test/multi-mount.sh
  modified:
    - crates/slicefs/src/fuset_watch.rs
    - crates/slicefs/src/unmount.rs
    - crates/slicefs/src/mount.rs
    - .github/workflows/macos-mounts.yml
key-decisions:
  - "The volume wait of a join is a MountJoiner field (appear_within, macOS only): Some(30 s) in run_mount, None in the join test hosts, whose serve step makes no FUSE session; with None the answer goes at ready, as on Linux"
  - "The first mount keeps no appear bound (None), as before; only a joined root ends its session when the volume does not appear in 30 s"
  - "own_servers filters `ps -axww -o pid=,ppid=,command=` lines by the parent pid, then reuses unmount::fuse_t_servers_of (now pub(crate)) for the go-nfsv4 command line"
  - "A joined mount on macOS sends the same line as a single mount: SliceFS mounted at <canonical mount point> (backend: fskit, fuse-t: x.y.z)"
requirements-completed: []
duration: 45min
completed: 2026-12-21
---

# Phase 60 Plan 07: macOS FSKit with two roots in one process Summary

On macOS, two roots of one store now run in one store process, each with its own FUSE-T server (go-nfsv4 child). The unmount watcher of a root ends only the server of its own mount point, every FUSE session gets the canonical mount point, and a joined root answers its client when its volume appears. The FSKit host script passes on this host.

## FSKit host script output (this host, macOS 26.2, FUSE-T 1.2.9, debug build of the tree of 4e325460: e6c2f238 plus the script)

```
run dir: <scratch>/fskit/mm-76295-3092722496
  a-mounted: ok
  b-mounted: ok
  b-mounted-line: ok
  go-nfsv4 children: process A 2, process B 0
  servers: ok
  a-sha: ok
  b-sha: ok
  own-files: ok
  b-exit: ok
  a-sha-after-b: ok
  a-new-file: ok
  a-servers-after-b: ok
  a-exit: ok
RESULT multi-mount-fskit: PASS
```

Negative check: with a temporary build whose watcher ends every go-nfsv4 child of the process (the old `go_nfsv4_children` behavior), the script fails with `FAIL: process A ended with the unmount of B` / `RESULT multi-mount-fskit: FAIL`. The file was restored with `git checkout -- crates/slicefs/src/fuset_watch.rs` and the binary was built again.

## Code points

- `own_servers` crates/slicefs/src/fuset_watch.rs:61; `end_own_server` :76; `spawn_unmount_watcher` :95 (closure `on_mounted`, `appear_within`).
- `fskit_mounted_line` crates/slicefs/src/mount.rs:2104, `no_volume_text` :2117, `APPEAR_WITHIN` :2130, the watcher of a join :2327, `session_point` :2461 (used by `serve`).

## Tests

- fuset_watch.rs: `only_the_own_server_of_the_mount_point_is_chosen` (pure, ps text with two children of one pid, one child of another pid, a non-server), `a_volume_that_never_appears_ends_the_watch_at_the_bound` (manual clock: the watch ends at 30 s, no `on_mounted`), `the_watcher_ends_at_once_on_stop` (adapted).
- mount.rs: `the_session_gets_the_canonical_mount_point` (a link gives its target; the mounted line keeps the given path; a path that does not resolve stays).
- `scripts/macos-mount-test/multi-mount.sh` (above).

## Checks run

- `cargo test -p slicefs --lib -- fuset_watch:: unmount:: mount:: store_host:: join_tests::`: 94 passed.
- `grep -c go_nfsv4_children crates/slicefs/src/fuset_watch.rs`: 0; `fuse_t_servers_of` in fuset_watch.rs: 2.
- Both facts checks (troubleshooting, reporting-bugs): ok.
- `scripts/safety/clippy.sh` (macOS, 1.100.0): first run found `needless_borrows_for_generic_args` at the new `Session::new` call; fixed in b6271b7c; second run `CLIPPY os=Darwin toolchain=1.100.0 result=ok`, `UNSAFE ... result=ok`.
- `run.sh multi-mount` (Linux FUSE, Docker) on the 60-07 tree: `RESULT multi-mount: PASS` (the Linux path of the join reply and the canonical session path).
- `scripts/macos-mount-test/multi-mount.sh` with `SLICEFS=target/debug/slicefs`: PASS (two runs after the line wait; see the deviation). The phase gate of 60-08 ran it again on the trees of 82d7548a and 74503550: PASS both times.
- Later fix, in the review of the phase (a22252df): `own_servers` keeps the command line after pid and ppid as it is, so a mount point with two spaces in a row still matches (test case added).

## Deviations from Plan

**1. [Rule 1] The script waits for the mounted line of B (up to 10 s).** The first run failed at `b-mounted-line` with all mounts working: the store process answers B when its watcher sees the volume, one poll (100 ms) after the volume appears in the mount table, and the script read the log of B before that. The wait has a bound.

**2. [Rule 1] The limits of the script were made shorter** (seed 30 s, clone 15 s, copies 20 s, reads 10 s), so that all bounds add up to 440 s plus 20 s for the EXIT trap, under the 8 min of the CI step. The plan bounds (30 s for each mount, 60 s for each unmount and each process end) stay.

**3. The volume wait of a join is injected (`appear_within`).** The join tests run on macOS too, with a serve step that makes no FUSE session; a watcher there would wait for a volume that never comes. `None` keeps the old answer at `ready` for these test hosts.

## Known Stubs

None.

## Threat Flags

None new: T-60-20 (only the children of this pid whose command line names the canonical mount point; unit test and the FSKit script with a negative check) and T-60-21 (canonical mount point for each session) are mitigated.

## Self-Check: PASSED

- Files and commits of this plan: FOUND (checked with git merge-base --is-ancestor).
