# Phase 30: fact check of docs/user/limits.md (DOCS-02)

One row per fact of `docs/user/limits.md` and of the README section
"Status and limits". "checked" means: the source was read on 2026-11-28 in
the worktree of plan 30-01 and it says what the page says. Issue rows were
read with `gh issue view` (read only).

## Status

| # | Fact | Source | Check |
|---|---|---|---|
| 1 | SliceFS is a preview | README.md@24d16aa:33 (old "Limits today"), REQUIREMENTS DOCS-01 | checked |
| 2 | The store format can change until the format freeze #156; #156 is open | `gh issue view 156` (OPEN, "decision: freeze the store format before first users") | checked |
| 3 | This release reads and writes store format 8 only | docs/user/upgrade.md:3; crates/slicefs-cli/src/header.rs:308, 315 | checked |
| 4 | An older store is refused and nothing in it changes | docs/user/upgrade.md:5-8; header.rs:308 (refusal text) | checked |
| 5 | No migration tool yet (#155) | docs/user/upgrade.md:18-20; REQUIREMENTS.md:49 | checked |

## Crash guarantees

| # | Fact | Source | Check |
|---|---|---|---|
| 6 | fsync returns after the log is synced up to the call | docs/design/write-log.md:21, 73; write-log.md:252-254 | checked |
| 7 | Every change before the fsync is durable, metadata included, for all files (one global log) | write-log.md:28, 252-254 | checked |
| 8 | fsyncdir and a commit also sync the log | crates/slicefs-cli/src/cli.rs:62-64; write-log.md:89, 544-545 | checked |
| 9 | macOS: a sync uses F_FULLFSYNC; plain fsync does not flush the drive cache | crates/chunk-store/src/pack_io.rs:544-551; crates/metadata/src/segment/writer.rs:179 | checked |
| 10 | Default log mode is per-op | crates/slicefs-cli/src/mount.rs:307, 311; cli.rs:62 | checked |
| 11 | per-op: a completed request survives a daemon crash (kill -9, panic, OOM kill) | write-log.md:541-545; cli.rs:62-64 | checked (by design; the crash tests check only the fsync rule, see 22) |
| 12 | flush-on-fsync and periodic: up to the last 4 MiB of records can be lost | write-log.md:546-556; cli.rs:65-72 | checked |
| 13 | Power loss loses the records after the last sync, in every mode | write-log.md:557 | checked (by design; not tested, see 34) |
| 14 | A commit runs every 30 s by default when something changed and syncs the log | crates/slicefs-cli/src/commit_timer.rs:31; cli.rs:88-90; write-log.md:89 | checked |
| 15 | A request in flight can apply in part (first part of a large write) | write-log.md:240-243 | checked |
| 16 | flush-on-fsync/periodic: a file can come back shorter, a correct first part | cli.rs:70-72; write-log.md:553-556 | checked |
| 17 | no-wal: testing only, data loss on crash | cli.rs:68 | checked |
| 18 | Replay loads the last root and re-runs the records after it, in order | write-log.md:59-66; crates/slicefs-cli/src/oplog.rs:211-212, 226-228 | checked |
| 19 | Replay stops at a bad CRC, a short read or an LSN gap; the records before it are kept | write-log.md:45-47, 168-169 | checked |
| 20 | A record that does not apply stops the mount with an error that names the record | oplog.rs:230-231, 247, 250 ("write log record {i} ... did not replay"); write-log.md:68-69 | checked (the code names the record index, the doc says LSN; the page says "names the record") |

## Crash tests

| # | Fact | Source | Check |
|---|---|---|---|
| 21 | Linux, Docker, store format 8, default settings | write-log.md:198-199, 379; scripts/docker-linux-test/crash.sh:189 (mount with no options); runs/crash/crash-kill-50.log:2-3 | checked |
| 22 | Four processes; ops create, write in place, append, truncate, rename, unlink, mkdir, rmdir, fsync | write-log.md:213-217; crash-kill-50.log:1 (`procs=4`) | checked |
| 23 | Crash at a random time | write-log.md:288-290; crash-kill-50.log:1 (`kill_ms=3000-75000`) | checked |
| 24 | Check: every change before the last fsync reply is there; no file, size or byte the process did not make | write-log.md:236-245 | checked |
| 25 | Check: scrub exits 0 and reports clean | write-log.md:274-275; crash-kill-50.log:313 (`scrub=clean`) | checked |
| 26 | Check: each snapshot has its recorded tree | write-log.md:282-285; crash-kill-50.log:313 (`snapshots=9/9`) | checked |
| 27 | kill mode: kill -9 of the daemon; stop mode: docker kill of the container | write-log.md:294-299 | checked |
| 28 | GitHub ubuntu-latest runner, 4 CPUs, 2026-11-29 | write-log.md:263, 384-386; crash-kill-50.log:2 (`cpus=4`); snapshot times 1795931977.. = 2026-11-29 UTC (`date -u -r`) | checked |
| 29 | crash kill 50 rounds PASS, 2154 s | .planning/phases/28-crash-and-soak-tests/runs/crash/crash-kill-50.log:342; 50 `result=PASS` lines | checked |
| 30 | crash stop 50 rounds PASS, 4584 s | runs/crash/crash-stop-50.log (last line `RESULT crash-stop: PASS rounds=50 time=4584s`); 50 `result=PASS` lines | checked |
| 31 | 20-minute soak, two 600 s cycles, PASS, VmHWM 92 and 97 MiB, cap 512 MiB, 1208 s | .planning/phases/28-crash-and-soak-tests/28-04-SUMMARY.md:58, 97, 104-113 (run m) | checked (summary only: the log of run m is not in the repo; runs/gate-28-04.log has the 4-cycle run, VmHWM 78..95, 494 s) |
| 32 | The 20-minute soak ran on a 32-CPU host | write-log.md:386-387 | checked |
| 33 | There is no result of a 2-hour soak yet | write-log.md:387; REQUIREMENTS.md:32, 81 (CRSH-03 open) | checked |
| 34 | Not a power-loss test: Docker shares the host kernel, the page cache survives | write-log.md:300-303 | checked |
| 35 | macOS is not in the crash tests | write-log.md:198-199 (Linux in Docker) | checked |
| 36 | Log modes other than per-op are not in the crash tests | crash.sh:189 (no `--wal-strategy`); mount.rs:307 | checked |

## Limits

| # | Fact | Source | Check |
|---|---|---|---|
| 37 | File size limit 1 TiB | crates/slicefs-cli/src/filesystem.rs:44 (`1 << 40`) | checked |
| 38 | A write or truncate past it fails with EFBIG | filesystem.rs:49-51 (`write_end`), 4279-4280; handlers.rs:1218 (test) | checked |
| 39 | FastCDC default 4/8/32 KiB | crates/chunk-store/src/lib.rs:110-112 | checked |
| 40 | `seed --chunk-profile` sets other sizes for a new store; the profile is fixed, another is refused | cli.rs:178-182 | checked |
| 41 | Name length 255 bytes | crates/metadata/src/store.rs:89, 222 | checked |
| 42 | Xattr name 1 to 255 bytes | crates/metadata/src/xattr.rs:34, 46-52 | checked |
| 43 | `--dirty-budget` default 64M, at least 4M, all open files | cli.rs:116-124; filesystem.rs:165, 170 | checked |
| 44 | `--dirty-limit` default 32M or the budget if less; not above the budget; one file changed in place | cli.rs:126-132; filesystem.rs:145 | checked |
| 45 | `--meta-cache-size` default 64M, the metadata node cache; a small cap is slower, no result changes | cli.rs:143-148; crates/metadata/src/store_io.rs:173 | checked |
| 46 | `--workers` default: Linux half the CPUs, 1..8; macOS 1 | crates/slicefs-cli/src/pool.rs:25, 94-106; cli.rs:150-154; crash-kill-50.log:2 (`cpus=4 workers=2(default)`) | checked |
| 47 | Each worker adds memory | pool.rs:23 | checked |
| 48 | A stream holds out-of-order writes up to a fixed 64 MiB window, whatever the limit is | filesystem.rs:53-55 (`REORDER_WINDOW`); cli.rs:129-131 | checked |
| 49 | `--cache-size` is accepted and has no effect | cli.rs:54-55 | checked |
| 50 | Default limits do not follow the container memory limit (#166) | `gh issue view 166` ("Today the daemon does not read this limit"); no `cgroup` in crates/slicefs-cli/src (grep) | checked |
| 51 | One mount per store at a time; a second mount is refused | crates/slicefs-cli/src/header.rs:668-671, 731-739; mount.rs:484 (every writable or snapshot mount takes the exclusive lock); `gh issue view 92` | checked |
| 52 | The lock is a flock on the store folder; no flock gives no lock | header.rs:668, 674-676 | checked |
| 53 | snapshot create and switch need an unmounted store | cli.rs:235; crates/slicefs-cli/src/snapshot.rs:46-56, 153-158 | checked |
| 54 | Snapshot list held whole in RAM | crates/metadata/src/store.rs:201 (`snapshots: Vec<SnapshotEntry>`); docs/design/limits.md:78-82 | checked |
| 55 | "Thousands of snapshots are no problem" is a design note, not measured | docs/design/limits.md:80; no test found | checked (worded as a design note) |
| 56 | No command deletes a snapshot (#90) | cli.rs:282-303 (Create, List, Switch only); `gh issue view 90` | checked |

## Platforms

| # | Fact | Source | Check |
|---|---|---|---|
| 57 | Linux supported with libfuse | README.md:53 | checked |
| 58 | macOS with FUSE-T 1.2.x, FSKit backend only; no SMB, no NFS | crates/slicefs-cli/src/backend.rs:23-25, 48-50 (one variant `Fskit`); mount.rs:681; README.md:52 | checked |
| 59 | FSKit needs macOS 26 or later and FUSE-T 1.2.0 or later | backend.rs:24, 137-147 | checked |
| 60 | Default workers on macOS 1, on Linux half the CPUs (1..8) | pool.rs:100-106 | checked (same as 46) |
| 61 | Windows not supported | README.md:54 ("Deferred"); no Windows code path in crates/slicefs-cli/src | checked |

## Scrub

| # | Fact | Source | Check |
|---|---|---|---|
| 62 | Scrub checks each stored object and lists the files a bad object damages | docs/user/scrub.md:3-4; cli.rs:249-254 | checked |

## Known issues

| # | Fact | Source | Check |
|---|---|---|---|
| 63 | #170: on a busy store a write waits and tries again for up to 60 s, then fails with EIO | crates/slicefs-cli/src/handlers.rs:390-412 (`handle_write_retrying`, "the write fails with EIO"); commit d0c0bd0; `gh issue view 170` | checked (the issue is open, but the plain EIO of a write is fixed; the page gives the retry rule) |
| 64 | #174: busy-store retry waits on the worker; with 1 worker the mount can give no answer for about 70 s; fsync, release, commit can still give EIO; on a slow disk the daemon can abort, ENOTCONN | `gh issue view 174` (warnings 1, 2; "Also open from #170"); handlers.rs:390-412 (the retry sleeps on the request thread) | checked |
| 65 | #166: low cgroup memory limit, OOM kill; defaults do not read the limit | `gh issue view 166`; no `cgroup` or `memory.max` in crates/slicefs-cli/src (grep) | checked |
| 66 | #207: GC and scrub decode one pack `.idx` whole; peak up to about 150 MB with tiny objects | docs/research/gc-memory.md:237-242, 289-291, 390-391; docs/user/scrub.md:42-43; `gh issue view 207` (item 4) | checked |
| 67 | #141: idle merge after 5 s can rewrite GBs of index on a very large store; new writes do not stop it | `gh issue view 141`; crates/chunk-store/src/index.rs:71 (`IDLE_MERGE_AFTER` 5 s) | checked (5 s in code; "not stopped by new writes" and "GBs" from the issue) |
| 68 | #196: kill() with pid 0 or -1 in unmount and the FUSE-T watcher | `gh issue view 196`; crates/slicefs-cli/src/unmount.rs:108-114, 129 and fuset_watch.rs:101-104 (no `pid > 1` check before `kill`) | checked |
| 69 | A snapshot that uses a bad object stays bad (no delete) | docs/user/scrub.md:187-190 | checked |
| 70 | GC does not remove damage; keeps a bad object in use; can copy the bad record to a new pack | docs/user/scrub.md:170-178; .planning/phases/29-scrub-damage-report/29-03-SUMMARY.md:121-136 (host run) | checked |
| 71 | setxattr ignores XATTR_CREATE and XATTR_REPLACE | crates/slicefs-cli/src/fuse_callbacks.rs:587-594 (`_flags`); docs/design/limits.md:132-134 | checked |
| 72 | The `--json` error line is not escaped, for each command | crates/slicefs-cli/src/main.rs:42, 52, 62 and five more (8 `eprintln!("{{\"error\": \"{e}\"}}")`, one per command); docs/user/scrub.md:147-149 | checked |
| 73 | An unknown `--wal-strategy` name is not refused; the mount uses per-op | mount.rs:306-312 (`_ => WalConfig::PerOp`); cli.rs:73-74 (no value parser); main.rs:27 passes it as is; no other check of the name in crates/slicefs-cli/src (grep) | checked |

## README "Status and limits"

| # | Fact | Source | Check |
|---|---|---|---|
| 74 | FUSE in user space: each request has a cost, slower than an in-kernel file system | README.md@24d16aa:32 (the old line it replaces) | checked (only source: the old README line) |
| 75 | Not yet a good fit for databases or VM images with heavy random I/O | README.md@24d16aa:34 (the old line it replaces) | checked (only source: the old README line) |
| 76 | Request workers: Linux default up to 8, macOS 1 (replaces "in progress (#22)") | pool.rs:100-106; `gh issue view 22` (CLOSED) | checked |

The other README lines reuse rows of the page: status and format (rows 1-3),
fsync (6-7), the crash tests (27, 29, 30, 34, 35), the file size (37-38),
one mount per store (51). The old line with the link to the format policy
in docs/design/store-format.md is not kept: the new section links to
docs/user/upgrade.md and to the page.

## Facts dropped or found wrong

- Dropped: "Entries in one directory: no limit". The only source is the
  design note (`docs/design/limits.md:18`); not needed on the user page.
- Dropped: "`F_FULLFSYNC` is configurable" (write-log.md:79-80). No mount
  option for it exists in cli.rs.
- Dropped: the sum "daemon memory is about `--dirty-budget` plus
  `--meta-cache-size`" (README.md:152). It is a README claim with no code
  or test row here; the page names each option as memory the daemon may
  use.
- Changed: #170 "a write can fail with EIO" (the issue title) is not true
  as is. Commit d0c0bd0 makes a write wait and try again for up to 60 s;
  only then EIO. The page gives that rule, with #174.
- Edge case not on the page: a store with a ro_compat feature mounts
  read-only with a shared lock (header.rs:668-671, mount.rs:490-491), so
  two such read-only mounts can run at the same time. The page says "one
  mount per store at a time".
- Not listed: #210 (open on GitHub, but fixed in phase 29: gc-memory.md
  "Scrub (#210)" and :303-306). #215, #157, #158, #159 are open but are the
  work of this milestone.
- Wrong in a doc: write-log.md:68-69 says a replay error names the LSN;
  oplog.rs names the record index ("write log record {i}").
- Wrong in a doc: docs/user/scrub.md:147-149 says the scrub error line is
  not escaped. The code (main.rs) does the same for all 8 commands.
- Stale in the README (outside the new section, not changed): "Multithreaded
  request handling is in progress (#22)" (#22 is closed; replaced in the
  new section); the "Architecture" paragraph says `DictMetadataStore`
  keeps the maps "in memory" (format 8 has prolly trees, none whole in
  RAM, docs/design/limits.md:7-9); the "Status" section ("1287 tests",
  2026-04-03) is old.
- Wrong in the code text: the refusal of a format 7 store (header.rs:308)
  says "Copy the files into a new store with the steps in
  docs/user/upgrade.md", but upgrade.md:18-20 says the steps come with
  #155.
- Wrong in the code text: the `--commit-interval` help (cli.rs:89) says
  "A crash loses at most about this much". With the default `per-op` log,
  a daemon crash keeps each completed request; the bound is true only for
  a power loss with no fsync.

## Update after PRs #222 to #224 (2026-11-29)

Some rows above describe lines that are no longer on the page: rows 31-33, 53, 56, 66, 69-70 and 72-73. The known issues that were fixed are removed from the page. The new lines and their sources:

| Fact | Source | Checked |
|---|---|---|
| A 2-hour soak passes: 12 cycles, 7231 s, VmHWM 68 to 88 MiB (first 76, last 82), cap 512 MiB | `.planning/phases/28-crash-and-soak-tests/runs/soak/soak-2h.log` (CI run 46304713880) | checked |
| `slicefs snapshot delete` needs an unmounted store | `crates/slicefs-cli/src/snapshot.rs` (`run_snapshot_delete`: the `mount.lock` check and `lock_offline`) | checked |
| The next `slicefs gc --full` frees the objects that only the deleted snapshot used | `scripts/docker-linux-test/snapshot-delete.sh` (`gc --full`, at least 3.5 MB freed); `.planning/debt-v2.3/snapshot-delete.log` | checked |
| A store has one writable root; more roots are a design only (#86) | `gh issue view 86` (open, design); no `root` command in `crates/slicefs-cli/src/cli.rs` | checked |
| The fixed known issues: `--json` escaping, `--wal-strategy` check, snapshot delete, the windowed `.idx` reads | `main.rs` `json_error`; `cli.rs` `value_parser`; `snapshot.rs`; `chunk-store/src/lib.rs` `idx_count`, `for_each_idx_window`, `IdxEntries` | checked |

The `--commit-interval` note above is fixed in `crates/slicefs-cli/src/cli.rs` (PR #222).
