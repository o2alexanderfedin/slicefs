---
phase: 55-decoded-chunk-slot-and-cold-read-measurement
plan: 04
subsystem: research / read path measurement
status: complete
tags: [benchmark, cold-read, linux, docker, READ-05]
requires: [55-03]
provides: [cold-read.sh, cold-read-linux-raw.txt, pools line of a read-only mount]
affects: [55-05, 55-06]
tech-stack:
  added: []
  patterns: [direct read next to each SliceFS read, two builds interleaved in one container run]
key-files:
  created:
    - research_notes/SliceFS IO performance/cold-read.sh
    - research_notes/SliceFS IO performance/cold-read-linux-raw.txt
  modified:
    - crates/slicefs/src/filesystem.rs
    - crates/slicefs-cli/tests/follow_tests.rs
decisions:
  - "Owner waived the quiet-machine gate (load < 2.0) on 2026-12-16: each row compares SliceFS with a direct read of the same file on the same machine at the same time; the two builds run interleaved in one container"
  - "The pools: line of a read-only (following) mount prints the counters of its current view, not of the placeholder store"
metrics:
  duration: "about 8 h wall (30 min gate wait, then a pause for the owner decision); the measured run took 850 s"
  completed: 2026-12-16
estimate:
  tokens: 60000
  tasks: 2
actuals:
  tokens: 21000
  tasks: 2
  commits: 4
plan_head_before: a2371efc829f6f64a56c6a5f65e24acb5f6a718d
plan_head_after: 019368ae
---

# Phase 55 Plan 04: Linux cold-read measurement Summary

`cold-read.sh` measures each cold SliceFS read next to a direct read of the same file, for the code after R1 and the code before the read plan, interleaved in one Docker run. With 16 MiB chunks and pools on, R1 reads 7.5x (random) and 11x (text) faster than before, at 6.6x and 7.5x less daemon CPU. With 4/8/32 KiB chunks the two builds are about equal. The target of about 1 ms/MiB is not met.

## Owner decision (2026-12-16)

The quiet-machine gate of Task 2 (host 1-min load below 2.0) failed on 30 checks over 30 min (host load 11.0-17.5, from processes that are not SliceFS). The owner waived the gate: "you do not need a quiet machine. all you need is to compare apples to apples". So:

- Each row has a direct read of the source file (the plain file system of `/work` in the same container, the same `drop_caches`, the same `dd bs=1M`) right before each SliceFS read: d1, then the writer-mount read, then d2, then the read-only-mount read.
- The two builds run in one container, row by row (after, before in odd rounds; before, after in even rounds), so that both see the same load. The before binary was built with `run.sh cold-read` from a detached worktree at `d695abdf` and copied out with `cold-read.sh --copy-bin`.
- The host load is recorded as information only (in the raw file, every 30 s).

## Run

| Item | Value |
|---|---|
| Command | `OUT=<dir> COMMIT=de6c70d0 BUILD=after COLD_READ_TIMEOUT=5400 timeout 6000 scripts/docker-linux-test/run.sh cold-read "research_notes/SliceFS IO performance/cold-read.sh" /out/full.txt /out/slicefs-before before d695abdf` (with `SLICEFS_TARGET_VOL=slicefs-target-54`) |
| Builds | after = `de6c70d0` (R1 plus the pools-line fix of this plan); before = `d695abdf` (the "before" commit of `read-plan-strace-raw.txt`; it resolved, no fallback) |
| Wall time | 850 s for 48 rows (24 per build) |
| Docker VM 1-min load on the rows | 0.48-2.56 |
| macOS host 1-min load during the run | 8.74-19.82 (30 samples) |
| Kernel | 7.2.12-orbstack, nproc 32 |

## Results (medians of 3 rounds; read-only mount, which only reads)

"time x" = median direct MiB/s / median SliceFS MiB/s. "cpu x" = (daemon + dd reader) / direct dd reader, in ms/MiB. The direct median is over the six direct reads of the group. This table is not the per-row paired ratio (`ro_tx`, `ro_cx` in the raw file, against d2 of the same row); for example 16 MiB rand off after is 30.0 here and a median `ro_tx` of 18.07 there. The direct reads vary a lot (see below), so the ratios are good only to about 2.5x: SliceFS at 64.9 and 65.1 MiB/s gets 30.0 and 49.5. Compare the two builds on the absolute SliceFS columns, which come from interleaved rows.

| profile | corpus | pools | build | direct MiB/s | SliceFS MiB/s | time x | daemon ms/MiB | cpu x | peak RSS MiB |
|---|---|---|---|---|---|---|---|---|---|
| 16 MiB | rand | on | after | 3122 | 536.7 | 5.8 | 2.4 | 8.5 | 36 |
| 16 MiB | rand | on | before | 3147 | 71.4 | 44.1 | 15.8 | 51.5 | 66 |
| 16 MiB | text | on | after | 2977 | 375.9 | 7.9 | 4.2 | 13.4 | 54 |
| 16 MiB | text | on | before | 1978 | 34.3 | 57.7 | 31.3 | 62.8 | 55 |
| 16 MiB | rand | off | after | 1946 | 64.9 | 30.0 | 28.4 | 52.5 | 37 |
| 16 MiB | rand | off | before | 3220 | 65.1 | 49.5 | 17.7 | 58.4 | 63 |
| 16 MiB | text | off | after | 1448 | 20.1 | 72.0 | 96.1 | 140.1 | 54 |
| 16 MiB | text | off | before | 1904 | 34.3 | 55.5 | 31.2 | 57.5 | 55 |
| 4/8/32 | rand | on | after | 3220 | 589.9 | 5.5 | 2.3 | 8.7 | 13 |
| 4/8/32 | rand | on | before | 3261 | 594.0 | 5.5 | 2.4 | 9.2 | 14 |
| 4/8/32 | text | on | after | 2722 | 455.5 | 6.0 | 3.5 | 10.6 | 13 |
| 4/8/32 | text | on | before | 3141 | 399.4 | 7.9 | 4.2 | 14.3 | 14 |
| 4/8/32 | rand | off | after | 3103 | 583.1 | 5.3 | 2.5 | 8.9 | 13 |
| 4/8/32 | rand | off | before | 3240 | 556.5 | 5.8 | 2.6 | 9.6 | 13 |
| 4/8/32 | text | off | after | 2214 | 303.3 | 7.3 | 5.7 | 11.3 | 14 |
| 4/8/32 | text | off | before | 3180 | 305.5 | 10.4 | 5.8 | 19.6 | 14 |

The writer-mount reads (the method of the earlier ab.sh rows) give the same picture, for example 16 MiB rand on: after 401.9 MiB/s at 3.2 ms/MiB, before 62.3 MiB/s at 19.3 ms/MiB. All per-row values are in the raw file.

Findings:
- **The slot works on the read-only mount.** In the full run, the after rows with 16 MiB chunks and pools on show `slots_hits` 3983-3986 for 229-232 misses (random) and 3997 for 202 misses (text). These counts cover the dd read and the cmp, so two passes of 256 MiB. There were 0 evictions.
- **Target of about 1 ms/MiB: not met.** The best daemon CPU is 2.3-2.5 ms/MiB (random), and 3.5-4.2 ms/MiB for text.
- **Regression with pools off and 16 MiB chunks.** Since plan 55-03 the `pools` key also switches off the slot, so each 128 KiB READ decodes a whole chunk. Before, the per-reader slot was on with pools off too. Text costs 96.1 ms/MiB after against 31.2 before, and random costs 28.4 against 17.7. This is the pools-off setting only. The default (pools on) is 7.5x faster than before. (Fixed in 55-07, 10d46ebd: `pools = off` keeps the slot. Not measured again: the owner dropped the 16 MiB measurements on 2026-12-16; the proof is a counter test, see `55-07-SUMMARY.md`.)
- **The direct reads are bimodal (about 1.2-1.5 or 3.0-3.4 GB/s), and the cause is not known.** It is not a random effect: one group is tight over all three rounds (4/8/32 text off after, d1 1280-1306 MiB/s). A cache of the VM disk image on the host is possible, but it was not tested. So the ratios move with the direct read. The SliceFS rows are steady: for example, 16 MiB text on after is 374.3-377.6 MiB/s.

## Checks

- `bash -n cold-read.sh`: exit 0.
- Task 1 verify 2 (short run, 590 s bound): `run exit=0`, 1 complete ROW, 0 `CONTENT_MISMATCH`/`FAIL=`.
- Task 1 acceptance greps (final script): `run.sh cold-read` 2, `drop_caches` 3, `--read-only --follow-interval 0` 2, `VmHWM` 3, `pkill|pgrep|killall` 0.
- Task 2 verify: after rows 24, before rows 24, `CONTENT_MISMATCH|FAIL=` 0, host paths 0; `git worktree list | grep -c slicefs-55-base` 0.
- Task 2 acceptance: after heading 1, before heading 1, `profile=1024/4096/16384` 24, `ro_pools=...slots_hits=` 24.
- `follow_tests`: 19/19 pass; clippy `-D warnings` on slicefs and slicefs-cli: clean.
- Cleanup: before worktree removed, volume `slicefs-target-55base` removed, no `slicefs-fusetest` container left.

## Deviations from Plan

**1. [Rule 1 - Bug] The pools line of a read-only mount showed only zeros**
- Found during: Task 1 (the short full-matrix pre-flight).
- Issue: a following (read-only) mount printed the counters of its placeholder in-memory store at unmount. Its reads go to the views, so every count (decompress, buffers, slots) was 0.
- Fix: `pools_line()` returns the line of the current view when the mount follows. All views open their store through the same `App`, so that line has the counters of all views. A new test, `the_pools_line_of_a_follower_counts_the_reads_of_its_views`, failed before the fix and passes after it.
- Files: `crates/slicefs/src/filesystem.rs`, `crates/slicefs-cli/tests/follow_tests.rs`. Commit: dfc6b1ed.

**2. [Owner decision] The quiet gate was replaced by direct-vs-SliceFS rows and interleaved builds**
- The plan ran the two builds one after the other on a quiet machine. The gate failed, and the owner waived it (see above).
- So `cold-read.sh` got direct reads, ratios, the dd reader CPU, a second binary and `--copy-bin`. The ROW line has more fields than the plan's format. All the fields of the plan are still on it, and the plan's checks still match.
- The raw file has one interleaved output under both headings, not two outputs. The before binary came out of its own target volume through `--copy-bin`, so no extra Docker mode was needed. Commit: de6c70d0.

**3. [Rule 1] VmHWM is read after the cmp, as in ab.sh** (before the first commit, so no separate commit).

The before build has the old pools line (a placeholder store, all zeros, no slots part), as expected. Its rows carry no slot counters.

## Commits

- f5951cfb feat(55-04): cold-read.sh, the cold-read benchmark of the writer and a read-only mount
- dfc6b1ed fix(55-04): the pools line of a read-only mount counts the reads of its views
- de6c70d0 feat(55-04): cold-read.sh reads each file direct next to SliceFS, builds interleaved
- 019368ae docs(55-04): cold-read rows on Linux, after R1 and before, each next to a direct read

## Self-Check: PASSED

- FOUND: research_notes/SliceFS IO performance/cold-read.sh
- FOUND: research_notes/SliceFS IO performance/cold-read-linux-raw.txt
- FOUND: commits f5951cfb, dfc6b1ed, de6c70d0, 019368ae on the branch
