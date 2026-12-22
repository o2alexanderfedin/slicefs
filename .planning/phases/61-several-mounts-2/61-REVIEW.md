---
phase: 61-several-mounts-2
reviewed: 2026-12-22T06:00:43Z
depth: deep
files_reviewed: 41
files_reviewed_list:
  - .github/workflows/ci.yml
  - .github/workflows/macos-mounts.yml
  - crates/slicefs-cli/src/cli.rs
  - crates/slicefs-cli/src/cmd/mount.rs
  - crates/slicefs-cli/src/config_file.rs
  - crates/slicefs-cli/tests/crash_inproc/hosts.rs
  - crates/slicefs-cli/tests/crash_inproc/main.rs
  - crates/slicefs-cli/tests/crash_inproc/two_roots.rs
  - crates/slicefs-cli/tests/ctl_spool_tests.rs
  - crates/slicefs-cli/tests/follow_tests.rs
  - crates/slicefs-cli/tests/fuse_mount_tests.rs
  - crates/slicefs-cli/tests/report_tests.rs
  - crates/slicefs-cli/tests/s3_front_tests.rs
  - crates/slicefs-cli/tests/signal_tests.rs
  - crates/slicefs-cli/tests/store_spec_tests.rs
  - crates/slicefs/src/app.rs
  - crates/slicefs/src/collector.rs
  - crates/slicefs/src/config.rs
  - crates/slicefs/src/ctl.rs
  - crates/slicefs/src/fuset_watch.rs
  - crates/slicefs/src/gc.rs
  - crates/slicefs/src/mount.rs
  - crates/slicefs/src/pins.rs
  - crates/slicefs/src/report.rs
  - crates/slicefs/src/roots.rs
  - crates/slicefs/src/signals.rs
  - crates/slicefs/src/store_host.rs
  - crates/slicefs/src/unmount.rs
  - crates/storage-engine/src/conformance/mod.rs
  - crates/storage-engine/src/conformance/model.rs
  - crates/storage-engine/src/conformance/sim.rs
  - crates/storage-engine/tests/each_step.rs
  - crates/storage-engine/tests/model.rs
  - crates/storage-engine/tests/siblings.rs
  - scripts/docker-linux-test/gc-cut.sh
  - scripts/docker-linux-test/multi-mount.sh
  - scripts/docker-linux-test/run.sh
  - scripts/docker-linux-test/two-machine.sh
  - scripts/docs-quick-start.py
  - scripts/macos-mount-test/multi-mount.sh
  - scripts/storage-inventory.sh
findings:
  critical: 0
  warning: 4
  info: 6
  total: 10
  necessity: 0
status: issues_found
---

# Phase 61: Code Review Report

**Reviewed:** 2026-12-22T06:00:43Z
**Depth:** deep
**Files Reviewed:** 41
**Status:** issues_found

## Summary

Scope: `git diff origin/develop...HEAD -- crates scripts .github` on `gsd/phase-61-several-mounts-2`. Intent came from 61-CONTEXT.md (E1-E4, R1-R8) and the 61-01 to 61-13 SUMMARY files.

I found no Critical issue. These parts of the change hold up when I trace them:

- **E1 (GC beside several roots).** `gc_with` now runs only the readers check (`gc.rs:205`). The collector thread also runs only `readers_check` (`mount.rs:1031`). I found no other place that still counts roots. The engine proof (61-02 sibling run) and the R7 script `gc-cut.sh` both exist. The R7 script has a control step (`gc-frees-dropped-pack`), so the test can see a freed pack.
- **R3 (one collector per store process).** `use_collector` and `CollectorUse::drop` take only the leaf slot lock. The thread stops outside that lock. `Started::stop` drops the collector before the renew thread (`mount.rs:1697`).
- **R4 (renew from the branch open).** `RenewThread` stops on drop (`lease.rs:296`), so an early `?` return after the open does not keep renewing the lease. `a_failed_start_renews_nothing` covers this.
- **E4 (first commit at mount start).** The commit runs after the lease and before the host entry. A crash replay that commits first makes `state.head` Some, so it does not make a second first commit.
- **R1, E2, R2 (`.ref` files, MOUNT column, report).** The `.ref` files are 0600 and are written to a temp file, then renamed. `prepare` keeps them only for live locks, and `release` removes them. The JSON `schema` stays 2. `report` reads only lock IDs, probes and typed records. It never reads a lock body or a `.ref`, so no mount point or ref name can reach it. The `fuse_options` words are filtered by `report::fuse_word`, as before.
- **Unsafe code (R5).** The two `sysctl` calls in `unmount::argv_of` pass correct sizes. The buffer is cut to the size that the kernel wrote. `procargs2_argv` checks every index. A malformed blob gives `None`, and no server is chosen.
- **Tests.** The new tests use the ManualClock. Real time is used only as a watchdog (`recv_timeout` caps, `r4_end` poll pace). All new script waits have a bound.

The Warnings are about the stop and unmount paths of several mounts and the R8 run folder:

- The E3 "second signal exits at once" promise is not kept while the first-signal stop is still running (WR-01).
- `slicefs unmount` with no `--store` still finds daemons by splitting `ps` text at spaces, so R5 is only half fixed (WR-02).
- The new macOS `lsof` call in the unmount path has no time limit (WR-03).
- A relative run folder makes the place of `ctl/` depend on the current folder, which breaks the R8 invariant (WR-04).

## Warnings

### WR-01: A second signal cannot exit while the first-signal stop still unmounts (E3)

**File:** `crates/slicefs/src/signals.rs:154-160`, `crates/slicefs/src/store_host.rs:595-606`, `crates/slicefs/src/mount.rs:2031-2034`
**Issue:** The signal thread runs `on_stop(sig)` on the same thread that reads the pipe. `stopping = true; let busy = on_stop(sig);` runs synchronously, and the `if stopping { exit }` check is reached only at the next `read`. In a store process, `on_stop` is `signal_stop`. It runs one `unmount_or_gone` for each joined session and then for the own mount point. Each call runs up to three external commands (`fusermount3 -u`, `fusermount -u`, `umount`) through `Command::status()`, which has no time limit, and then `in_mount_table`.

Failure scenario: a store process has three mounts on macOS FUSE-T, and one session is wedged (its NFS `umount` blocks). The user sends SIGTERM, and `on_stop` blocks in `umount` of that mount point. The user then sends SIGTERM again (the documented escape hatch: "send the signal again to exit at once"). That byte waits in the pipe, so the process does not exit. The window grows with the count of mounts, because each unmount runs one after the other. With one mount, the window was one unmount. Now it is N unmounts.

**Fix:** Do not run the stop on the reader thread. Set `stopping` and hand `on_stop` to a helper thread, so the reader keeps reading:

```rust
stopping = true;
let job = std::sync::Arc::clone(&on_stop); // F: Fn + Send + Sync
std::thread::Builder::new().name("signal-stop".into()).spawn(move || {
    let busy = job(sig);
    eprintln!("{}", stop_text(sig, &busy));
})?;
// the loop goes on: the next byte exits at once
```

Also put a time limit on each unmount command, for example with `wait_timeout` on the child, so that one wedged mount point cannot stop the unmount of the others.

### WR-02: `unmount` with no `--store` still matches daemons by splitting `ps` text at spaces (R5 half fixed)

**File:** `crates/slicefs/src/unmount.rs:421-438` (used by `waits`, `unmount.rs:484-499`)
**Issue:** R5 fixed the FUSE-T server match by reading the real argv. But `daemons_of`, which gives the list of daemons for the new no-`--store` wait of E3 (`lock_in_daemons`), still uses `line.split_whitespace()` and compares single words with the mount point. This has two failure modes:

1. Mount point `"/w/p /w/q"` (a space): no word equals the mount point, so `daemons` is empty, `lock_in_daemons` finds nothing, and `wait_daemon(.., None, ..)` returns `Ok` at once. `slicefs unmount "/w/p /w/q"` prints success before the store process has done its final commit and freed the lease. A `slicefs mount` of the same branch right after it then meets a live writer. The module doc promises "Returns after the daemon has exited, so a new mount of the store can start".
2. `slicefs unmount /w/q`, where another store process (of another store) was started with mount point `"/w/p /w/q"`: its split words contain `/w/q`, so it is taken as a daemon. Its open files have no lock with the body `/w/q\n`, so `serving` is false and `wait_exit` waits 30 s for a process that does not end. The result is the false error "the SliceFS daemon (pid [...]) still runs 30 s later".

The FSKit script uses the space layout only in rounds 1-4, which pass `--store`. The no-`--store` rounds 5-7 use `pair` with mount points that have no space (`scripts/macos-mount-test/multi-mount.sh:198-200`), so no test covers this.

**Fix:** Choose daemon candidates by program name from `ps` as now, but compare the mount point against the real argv (`argv_of`, the R5 reader), as `fuse_t_servers_of` does:

```rust
let args = argv(pid)?;                   // real argv, exact bytes
let sub = args.iter().skip(1).find(|a| !a.starts_with(b"-"))?;
let at_point = args.iter().any(|a| points.iter().any(|p| trim_slashes(a) == trim_slashes(p.as_bytes())));
(sub.as_slice() == b"mount" && at_point).then_some(pid)
```

Add a round with a space in the mount point to the no-`--store` rounds (5-7) of the FSKit script and to the Linux `multi-mount.sh`.

### WR-03: The macOS `lsof` call of the no-`--store` unmount has no time limit and no `-b`

**File:** `crates/slicefs/src/unmount.rs:513-518` (called from `waits` at `:493` before the soft unmount, and from `serves_others` at `:547-551`)
**Issue:** `open_files` runs `lsof -n -P -w -p <pid> -Fn` with `Command::output()`, which has no time limit. Without `-b`, lsof calls `stat`/`lstat`/`readlink` on the mount table entries. The lsof man page ("BLOCKS AND TIMEOUTS") says these calls stall in the kernel on an NFS mount that does not answer, and that its own timers are "not wholly reliable". A FUSE-T mount is an NFS mount served by `go-nfsv4`. `slicefs unmount` is often run because a mount is stuck.

Failure scenario: the session of a FUSE-T mount is wedged, and the user runs `slicefs unmount <mp>` with no `--store`. `waits()` calls lsof on each daemon before it tries the soft unmount. lsof blocks on the dead NFS mount (at least its default 15 s `-S` timeout for each blocked call, possibly longer). `serves_others` then calls it again. Before Phase 61, the no-`--store` path ran no lsof at this point. This is also contrary to the phase goal of bounded waits.

**Fix:** Add `-b` (do not call kernel functions that can block) and run lsof with a hard time limit: spawn it, wait up to about 5 s, then kill it and treat the result as "no open files". Do the same for the `lsof +D` call of `kill_processes_at_mountpoint`.

### WR-04: A relative run folder makes the place of `ctl/` depend on the current folder (breaks R8)

**File:** `crates/slicefs-cli/src/config_file.rs:240-243`, `crates/slicefs-cli/src/config_file.rs:67` (key `run_dir`), `crates/slicefs/src/app.rs:257`
**Issue:** `default_run_dir` uses `XDG_STATE_HOME` and `HOME` as they are, and the key `run_dir` / `SLICEFS_RUN_DIR` is `PathBuf::from(v)` with no check. `HostPlaces::ctl_dir` then joins the digest to it. A relative value (for example `run_dir = "state"` in a config file, `SLICEFS_RUN_DIR=.run`, or a relative `XDG_STATE_HOME`, which the XDG spec says programs must ignore) gives a `ctl/` folder relative to the current folder of each command.

Failure scenario: the first `slicefs mount s3://b/p /m/a` runs in `~/x`, and a second mount of the same store runs in `~/y`. They find two `ctl/` folders, so the second mount starts a second store process. This is the situation that R8 is meant to prevent: no join, no D3 check, no cross-root dedup, and a second collector. `slicefs root commit`, `root list` (MOUNT column) and `unmount --store` from a third folder do not find the store process. The check of the old place (`check_old_place`) does not help, because the old place is not involved.

**Fix:** Ignore a relative `XDG_STATE_HOME` (XDG rule), and refuse a relative `run_dir` with a config error, or make it absolute once at load time (`std::path::absolute`). Add a unit test in `the_run_folder_has_a_key_and_a_default`.

## Info

### IN-01: Stale `allow(dead_code)` reasons: `Entry::mount_id` and `ctl::ctl_dir_of` are not used in production

**File:** `crates/slicefs/src/store_host.rs:226-227`, `crates/slicefs/src/ctl.rs:1579-1582`
**Issue:** Both have `#[allow(dead_code, reason = "61-08 and 61-09: root list and report ...")]`. 61-08 and 61-09 were built on the lock files (`live_mounts`, `mount_lock_ids`), not on these. `Entry::mount_id` is written in `register` and never read. `ctl_dir_of` is called only from a test (`mount.rs` `each_mount_has_its_ref_link_while_it_runs`). The reasons now describe work that did not happen.
**Fix:** Remove `Entry::mount_id` (and the `register` parameter). Make `ctl_dir_of` `#[cfg(test)]`, or remove it.

### IN-02: A short window with two collector threads in one store process (R3)

**File:** `crates/slicefs/src/store_host.rs:175-185`, `crates/slicefs/src/store_host.rs:273-279`
**Issue:** `CollectorUse::drop` sets `users` to 0, takes the thread and frees the slot lock. Then it stops the thread, which can wait for a running round to end. During that time, a joined writable root can call `use_collector`, see `thread: None`, and start a new collector. For that time, two collectors run in one process. The engine `gc/state` owner makes the second one skip with `BUSY_NOTE`, so data stays safe. But the "one collector per store process" invariant, and the `no busy note` assumption of `one_collector_per_store_process`, are broken for that window.
**Fix:** Keep a "stopping" handle in the slot, and have `use_collector` join it before it starts a new thread (outside the slot lock).

### IN-03: The collector lines carry the mount point of the root that started the collector

**File:** `crates/slicefs/src/mount.rs:1527`, `crates/slicefs/src/mount.rs:2407`
**Issue:** The one collector of the store process gets `args.lease.sink` of the first writable root that uses it. For a joined root, that sink prints `[<mount point>] ...`. If that root was the first writable one (for example, the first mount was a tag mount), every later `gc:` line of the store process has that mount point as its tag, also after that mount has ended. This is misleading in logs.
**Fix:** Give the host collector a sink of the store process (no mount point tag), not the sink of one root.

### IN-04: The refusal of the old `ctl/` place says "older SliceFS" also for the same release with no run folder

**File:** `crates/slicefs/src/ctl.rs:416-426`
**Issue:** The place of `ctl/` now depends on `HOME`/`XDG_STATE_HOME` of each command. A store process that this release started with no `HOME` (for example a system service) uses the old place. A later `slicefs mount` of the same store from a login shell probes that place, finds a live lock, and refuses with "a mount of this store by an older SliceFS runs on this machine". The refusal is correct (it stops a second store process), but the cause in the text is wrong. Other commands (`root commit`, `root list` MOUNT, `unmount --store`) from that shell look only in the new place and do not see the service's store process.
**Fix:** Say "a mount of this store with another run folder (or an older SliceFS)", and name the key `run_dir` in the text.

### IN-05: The endpoint key does not merge default ports or a missing scheme

**File:** `crates/slicefs/src/app.rs:199-226`
**Issue:** `normal_endpoint` lower-cases the scheme and host and removes trailing `/`. But `http://h` and `http://h:80`, and `h:9000` and `http://h:9000`, give different digests. Two mounts of one store that give the endpoint in two such forms get two `ctl/` folders and two store processes (as in WR-04, but less likely).
**Fix:** Parse the URL, add the default scheme and port, then build the key. Add the cases to `the_ctl_folder_of_a_url_store_is_keyed_by_the_store_not_by_the_local_dir`.

### IN-06: The in-process two-root crash test does not use a store process

**File:** `crates/slicefs-cli/tests/crash_inproc/two_roots.rs:125-145`, `crates/slicefs-cli/tests/crash_inproc/hosts.rs:142`
**Issue:** "Host A" is two independent mount-lite roots on one `App` and one fault. It has no `StoreHost`, no join, no shared sibling set and no shared collector. Host B also mounts each root alone. So `two_roots_replay_their_own_logs` shows that each journal replays only its own log, but it does not exercise the replay of a joined root in a store process after a crash of that process. That path is covered only by `mount.rs` `replay_keeps_its_lease` (no crash) and by `multi-mount.sh` step 6 (real kill, Linux only).
**Fix:** Change the module doc and the test names to say "two writers of one App". You can also add one round where host B mounts `crash` first and then joins `crash-b` through `start_in(.., HostRole::Joined(..))`.

## Fix status

Fixed on 2026-12-22 on `gsd/phase-61-several-mounts-2` (scope: all Warnings, Info items IN-01 and IN-03 to IN-06; IN-02 only if simple). One commit for each finding, plus docs commits.

| Finding | Status | Commit(s) | Test |
|---|---|---|---|
| WR-01 | fixed | ffd981bb | `signals::tests::a_second_signal_exits_while_the_first_stop_still_runs` (red before the fix: the second signal timed out); Linux `multi-mount.sh` `second-signal-exits-at-once` ok |
| WR-02 | fixed | 22d44b96 | `unmount::tests::a_mount_point_with_a_space_finds_only_its_own_daemon` (red before the fix); Linux `multi-mount.sh` step 9 (new); macOS FSKit round 5 now uses mount points with a space and checks that the last unmount returns after its process exited |
| WR-03 | fixed | 809e357f, 3209ea94 (a missing lsof prints no time-out note), d08bf25b (docs) | `unmount::tests::a_command_with_a_time_limit_gives_its_output_or_none`; the lsof open-files test passes with `-b` on macOS |
| WR-04 | fixed | be81161b | `the_run_folder_has_a_key_and_a_default` and `the_builder_sets_each_key` (red before the fix) |
| IN-01 | fixed | f3da5f23 | clippy (no dead code) |
| IN-02 | not fixed (documented) | - | - |
| IN-03 | fixed | 1e3e0d3f | none (the sink of a joined root writes to stderr; a test cannot read it) |
| IN-04 | fixed | 1dd3dc2b, 6079c552 (fact row F54) | `an_older_mount_in_the_old_place_is_refused`; `docs-check facts` of troubleshooting ok |
| IN-05 | fixed | 545012e7 | `the_ctl_folder_of_a_url_store_is_keyed_by_the_store_not_by_the_local_dir` (red before the fix) |
| IN-06 | fixed (docs only) | dfc7069d | - |

Notes:

- WR-01: the stop of the first signal runs on its own thread (started with the handlers), so the reader of the signal pipe exits at the second signal also while an unmount does not end. The reviewer also proposed a time limit for each unmount command. That is not done: E3 needs only the exit at the second signal, and a limit would also stop a slow unmount that works.
- WR-02: the candidates still come from the program name in `ps`; the subcommand and the mount point come from the real argv (`argv_of`, the R5 reader).
- WR-03: `lsof -b -p` and `lsof +D` run with a 5 s limit; lsof refuses `-b` with `+D`. With no answer in time, a note goes to stderr; the unmount then waits for each daemon of the mount point. A system with no lsof gets no note, as before. The time inventory lists the new wait as other-process.
- WR-04: a relative `run_dir` (file or variable) is a config error that names its source; `ConfigBuilder::build` also refuses it (new `config::check_run_dir`). A relative `XDG_STATE_HOME` (the XDG rule) or `HOME` is ignored. A relative path made absolute at load time would still depend on the current folder, so it is refused, not resolved.
- IN-02 is not fixed. The fix would make `use_collector` wait until the stopping collector thread ends, and that thread waits for a running GC round. So a joined mount would wait for a GC round (minutes on S3) before it starts. In the short window today, the engine `gc/state` owner makes the second collector skip with `BUSY_NOTE`, so no data is at risk.
- IN-05: an endpoint with no scheme gets no default scheme: the S3 client refuses it, so it opens no store.
- IN-06: the test names stay, because `ci.yml` runs them by exact name.
- 61-API-NOTES.md has items 14 to 16 for these changes (af:plain).
- After the push: `macos-mounts.yml` on the branch for "Multi-mount check (fskit)" (round 5 now uses mount points with a space) and "Report check (fskit)".

Checks on the final tree (macOS host and Linux Docker):

- `scripts/safety/clippy.sh` (RUST_STABLE=stable, macOS): ok, unsafe count ok (37 files, 180 tokens).
- `storage-inventory.sh` and `time-inventory.sh`: self-test and gate ok.
- `cargo test -p slicefs --lib`: 687 passed. `slicefs-cli` lib, `signal_tests`, `store_spec_tests`: ok.
- Linux (Docker, cache off): `cargo test -p slicefs --lib -- unmount:: signals:: config:: app::` 43 passed; `slicefs-cli` lib `config_file::` 21 passed.
- `run.sh multi-mount`: PASS (228 ok lines, no FAIL), also again on the final code (cache off).
- `SLICEFS_WORKERS=4 run.sh verify`: PASS (67 ok lines, no FAIL), also again on the final code. The first run hung in the build: the sccache server of the build cache ran `rustc +stable`, and rustup waited on a toolchain download (no CPU for 10 min). This is not from these fixes; filed as #749. The runs with `SLICEFS_CACHE_VOL=` (cache off) passed.
- Linux clippy: the Docker image has no clippy. The Linux build of the fixes showed one dead-code warning, `procargs2_argv` (R5, before these fixes); 93482758 gives it the dead-code allow off macOS, and the Linux build then has no warning in `crates/`.
- docs-check: `selftest`, `index`, `commands target/debug/slicefs`, `pages`, `inbound`, `stale` (0), `facts` (troubleshooting, reporting-bugs), `same-facts` for each af:plain text, `summary` of this file: ok.

## af:plain

| file | kind | af:plain | same-facts |
|---|---|---|---|
| docs/user/config.md | changed (WR-04: a relative run_dir) | yes | ok |
| docs/user/README.md | changed (WR-03: the 5 s limit of lsof) | yes | ok |
| docs/user/troubleshooting.md | changed (IN-04: the new refusal text) | yes | ok |

---

_Reviewed: 2026-12-22T06:00:43Z_
_Reviewer: Claude (gsd-code-reviewer)_
_Depth: deep_
