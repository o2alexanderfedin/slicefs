---
phase: 30-limits-page
verified: 2026-11-30T01:06:43Z
status: passed
score: 3/3 must-haves verified
covered_files:
  - .planning/phases/30-limits-page/30-01-PLAN.md
  - .planning/phases/30-limits-page/30-01-SUMMARY.md
  - README.md
  - docs/user/limits.md
covered_digest: "v4:sha256:2037644f7a01c2ba93914fa4f8fcb59ee2cc8d56b7495a502afa982d2a0c511b"
behavior_unverified: 0
overrides_applied: 0
---

# Phase 30: Limits page Verification Report

**Phase Goal:** A user can read on one page what state the product is in, what a crash can and cannot lose, and what the limits are, and each fact on the page is checked (#158)
**Verified:** 2026-11-30T01:06:43Z (against HEAD 4eafc74, branch fix/active-idx-spill)
**Status:** passed
**Re-verification:** No. This is the first verification. The page changed after phase 30 (PRs #222 to #224), so the current page was checked again against the code, the tests and the run logs. During this run the working tree also got `M docs/design/write-log.md` and untracked 28/29 VERIFICATION files; these are not from this verifier. The `## Crash tests` anchor (write-log.md:196) was checked again after that change.

## Goal Achievement

### Observable Truths

The plan has no `must_haves` frontmatter. The truths are the 3 ROADMAP success criteria.

| # | Truth | Status | Evidence |
|---|---|---|---|
| 1 | `docs/user/limits.md` gives the status (preview, #156), the crash guarantees (write log, crash tests, with links), the limits (1 TiB EFBIG, FastCDC 4/8/32 KiB, memory options, 64 MiB reorder window, one mount per store), the platforms (Linux libfuse; macOS FUSE-T FSKit only, 1 worker; no Windows), and known issues with links | VERIFIED | Status limits.md:7-16; crash guarantees :18-95 (links to write-log.md#crash-tests); limits :97-143; platforms :145-151; known issues :158-185, each issue linked |
| 2 | Each fact on the page is checked against the code or a test, and the check names the source | VERIFIED | 30-FACTS.md (76 rows) for the phase-30 page; for the current page, the 42 facts in "Fact sample" below, with each number on the page, have a source named below. No fact is wrong. Every hunk changed since 30-FACTS.md is in the sample (facts 16-18, 32, 34, 35, 41). |
| 3 | README has a short "Status and limits" section with a link to the page | VERIFIED | README.md:31-38; link `[docs/user/limits.md](docs/user/limits.md)` at :38; it resolves |

**Score:** 3/3 truths verified (0 present, behavior-unverified)

### Fact sample (current page, HEAD 4eafc74)

Each number on the page is in this table. Line numbers are those read today.

| # | Page line | Fact | Source | Status |
|---|---|---|---|---|
| 1 | limits.md:9-10 | Preview; format can change until #156 | `gh issue view 156`: OPEN | OK |
| 2 | :11-13 | Reads and writes format 8 only; refuses older, changes nothing | header.rs:301-308 (refusal text); upgrade.md:3-8 | OK |
| 3 | :14-16 | No migration tool yet (#155) | `gh issue view 155`: OPEN ("copy path first, upgrade command later"); no migrate or upgrade subcommand in cli.rs (grep); no `scripts/migrate-store.sh`; only the test script `scripts/docker-linux-test/upgrade-copy.sh`, which runs the manual copy steps of upgrade.md:16-60 | OK |
| 4 | :26-27 | macOS sync uses F_FULLFSYNC | chunk-store/src/pack_io.rs:593-600; metadata/src/segment/writer.rs:179 ("`sync_all` is a full disk flush (F_FULLFSYNC on macOS)"); the WAL uses `sync_all` (metadata/src/wal/mod.rs:229, buffered.rs:280) | OK |
| 5 | :31 | Default log mode `per-op` | mount.rs:305-311 (`unwrap_or("per-op")`); cli.rs:62 | OK |
| 6 | :35 | flush-on-fsync/periodic lose at most the last 4 MiB | metadata/src/wal/mod.rs:37 (`BUFFER_CAP_BYTES = 4 MiB`); cli.rs:65-66, 70-72 | OK |
| 7 | :36 | Commit every 30 s (`--commit-interval`) | commit_timer.rs:31 (`DEFAULT_COMMIT_INTERVAL_SECS = 30`); cli.rs:94 | OK |
| 8 | :42-43 | `no-wal`: tests only, a crash loses data | cli.rs:68 | OK |
| 9 | :48-50 | Replay stops at bad CRC, short read, gap | metadata/src/segment/reader.rs:11, 77-78 | OK |
| 10 | :51-52 | A record that does not apply stops the mount, error names the record | oplog.rs:247, 250 ("write log record {i} ... did not replay") | OK |
| 11 | :56-58 | Crash tests: Linux Docker, format 8, defaults, 4 processes | crash-kill-50.log:1-3 (`procs=4`, `format: slicefs-store 8`, `commit_interval=default`) | OK |
| 12 | :64-65 | Checks scrub clean and snapshot trees | crash-kill-50.log: 50 of 50 round lines have `scrub=clean`; `snapshots=N/N` on each (0/0 up to 9/9) | OK |
| 13 | :72 | GitHub ubuntu-latest, 4 CPUs, 2026-11-29 | .github/workflows/crash.yml:56, 147, 240 (`runs-on: ubuntu-latest`); crash-kill-50.log:2 (`cpus=4`, kernel `7.0.0-1020-azure`, consistent with that runner); snapshot times 1795932662 and 1795935116 = 2026-11-29 06:11 and 06:51 UTC | OK |
| 14 | :76 | crash kill, 50 rounds, PASS, 2154 s | crash-kill-50.log last line `RESULT crash-kill: PASS rounds=50 time=2154s`; 50 `result=PASS` lines | OK |
| 15 | :77 | crash stop, 50 rounds, PASS, 4584 s | crash-stop-50.log last line `RESULT crash-stop: PASS rounds=50 time=4584s`; 50 `result=PASS` lines | OK |
| 16 | :79-80 | Soak: clean unmount and check every 600 s, reads VmHWM | crash.sh:25-30; soak-2h.log:2 (`cycle_secs=600`) | OK |
| 17 | :82-83 | Soak 2 h, 12 cycles, 7231 s, ubuntu-latest, 2026-11-29, PASS | runs/soak/soak-2h.log:2-3 (`soak_secs=7200 cycles=12`, `cpus=4`, azure kernel), last line `RESULT soak: PASS cycles=12 time=7231s`; crash.yml (`runs-on: ubuntu-latest`); `gh run view 46304713880`: success, created 2026-11-29T20:07:35Z | OK |
| 18 | :83-84 | Peak 68 to 88 MiB, first 76, last 82, cap 512 MiB | soak-2h.log `vmhwm cycles=76,82,80,86,84,81,88,81,68,80,81,82 first=76 last=82 max=88 cap=512` | OK |
| 19 | :103 | File size 1 TiB, EFBIG on write or truncate | filesystem.rs:44 (`MAX_FILE_SIZE = 1 << 40`), :3336, :3400, :4280 (EFBIG) | OK |
| 20 | :104 | FastCDC 4/8/32 KiB default | chunk-store/src/lib.rs:110-112 | OK |
| 21 | :104 | `seed --chunk-profile` for a new store; fixed for life | cli.rs:182-187 (seed help: "fixed when the store is made"); cli.rs:114-117 (mount never sets it) | OK |
| 22 | :105 | Name 255 bytes | metadata/src/store.rs:89 (`NAME_MAX = 255`) | OK |
| 23 | :106 | Xattr name 1 to 255 bytes | metadata/src/xattr.rs:34, 46-53 (empty refused, > 255 refused) | OK |
| 24 | :112 | `--dirty-budget` default 64M, at least 4M | cli.rs:128; filesystem.rs:165 (`DIRTY_BUDGET = 64 << 20`), :170 (`MIN_DIRTY_BYTES = 4 * REBASE_STEP`), :150 (`REBASE_STEP = 1 << 20`) | OK |
| 25 | :113 | `--dirty-limit` 32M or budget if less; not above budget | filesystem.rs:145 (`DIRTY_LIMIT = 32 << 20`); cli.rs:132-133, 275 (`DIRTY_LIMIT.min(budget)`); unit test at cli.rs:480-489 exists | OK |
| 26 | :114 | `--meta-cache-size` default 64M | cli.rs:152; metadata/src/store_io.rs:173 (`NODE_CACHE_BYTES = 64 << 20`); test `meta_cache_size_default_is_64_mib` exists (cli.rs:548) | OK |
| 27 | :115, :149-150 | Workers: Linux half the CPUs, 1..8; macOS 1 | pool.rs:25 (`DEFAULT_WORKERS_MAX = 8`), workers_for_cpus `(cpus / 2).clamp(1, 8)`, default_workers (macOS 1); crash-kill-50.log:2 (`cpus=4 workers=2(default)`) | OK |
| 28 | :117-119 | 64 MiB reorder window, not changed by `--dirty-limit` | filesystem.rs:55 (`REORDER_WINDOW = 64 << 20`, a const) | OK |
| 29 | :120 | `--cache-size` accepted, no effect | cli.rs:54-56 | OK |
| 30 | :121-122 | Defaults do not follow the container limit (#166) | no `cgroup` or `memory.max` in crates/*/src (grep: no match); #166 OPEN | OK |
| 31 | :129-132 | One mount per store; second refused; `flock` on the store folder | header.rs:668-676; #92 OPEN | OK |
| 32 | :133-134 | snapshot create, switch and delete need an unmounted store | snapshot.rs:12, 50-54, 154-158, 235 (each refuses on `mount.lock`); test `test_snapshot_delete_refuses_unknown_mounted_and_ambiguous` exists (snapshot.rs:498) | OK |
| 33 | :135-136 | Snapshot list whole in RAM; "thousands no problem" is a design note | metadata/src/store.rs:201 (`snapshots: Vec<SnapshotEntry>`); docs/design/limits.md:80 | OK |
| 34 | :137-138 | `snapshot delete` removes the record; next GC frees what only that snapshot used | snapshot.rs:218-222; scripts/docker-linux-test/snapshot-delete.sh:2-41 (frees about 4 MB, scrub clean). See Info 1. | OK |
| 35 | :138-140 | One writable root per store; more roots are a design only (#86) | docs/design/limits.md:21 ("Live roots per store: 1"); #86 OPEN ("design: multiple writable roots") | OK |
| 36 | :142-143 | Other limits (inode numbers, metadata entries, store header, tree nodes) in design/limits.md | docs/design/limits.md:16, 24-28, 88 | OK |
| 37 | :150 | macOS: FUSE-T 1.2.x FSKit only, macOS 26+, FUSE-T 1.2.0+, no SMB/NFS | backend.rs:3, 24-25 (one variant `Fskit`), 50, 99-111 (major >= 26), 137-147 ("Minimum required: 1.2.0") | OK |
| 38 | :160-167 | #170/#174: write retries up to 60 s, then EIO; with 1 worker no answer for about 70 s | filesystem.rs:295 (`STORE_BUSY_RETRY_MAX = 60 s`); chunk-store/src/lib.rs:462 (`STORE_WAIT = 10 s`): 60 + 10 = 70 s; handlers.rs:390-412 (retry on the request thread, then EIO); #170, #174 OPEN | OK |
| 39 | :171-173 | #141: index merge after 5 s pause | chunk-store/src/index.rs:71 (`IDLE_MERGE_AFTER = 5 s`); #141 OPEN | OK |
| 40 | :174-177 | #196: no PID check before kill in unmount and FUSE-T watcher | unmount.rs:109-114, 129 (`kill(pid, ...)` with any parsed pid); fuset_watch.rs:103-104; #196 OPEN | OK |
| 41 | :180-183 | GC keeps a bad object while a file or snapshot uses it; can copy the bad record | docs/user/scrub.md:170-182 (host test with `run.sh snapshot-delete`) | OK |
| 42 | :184-185 | setxattr ignores XATTR_CREATE / XATTR_REPLACE | fuse_callbacks.rs:587-596 (`_flags: i32` not used) | OK |

Removed known issues, checked as fixed:

| Removed item | Fix evidence |
|---|---|
| `--json` error line not escaped | main.rs:9-12 (`serde_json::json!`), commit df06a40 |
| Unknown `--wal-strategy` not refused | cli.rs:73 (`value_parser = [...]`); test `test_mount_refuses_an_unknown_wal_strategy` exists (cli.rs:328) |
| #90 no snapshot delete | `slicefs snapshot delete` (e6d637d, snapshot.rs:218) |
| #207 GC and scrub read one pack `.idx` whole | (evidence: commit messages and code comment pack_io.rs:172 "windows") commits b84931c (open reads `.idx` in windows), 1962689 (GC reads `.idx` in windows), 4eafc74 (no per-pack entry list in a writer or full GC). Scrub reads objects one at a time (scrub.rs:658-660); its only `.idx` read is the store open. #207 stays OPEN for the GC-mark items 1-2, which the page does not claim. |
| 20-minute soak and "no 2-hour result yet" | replaced by the 2-hour soak line (fact 17-18) |

### Required Artifacts

| Artifact | Expected | Status | Details |
|---|---|---|---|
| `docs/user/limits.md` | User page: status, crash guarantees, limits, platforms, known issues | VERIFIED | 185 lines, every section of DOCS-01 present |
| `.planning/phases/30-limits-page/30-FACTS.md` | Fact check with sources | VERIFIED (stale for new lines, see Info 3) | 76 rows, all `checked` |
| `README.md` "Status and limits" | Short section with link | VERIFIED | README.md:31-38 |

### Key Link Verification (relative links on the page)

| From | To | Status |
|---|---|---|
| limits.md:5, :143 | `../design/limits.md` | WIRED (file exists) |
| limits.md:13 | `upgrade.md` | WIRED |
| limits.md:95 | `../design/write-log.md#crash-tests` | WIRED (write-log.md:196 `## Crash tests`) |
| limits.md:125 | `../../README.md#dirty-data-mount-options` | WIRED (README.md:120 `### Dirty data (mount options)`; "Metadata cache" :139 and "Request workers" :149 also exist) |
| limits.md:156 | `scrub.md` | WIRED |
| limits.md:183 | `scrub.md#what-to-do-after-damage` | WIRED (scrub.md:162) |
| README.md:38 | `docs/user/limits.md` | WIRED |
| README.md:33 | `docs/user/upgrade.md` | WIRED |

All GitHub issue links (#86, #92, #141, #155, #156, #166, #170, #174, #196) point to issues that are OPEN today.

### Data-Flow Trace (Level 4)

Not applicable (documentation phase; no rendered dynamic data).

### Behavioral Spot-Checks

Step 7b: SKIPPED (documentation-only phase). Rust unit tests named above exist; they were not run in this verification. The crash and soak evidence is the committed run logs.

### Probe Execution

Step 7c: SKIPPED (no probe declared by the plan; documentation-only phase).

### Requirements Coverage

| Requirement | Source Plan | Description | Status | Evidence |
|---|---|---|---|---|
| DOCS-01 | 30-01-PLAN.md | `docs/user/limits.md` gives the status (preview; format can change until #156), the crash guarantees (write log and crash tests), the limits (1 TiB EFBIG cap, FastCDC 4/8/32 KiB default, memory options, 64 MiB reorder window, one mount per store), the platforms (Linux libfuse; macOS FUSE-T FSKit only, default 1 worker; no Windows), and known issues with links | SATISFIED | limits.md:7-16, 18-95, 97-143, 145-151, 158-185; facts 1, 5-18, 19-20, 24-28, 31, 37, 38-42 |
| DOCS-02 | 30-01-PLAN.md | Each fact on the page is checked against the code or a test, and the README has a short "Status and limits" section with a link | SATISFIED | 30-FACTS.md (76 rows) plus the 42-fact sample of the current page above (every number included), no wrong fact; README.md:31-38 with link at :38 |

No orphaned requirements: REQUIREMENTS.md maps only DOCS-01 and DOCS-02 to Phase 30.

### Anti-Patterns Found

| File | Line | Pattern | Severity | Impact |
|---|---|---|---|---|
| docs/user/limits.md, README.md | - | TBD/FIXME/XXX/TODO | none found | - |

### Info (not blocking)

1. limits.md:137-138 "The next GC frees the objects that only that snapshot used": the Docker test (snapshot-delete.sh:20, 35) uses `gc --full` only. A plain `gc` uses a Bloom filter mark (metadata/src/gc/mod.rs:32-35; cli.rs:203-205 "can keep a few dead objects"), so it frees all but a few. The line is true in substance; it could say "a full GC frees all of them".
2. docs/user/scrub.md:40-43 (a linked page, outside phase 30) says the scrub memory is mostly the index of one data pack, which grows with the objects of a pack. Commit b84931c now reads the `.idx` in windows at the open (scrub anon peak 45.4 to 27.7 MiB). The sentence and the "37 to 55 MiB" figure are likely stale. Check against docs/research/gc-memory.md before changing it.
3. 30-FACTS.md is not updated for the later edits: rows 31-33 (20-minute soak), 53 and 56 (snapshot delete), 66 (#207), 69-70 (GC damage text), 72-73 (`--json`, `--wal-strategy`) describe text that is no longer on the page, and the new lines (2-hour soak, snapshot delete, #86) have no row. This report's fact sample names the sources for the current lines.
4. The crash runs were made at rev c25f268 and the soak at rev 24406c5, before the #207 changes (1962689, 4eafc74). The page gives dates, not revisions, so it is not wrong. A commit note says 8 crash kill rounds passed after 4eafc74.

### Human Verification Required

None.

### Gaps Summary

No gaps. Every sampled fact on the current page, including every number, matches the code, a test or a committed run log. Every relative link and anchor resolves. The README section links to the page. The known issues that were removed are fixed in the code. The remaining issues are open on GitHub.

---

_Verified: 2026-11-30T01:06:43Z_
_Verifier: Claude (gsd-verifier)_
