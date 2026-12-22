---
phase: 61-several-mounts-2
plan: 12
subsystem: Linux FUSE checks, S3 emulator driver
tags: [several-mounts, MULTI-03, R7, E1, gc-cut]
status: complete
requires:
  - phase: 61-11
    provides: ctl/ of an s3:// store in the run folder (the S3 form tests the final place)
provides:
  - scripts/docker-linux-test/gc-cut.sh, the named proof test of E1 (R7)
  - run.sh mode gc-cut, and gc-cut.sh in the smoke and all chains
  - two-machine.sh guest step gc-cut (s3:// store on the emulator)
affects: [61-13]
actuals:
  tokens: 6355
  tasks: 2
  commits: 5
plan_head_before: 320926ba97867ef88e1000d4ca305fc865472612
plan_head_after: e1f4ca8da5d4efa27255acb9442c043412e2d268
tech-stack:
  added: []
  patterns:
    - "A gc that cannot prove a lease dead is never killed in a test: a killed collector holds the gc state for expire; the test waits for its own exit after the mounts' gc ends the lease"
key-files:
  created:
    - scripts/docker-linux-test/gc-cut.sh
  modified:
    - scripts/docker-linux-test/run.sh
    - scripts/docker-linux-test/two-machine.sh
decisions:
  - "The uncommitted durable pack of R7 (a) is made as: A writes p.bin, fsyncs, deletes it and commits; the commit stores the pack and no commit names its data. In this build a pack reaches the store only at a commit (an fsync syncs the write log), so the plan's form (bytes grow before a commit) cannot occur"
  - "b-sibling-hit is checked at the commit of B (growth below 1 MiB), and gc-keeps-pack checks that the bytes did not drop by 15 MiB across the three gc calls"
  - "GC_BOUND: 30 s for a folder store (a call that frees something runs two rounds: 7 s measured, 6.5 s per round in the Phase 60 review; calls took 9 s with the host under load), 60 s on the emulator (longest call 31 s)"
metrics:
  duration: about 95 min (wall time, the Docker runs and the spikes included)
  completed: 2026-12-22
---

# Phase 61 Plan 12: The named proof test of E1, gc-cut.sh (R7) Summary

`scripts/docker-linux-test/gc-cut.sh` runs `slicefs gc --grace 0` in another process with another `--local-dir` (so it has no lock-file proof of any lease) three times beside two joined roots of one store, while B holds an uncommitted sibling hit on a pack that no commit names (A wrote the file, fsynced it, deleted it and committed), and a `--read-only` mount and a tag mount hold their commits. The pack stays, B's later commit adds 861 bytes (a hit, not a copy), every file reads back with its sha256, scrub is clean, and after B drops the file a GC frees 16.9 MB, so the test sees a freed pack. It passes on a folder store (`run.sh gc-cut`, in the `smoke` and `all` chains) and on an `s3://` store on the versitygw emulator (two-machine driver).

## Tasks

| Task | Name | Commit | Files |
|---|---|---|---|
| 1 | gc-cut.sh on a folder store; run.sh mode and chains | e13207a5 | gc-cut.sh, run.sh |
| 2 | The same proof on an `s3://` store on the S3 emulator | f103dae2 | two-machine.sh |
| fix | The gc bound covers two rounds (30 s, basis in the header) | 1e54136c | gc-cut.sh |
| fix | `stats` reads the small branch gc-a | e1f4ca8d | gc-cut.sh |

## Folder store (`timeout 2400 scripts/docker-linux-test/run.sh gc-cut`)

`RESULT gc-cut: PASS`, 47 `ok` lines, no FAIL, wall time 24 s (the script; the `run.sh` call adds the build and the 45 s container wait).

```text
  gc-c writer: after the dead-lease pass of the other --local-dir 'dce0e0bf...' (that gc still runs: yes), after the gc of the mounts 'null'
  gc-has-no-liveness-proof: ok
  bytes: before p.bin 3528, after the commit of A with no p.bin 16904446
  a-durable-pack-uncommitted: ok
  a-dropped-file: ok
  holds: ok
  gc time gc-other-1: 4 s / gc-other-2: 5 s / gc-other-3: 4 s  (each "gc: freed 0 packs, 0 bytes")
  gc-other-process: ok
  bytes: after the gc rounds 16904446
  gc-keeps-pack: ok
  bytes: after the commit of B 16905307
  b-sibling-hit (growth 861 bytes): ok
  files-after-gc-cut: ok
  scrub-after-gc-cut: ok
  bytes: after step 4 16905307, after the last gc 3872
  gc-frees-dropped-pack (freed 16901435 bytes): ok
RESULT gc-cut: PASS
```

gc times (folder store): gc-own-c 2 s, gc-other-c 3 s (from its start to its own exit), gc-other-1..3 4-5 s, gc-free-1 0-1 s; with the host under load (the full CLI test set ran beside it) gc-other-1..3 took 9 s each and the script 93 s. GC_BOUND 30 s: a gc call that frees something runs two rounds (7 s in multi-mount.sh `gc-beside-two-roots`; 6.5 s per round in the Phase 60 review CR-02), about twice two such rounds. PASS runs: 120 s bound (measure), 12 s, and 30 s (final, under load).

## S3 emulator (`TREE=small STEP_TIMEOUT=1800 timeout 5400 scripts/docker-linux-test/two-machine.sh versitygw`)

Exit 0; `TWO ok step=gc-cut` and `RESULT gc-cut: PASS` in its log:

```text
TWO ok step=m1-copy files=200 copy_s=8 hash=9ff2326f...
TWO ok step=s3-one-store-process
  gc time gc-own-c: 2 s / gc-other-c: 5 s / gc-other-1: 25 s / gc-other-2: 31 s / gc-other-3: 29 s / gc-free-1: 6 s
  bytes: before p.bin 52885135, after the commit of A with no p.bin 69788821
  bytes: after the gc rounds 69788821
  bytes: after the commit of B 69789683   (b-sibling-hit: growth 862 bytes)
  bytes: after step 4 69789683, after the last gc 52885423   (gc-frees-dropped-pack: freed 16904260 bytes)
  gc-cut wall time: 145 s
RESULT gc-cut: PASS
TWO ok step=gc-cut
TWO ok step=m2-read ... / kill-remount remount_ms=1119 / follow follow_ms=1984 / packs before=3 after=13
TWO ok server=versitygw tree=small hash=9ff2326f... m1_peak_rss_mib=90 m2_peak_rss_mib=43
```

GC_BOUND on the emulator: 60 s (about twice 31 s); first run with 120 s to measure (155 s wall, longest call 30 s), final run with 60 s.

rustfs (`TREE=small ... two-machine.sh rustfs`, with the final scripts): exit 0, `RESULT gc-cut: PASS`, `TWO ok step=gc-cut`, `TWO ok server=rustfs tree=small ...`; gc calls 2, 6, 25, 29, 29, 11 s (under the 60 s bound). The Boost tree form of the driver (`TREE=boost`, the default of storage-s3.yml) was not run here: its gc-cut times are not measured.

## Control (macOS FSKit, by hand)

The same unnamed pack with no write of B, beside the mounted A: `slicefs gc --grace 0` freed it at once, both with the `--local-dir` of the mount (`gc: freed 1 packs, 16901321 bytes`) and with another `--local-dir` as in step 3 (`gc: freed 1 packs, 16902913 bytes`). So in gc-cut the pack stays because of B's uncommitted sibling hit, not because of A's mount; gc-keeps-pack is a real check. (The control ran on macOS, the test on Linux.)

## Full test sets on the code of HEAD (after 61-10..12)

- `cargo test -p slicefs --lib` in three bounded runs: 204 + 154 + 326 = 684 passed.
- slicefs-cli, one cargo run per target (lib and bins, 82 test files, doc tests, `crash_inproc` and the examples): all 85 runs exit 0.
- After both, `~/.local/state/slicefs` does not exist: no test wrote into the state folder of the user (the real `HOME` of this host).

## Time of the CI linux job (advisory 1)

gc-cut.sh adds 24 s to the `run.sh smoke` and `run.sh all` chains (folder store). 61-13 adds up the `linux` job against its `timeout-minutes: 30`.

## Deviations from Plan

**1. [Rule 1 - Bug in the plan premise] The uncommitted durable pack.** The plan's step 2 (a) expects the physical bytes to grow by 15 MiB after A writes p.bin with fsync and before any commit. Measured on Linux (run.sh, `dd conv=fsync`, 60 s: bytes 3529 before and after) and macOS (FSKit, the write log `local/` grew 16 MiB, `pack/` did not): in this build an fsync syncs the write log, and packs reach the store only at a commit. Also, B's write of the same bytes before A's commit was a second copy (+16.1 MiB at B's commit), not a hit. The reachable state that matches R7 (a)+(b): A writes, fsyncs, deletes p.bin and commits (a pack of 16.9 MB that no commit names), then B writes the same bytes and does not commit (a sibling hit, 861 bytes at B's later commit). The step names of the plan stay; a-durable-pack-uncommitted now checks the growth at A's commit with no p.bin in the head. Two checks tell a hit from a copy: gc-keeps-pack (no drop of 15 MiB over the three gc calls) and b-sibling-hit (B's commit grows less than 1 MiB).

**2. [Rule 1] Step 0 kills no gc.** The plan's "bounded" gc of the other `--local-dir` waits `expire` (15 min) in step 7 of its round for the dead lease of gc-c, and a killed collector holds the gc state, so the next gc of any lease home waits `expire` too (seen in the first runs: every later gc call hit its bound). The step now starts that gc in the background, waits for its `expiry:` line (its dead-lease pass is done), checks that the lease of gc-c is still there and that the gc still runs, runs the gc of the mounts (its dead-lease pass ends the lease at once, row 1), and then waits for both gc processes to exit 0.

**3. [Rule 3] `timeout` cannot run a shell function.** The first draft called `timeout ... sl ...` (status 127); the slicefs calls are arrays (`SL`, `SLO`).

**4. The small file of A is committed before the read-only mount starts**, so the read-only mount holds a commit with that file (the plan listed the mounts first).

**5. [Rule 1] `stats` reads the small branch gc-a.** `stats` also walks the tree of its branch; in the driver the host branch holds the copied tree (the Boost tree in storage-s3.yml), so its 60 s bound could pass. The physical bytes are store-wide. Commit e1f4ca8d; the folder run and the versitygw run passed again after it (gc calls 27-30 s on versitygw).

**6. Doc claim filed as an issue.** docs/user/limits.md says a file of two roots is stored once "after its commit or an `fsync`"; the fsync half does not hold (deviation 1): https://github.com/o2alexanderfedin/slicefs/issues/747

## Known Stubs

None.

## Threat Flags

None. T-61-28: the named R7 test on a folder store in the CI chains and on the S3 emulator; the control and gc-frees-dropped-pack show the test sees a freed pack.

## af:plain

No docs page changed in this plan.

## Self-Check: PASSED

- Files: gc-cut.sh (new, executable), run.sh, two-machine.sh exist.
- Commits: e13207a5, f103dae2, 1e54136c, e1f4ca8d (and the first SUMMARY commit 6f884d70) are ancestors of HEAD.
