---
phase: 55-decoded-chunk-slot-and-cold-read-measurement
plan: 05
subsystem: research / read path measurement
status: complete
tags: [benchmark, cold-read, macos, fskit, fuse-t, READ-05]
requires: [55-04]
provides: [cold-read-macos.sh, cold-read-macos-raw.txt]
affects: [55-06]
tech-stack:
  added: []
  patterns: [direct read of the source next to each SliceFS read, fresh read-only FSKit mount per row]
key-files:
  created:
    - research_notes/SliceFS IO performance/cold-read-macos.sh
    - research_notes/SliceFS IO performance/cold-read-macos-raw.txt
  modified: []
decisions:
  - "Owner waived the quiet-machine gate on 2026-12-16: each macOS row has a direct dd read of the source on APFS right before the SliceFS read, the same purge state"
  - "macOS rows record the peak memory footprint of time -l next to the maximum RSS, because the maximum RSS counts freed MADV_FREE pages"
metrics:
  duration: "about 15 min of work; the measured run took 206 s"
  completed: 2026-12-16
estimate:
  tokens: 60000
  tasks: 2
actuals:
  tokens: 14000
  tasks: 2
  commits: 3
plan_head_before: c905d22d887ff51f3f93e85b4023f2298481bf1e
plan_head_after: 390816d9
---

# Phase 55 Plan 05: macOS FSKit cold-read baseline Summary

`cold-read-macos.sh` is the first macOS baseline of cold reads. Each row reads a file on a fresh read-only FUSE-T mount with the FSKit backend, right after a direct read of the same file on APFS. On macOS, SliceFS takes 5-6x the time of the direct read with 4/8/32 KiB chunks and 8-20x with 16 MiB chunks. The daemon CPU is 1.4-3.1 ms/MiB (4/8/32 KiB) and 4.5-16.3 ms/MiB (16 MiB). These rows are a new baseline. They are not comparable with the Linux rows.

## Owner decision (2026-12-16)

The owner waived the quiet-machine gate (load < 2.0) in favour of direct-vs-SliceFS rows: "you have busy machine - compare direct access vs access via slicefs". Each row reads the source file with the same `dd bs=1m` right before the SliceFS read. The host load is recorded only as information.

## Run

| Item | Value |
|---|---|
| Command | `timeout 9000 bash "research_notes/SliceFS IO performance/cold-read-macos.sh" target/release/slicefs <out>` (defaults: 3 rounds, 256 MiB, both profiles, both corpora, pools on and off; T 300 s, MAX_SECS 7200 s) |
| Binary | release build of `acc4e522` (the code of Phase 55 with the 55-04 pools-line fix) |
| Wall time | 206 s for 24 rows, 0 fails |
| Host 1-min load on the rows | 14.02-18.10; every 30 s during the run: 14.33-16.63 |
| purge | no (`sudo -n purge` needs a password) |
| macOS | 26.2, 32 CPUs |
| FUSE-T | 1.2.9 (`org.fuse-t.core` 1.2.9, `org.fuse-t.fskit` 1.2.9) |

## Method (also the METHOD line of the raw file)

- **Cold:** a new FSKit mount for each read. purge=no, so the backing bytes come from the file cache in both reads: the source file for the direct read, and the pack files that the writer mount just wrote for the SliceFS read. The ratio is the cost of the SliceFS path over the same cached bytes.
- **Daemon CPU:** `ps -o cputime` of the daemon before and after the read (10 ms steps). **Reader CPU:** user + sys of `dd` from `getrusage`.
- **Memory:** "maximum resident set size" and "peak memory footprint" of `/usr/bin/time -l` over the read-only mount, which only reads.
- **Text corpus:** a tar of `/usr/share /usr/lib /usr/libexec` plus `/usr/bin/*`. It is not the Linux text corpus.

## Results (medians of 3 rounds)

"time x" = SliceFS time / direct time. "cpu x" = (daemon + dd reader) / direct dd reader.

| profile | corpus | pools | direct MiB/s | SliceFS MiB/s | time x | daemon ms/MiB | cpu x | max RSS MiB | peak footprint MiB |
|---|---|---|---|---|---|---|---|---|---|
| 4/8/32 | rand | on | 4767 | 937.7 | 5.1 | 1.4 | 8.6 | 69 | 60 |
| 4/8/32 | rand | off | 5300 | 990.7 | 5.3 | 1.4 | 9.1 | 75 | 56 |
| 4/8/32 | text | on | 5069 | 843.8 | 5.9 | 3.1 | 17.9 | 101 | 63 |
| 4/8/32 | text | off | 5079 | 910.7 | 6.1 | 3.1 | 19.0 | 104 | 41 |
| 16 MiB | rand | on | 5079 | 646.0 | 7.9 | 4.5 | 26.6 | 543 | 211 |
| 16 MiB | rand | off | 5172 | 477.5 | 10.8 | 7.3 | 40.8 | 578 | 181 |
| 16 MiB | text | on | 5378 | 407.5 | 13.3 | 8.2 | 48.0 | 584 | 216 |
| 16 MiB | text | off | 4732 | 226.9 | 20.1 | 16.3 | 79.4 | 622 | 242 |

Findings:
- **Target of about 1 ms/MiB.** The best macOS row (4/8/32 random) is at 1.4 ms/MiB. Text with 4/8/32 KiB chunks and all 16 MiB rows miss it.
- **The slot hits only about half the time on macOS.** With 16 MiB chunks and pools on, `slots_hits` is 137-151 for 147-163 misses, about 300 slot lookups for one pass of 256 MiB. (Correction of 55-07: this text first said "the dd read and the cmp, so two passes". A trace of a 64 MiB read in 55-07 shows 64 READs of 1 MiB for the dd and no READ for the cmp, so on macOS only the dd pass reaches the daemon.) On Linux, the same rows had 3983-3997 hits for 202-232 misses for two passes. The cause was not examined here; 55-07 found it (`55-07-SUMMARY.md`). Pools on still saves 38-50% of the daemon CPU against pools off.
- **The maximum RSS overstates the memory.** With 16 MiB chunks it is 538-681 MiB. A probe of a 512 MiB read showed an RSS of 748 MiB but a physical footprint of 209 MiB (peak 235 MiB). In vmmap, 453 MiB of that RSS was "MALLOC_MEDIUM (empty)": pages that the allocator freed with MADV_FREE and that the kernel has not taken back yet. The live MALLOC_LARGE was 48 MiB, inside the 64 MiB slot cap. So the rows also give the peak footprint, 178-259 MiB.
  - That footprint still holds freed large blocks that are dirty ("MALLOC_LARGE (empty)", 156 MiB in the probe).
  - **The peak footprint grows with the file size. It is not flat.** One round, 16 MiB chunks, random data, pools on:

    | File | Peak footprint | Max RSS |
    |---|---|---|
    | 64 MiB | 83 MiB | 259 MiB |
    | 256 MiB | 180 MiB | 543 MiB |
    | 512 MiB | 212 MiB | 707 MiB |
    | 1024 MiB | 237 MiB | 894 MiB |

    The growth gets smaller as the file gets larger, but it does not stop by 1 GiB. (55-07: the cause is the macOS allocator, which keeps the freed buffer of each big chunk; fixed with a big set of reused buffers, see `55-07-SUMMARY.md`.)
  - The probe shows that most of the extra memory is freed blocks that the allocator keeps. The live large blocks were inside the slot cap. But this run does not prove that per-file daemon memory is bounded on macOS. It is in `deferred-items.md` for its own look, and it must be looked at before the 16 MiB profile is recommended on macOS.

## Checks

- Task 1: `bash -n` exits 0. The short run (`ROUNDS=1 MIB=32 PROFILES=4/8/32 CORPORA=rand CFGS=on MAX_SECS=500`) gives `run exit=0`, 1 complete MROW and 0 `CONTENT_MISMATCH`/`FAIL=`. `ro_pools` has the `slots_hits=` part.
- Task 1 acceptance: `/usr/bin/time -l` 5, `--backend fskit` 2, `cputime` 4, `pkill|pgrep|killall` 0.
- Task 2 verify: MROW 24; `CONTENT_MISMATCH|FAIL=|STOPPED` 0; host paths 0; METHOD 1.
- Task 2 acceptance: heading 1, `profile=1024/4096/16384` 12, `_slots_hits=` 24.
- After the run: no test mount is left (`mount | grep -c 'm[0-9]*-r[ow]'` prints 0) and no slicefs process is left.

## Deviations from Plan

**1. [Rule 1 - Bug] The mount wait did not see FSKit mounts**
- Found during: Task 1 (the first short run gave `FAIL=mount`).
- Issue: FUSE-T 1.2.9 shows an FSKit mount in mount(8) with the `/private` prefix. The helper copied from large-copy.sh looked only for the path without it.
- Fix: `mounted()` matches both forms (` on <dir> (`). In commit a56ac889.

**2. [Rule 1] Time stamps of the read come from one python process.** It runs dd as a child, so no python start is inside the timed part. The reader CPU comes from `getrusage`. In commit a56ac889.

**3. [Owner decision] A direct read next to each SliceFS read.** The plan had none. The MROW line has extra fields (`d_read`, `d_dcpu`, `ro_dcpu`, `ro_tx`, `ro_cx`) besides the plan's fields.

**4. [Rule 2] Peak memory footprint added (`ro_peakfp`).** The plan asked for the maximum RSS. That number counts freed MADV_FREE pages (see Findings), so the footprint sits next to it. Commit acc4e522.

The first full run (before deviation 4) also had 24 rows and 0 fails, in 209 s, with the same speeds. The raw file is the second run, which has the footprint.

## Commits

- a56ac889 feat(55-05): cold-read-macos.sh, a macOS FSKit cold-read baseline next to direct reads
- acc4e522 feat(55-05): macOS rows also record the peak memory footprint
- 390816d9 docs(55-05): macOS FSKit cold-read baseline, each row next to a direct read

## Self-Check: PASSED

- FOUND: research_notes/SliceFS IO performance/cold-read-macos.sh
- FOUND: research_notes/SliceFS IO performance/cold-read-macos-raw.txt
- FOUND: commits a56ac889, acc4e522, 390816d9 on the branch
