---
phase: 29-scrub-damage-report
plan: 03
subsystem: scripts/gc-memory, scrub memory measurement
status: halted
halt_reason: "memory pass rule FAIL (Task 1 step 6): stop and report; Task 2 not started"
tags: [scrub, memory, "#210", gc-memory]
requires: [29-02]
provides:
  - "GCMEM_SCRUB_ONLY=1 in scripts/gc-memory (clean and damaged scrub, scrub table, rev line)"
  - "run.sh: --init, GCMEM_SCRUB_ONLY and GCMEM_REV passed to the container"
  - "runs/gc-memory-scrub.log: the measured run at 30,000 and 300,000 files"
affects: [docs/research/gc-memory.md, docs/user/scrub.md]
tech-stack:
  added: []
  patterns:
    - "meas WANT_RC: a step whose expected exit status is not 0"
key-files:
  created:
    - .planning/phases/29-scrub-damage-report/runs/gc-memory-scrub.log
  modified:
    - scripts/gc-memory/measure.sh
    - scripts/gc-memory/run.sh
decisions:
  - "Stop after Task 1 step 6: the research doc section, docs/user/scrub.md, the gate log and the phase gate are not done, because their text depends on the owner decision about the FAIL"
  - "The damaged scrub also runs in the old mode (after the rehash); checked on the host at 20 files: one match, exit 1, both paths"
requirements: []
metrics:
  duration: "about 12 min"
  completed: 2026-11-29
estimate:
  tokens: 90000
  tasks: 2
actuals:
  tokens: 6000
  tasks: 1
  commits: 2
plan_head_before: 03f81541de2d23934911231e1a2c3f654ee6bada
plan_head_after: db45ee41bcbb766c8a8afed2dad25ffa88c6a33d
---

# Phase 29 Plan 03: Scrub memory rows, user doc and phase gate Summary

The memory script now measures a clean and a damaged `slicefs scrub` at each file count. The measured run at 30,000 and 300,000 files works as planned: the damaged scrub exits 1 and names file N/2 under `live:` and `snapshot 1:`. But the memory pass rule of the plan FAILS for both scrub columns. As step 6 says, the plan stops here: Task 2 (user doc, gate) is not started, and the research doc is not changed.

## Result of the pass rule: FAIL

Rule (fixed in the plan before the run): anon at 300k <= 1.25 x anon at 30k + 8 MiB, for the clean and for the damaged scrub.

Measured run (`GCMEM_SCRUB_ONLY=1 timeout 900 scripts/gc-memory/run.sh 30000 300000`, rev 5fc1a20, about 1 min, rc=0):

| N files | snapshots | store MiB | objects verified | scrub RSS (anon) MiB / wall s | scrub MB/s | damaged scrub RSS (anon) MiB / wall s | bad objects |
|---|---|---|---|---|---|---|---|
| 30000 | 1 | 16.4 | 120002 | 29.0 (22.1) / 0.46 | 37.5 | 29.3 (22.2) / 0.94 | 1 |
| 300000 | 1 | 205.6 | 1200002 | 97.0 (45.4) / 6.39 | 33.7 | 96.7 (44.8) / 11.88 | 1 |

| Scrub | anon 30k | limit | anon 300k | Result |
|---|---|---|---|---|
| clean | 22.1 MiB | 35.6 MiB | 45.4 MiB | FAIL |
| damaged | 22.2 MiB | 35.75 MiB | 44.8 MiB | FAIL |

Machine (script output): OrbStack Linux VM, 32 CPUs, 16 GiB RAM.

### The heaptrack run at 300,000 files

`GCMEM_SCRUB_ONLY=1 GCMEM_HEAPTRACK=1 timeout 3000 scripts/gc-memory/run.sh 300000` (rev 5fc1a20, rc=0). Not committed (not in `files_modified`); the parts that matter are here.

- Clean scrub of the same store size: anon 37.3 MiB, wall 5.94 s. Damaged scrub: anon 55.0 MiB, wall 10.86 s.
- Heaptrack, clean scrub: peak heap 60.22 MB, peak RSS 101.02 MB (with heaptrack overhead), run time 12.7 s.
- Sites at the heap peak (crate lines only, the first 3 frames):

```
36.07M peak memory consumed over 10877788 calls from
34.67M consumed over 1 calls from:
      at crates/chunk-store/src/lib.rs:1579      (decode_index of a pack .idx, in ChunkStore::load)
      at crates/chunk-store/src/lib.rs:1512      (ChunkStore::open_with)
      at crates/slicefs-cli/src/content.rs:372   (the read-only open of the store)
1.31M consumed over 1 calls from:
      at crates/chunk-store/src/run.rs:769       (Bloom filter of an index run)
      at crates/chunk-store/src/index.rs:440
      at crates/chunk-store/src/index.rs:398
80.82K consumed over 1 calls from:
      at crates/chunk-store/src/run.rs:755
24.08M peak memory consumed over 117 calls from
24.08M consumed over 1 calls from:
      at crates/chunk-store/src/pack_io.rs:427   (fs::read of the .idx file)
      at crates/chunk-store/src/lib.rs:1578
      at crates/chunk-store/src/lib.rs:1512
```

- About 58.8 MB of the 60.2 MB heap peak is two allocations in the store open: the `.idx` bytes of one pack (24.1 MB) and its decoded entries (34.7 MB). The next site is 1.3 MB. No site of `scrub.rs`, of `scrub_objects` or of a sorter is in the list at the peak.

### What this means (evidence, and what is not measured)

- Two claims, kept apart:
  - Rule 12 (no scrub state grows with the object count): the heaptrack sites support it. The scrub walk, the sorters and the report are not at the peak.
  - The plan's pass rule (process anon): it fails. The open of the store is part of the process.
- The `.idx` read and decode at the open is the known item 1 of the #207 section of `docs/research/gc-memory.md` ("Per pack: the `.idx` read and decode ... This part has the limit of one pack, up to about 150 MB with tiny objects"), and its "Not done" item ("`.idx` decode in windows"). "Bounded by one pack" is that doc's statement; this run did not measure it. At 30k files the store is 16.4 MiB (one pack, partly full); at 300k it is 205.6 MiB, so the decoded pack is larger.
- Not measured: a heaptrack run at 30,000 files, which would show which site grew from 30k to 300k. I did not run it (the plan allows one heaptrack run). It is a short run if the owner wants it.
- Instrument: the anon sampler is not precise enough for an 8 MiB margin.
  - The two runs at 300k on stores of the same size gave 45.4 and 37.3 MiB (clean) and 44.8 and 55.0 MiB (damaged).
  - On the same clean scrub, heaptrack saw a heap peak of 60.22 MB while the 50 ms sampler read 37.3 MiB. So the sampler misses a short peak.
  - The 30k clean scrub ran 0.46 s, so its anon value is a lower limit too.
  - All four 300k samples are above the limit, so these limits of the instrument do not change the FAIL.
- Owner choices (not made here): fix the open of the store (windowed `.idx` decode, a change in `crates/chunk-store`); or change the rule (for example a rule on the heaptrack heap of the scrub sites, or a larger base N so that the fixed buffers are full at both sizes). Per the plan, I did not change the rule.

## GC on a damaged store (Task 2 step 3, done early on the host)

Debug binary, a store with `a.txt` (`file 1`) and `b.txt` (`file 2`); the last digit of the stored content of `a.txt` changed in the `.pack`:

```
scrub     want=1 got=1   (bad objects 1, live: /a.txt)
gc        got=0          (kept 14 objects, removed 0; packs: compacted 1)
scrub     want=1 got=1   (the same object, live: /a.txt)
gc --full got=0          (kept 14, removed 0; compacted 1)
scrub     want=1 got=1   (the same object, live: /a.txt)
```

- GC keeps a bad chunk that a file still uses: the mark gives the chunk ID without a read of the chunk (`for_each_file_object`).
- The compaction copied the bad record as it is to the new pack (two matches of `file 2` in pack 3 after the GC), so the damage stays visible to scrub. No finding: GC does not hide the damage.
- From the code (not run): a bad manifest node stops the mark (`GC mark: object ..` error), so the GC deletes nothing and exits with an error.

## Commits

| Task | Commit | Message |
|------|--------|---------|
| 1 | 5fc1a20 | feat(29-03): gc-memory script measures a clean and a damaged scrub |
| 1 | db45ee4 | docs(29-03): scrub memory run at 30,000 and 300,000 files (rev 5fc1a20) |

## Verification

- `bash -n` on `measure.sh` and `run.sh`, `/bin/bash -n` on `run.sh`: syntax-ok.
- `GCMEM_SCRUB_ONLY` in `measure.sh` and in `run.sh`, `--init` in `run.sh`: present.
- Smoke run at N = 1000 (rc=0): the first line `# rev=5fc1a20`; one match of the plant (the tiny content is stored as-is); `live: /d00000/f500` and `snapshot 1: /d00000/f500`; one table row with `bad objects` 1; no `want exit` and no `plant:` line.
- Measured log: `## N=30000` and `## N=300000`; `# scrub: rc=0` and `# scrub-damaged: rc=1` at each N; `live: /d00015/f15000`, `snapshot 1: /d00015/f15000`, `live: /d00150/f150000`, `snapshot 1: /d00150/f150000`; two table rows; no `want exit`, no `plant:` line; 0 host paths.
- The old mode (no switch) was not run in Docker. On the host at 20 files, the plant after `rehash --to sha256` found one match, and scrub exited 1 with both paths.
- Not done (the plan stopped): the scrub section of `docs/research/gc-memory.md`, `docs/user/scrub.md`, the help and doc diff, `runs/gate-29-03.log`, and the phase gate (`cargo test --workspace`, the clippy gate). No file under `crates/` changed, so no workspace run was needed for the commits (rule 2).

## Deviations from Plan

1. **Stopped at Task 1 step 6 (FAIL).** As the plan says. Steps 7 and 8 (the research doc section) and Task 2 are not done. See Decisions.
2. **Target volume.** The launch note said to use the `slicefs-target` volume where the script allows it. Rule 7 says to keep the default volumes, so `SLICEFS_TARGET_VOL` was not set. The default `slicefs-gcmem-target` did not exist, so the smoke run made it and did a cold release build (quick in this run).
3. **Branch check.** The generic per-commit allow-list wants `agent-*` branches. Rule 1 names `exec/29-03`, so each commit asserted `HEAD == exec/29-03` (as in 29-02).
4. **One wait loop.** For the heaptrack run I used one `until grep -q '^rc=' ...; do sleep 5; done` with a 600 s timeout, in place of a wait for the notification only (rule 5).

## Decisions (rule 15)

- Stop before the research doc section: its text (the result, what is left) depends on what the owner decides about the FAIL. This is cheap to overrule: the table and the numbers are in this SUMMARY and in the log.
- Still pending, from 29-02: the "Not done" item of `docs/research/gc-memory.md` still names `collect_content_keys` as the scrub memory problem. That text is stale since 29-01; fix it with the scrub section.
- `meas` has `WANT_RC` (default 0). The damaged scrub sets it to 1, so its exit 1 is not printed as a failure. The check of the paths is separate and prints `# scrub-damaged: want exit 1 and the paths of <path>, got <rc>`.
- `scrub MB/s` uses the store size measured just before the clean scrub (`du -sk`), in MB of 10^6 bytes; `-` if the wall time is 0.
- The plant is a `python3 -I` program in `measure.sh` that reads each `.pack` once and needs exactly one match of `file <i>` and a newline.

## Known Stubs

None.

## Threat Flags

None. T-29-10: the damage is in file N/2, the damaged run exits 1 and names that path under both roots, the rule was fixed before the run, and the scripts were committed (5fc1a20) before the run whose rev is in the log. T-29-12: only N = 1000, 30000 and 300000; `timeout 900` and `--init`.

## Self-Check: PASSED

- FOUND: scripts/gc-memory/measure.sh (GCMEM_SCRUB_ONLY)
- FOUND: scripts/gc-memory/run.sh (GCMEM_SCRUB_ONLY, --init)
- FOUND: .planning/phases/29-scrub-damage-report/runs/gc-memory-scrub.log (N=300000)
- FOUND: 5fc1a20 (ancestor of HEAD)
- FOUND: db45ee4 (ancestor of HEAD)
