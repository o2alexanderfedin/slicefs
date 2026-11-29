---
phase: 29-scrub-damage-report
plan: 03
subsystem: scripts/gc-memory, scrub memory measurement
status: complete
orchestrator_decision: "memory FAIL of the whole-process rule accepted as the open #207 item 3 (.idx decode at the store open); no change under crates/; Task 2 done"
tags: [scrub, memory, "#210", gc-memory]
requires: [29-02]
provides:
  - "GCMEM_SCRUB_ONLY=1 in scripts/gc-memory (clean and damaged scrub, scrub table, rev line)"
  - "run.sh: --init, GCMEM_SCRUB_ONLY and GCMEM_REV passed to the container"
  - "runs/gc-memory-scrub.log: the measured run at 30,000 and 300,000 files"
  - "docs/user/scrub.md: the user doc of scrub"
  - "docs/research/gc-memory.md: the Scrub (#210) section"
  - "runs/gate-29-03.log: the phase gate"
affects: [docs/research/gc-memory.md, docs/user/scrub.md]
tech-stack:
  added: []
  patterns:
    - "meas WANT_RC: a step whose expected exit status is not 0"
key-files:
  created:
    - .planning/phases/29-scrub-damage-report/runs/gc-memory-scrub.log
    - .planning/phases/29-scrub-damage-report/runs/gate-29-03.log
    - docs/user/scrub.md
  modified:
    - scripts/gc-memory/measure.sh
    - scripts/gc-memory/run.sh
    - docs/research/gc-memory.md
decisions:
  - "Stopped after Task 1 step 6 (FAIL); the orchestrator then decided: no change under crates/, go on with Task 2"
  - "The FAIL of the whole-process rule stays visible in the research doc and the gate log; the conclusion is that scrub state does not grow (SCRB-01 for scrub), and the whole-process peak grows with the objects of one pack (#207 sketch item 3)"
  - "The damaged scrub also runs in the old mode (after the rehash); checked on the host at 20 files: one match, exit 1, both paths"
requirements: [SCRB-01, SCRB-04]
metrics:
  duration: "about 45 min"
  completed: 2026-11-29
estimate:
  tokens: 90000
  tasks: 2
actuals:
  tokens: 8000
  tasks: 2
  commits: 4
plan_head_before: 03f81541de2d23934911231e1a2c3f654ee6bada
plan_head_after: 548482b72a85e5b98fa59b27828e5ff744871f82
---

# Phase 29 Plan 03: Scrub memory rows, user doc and phase gate Summary

The memory script now measures a clean and a damaged `slicefs scrub` at each file count. The measured run at 30,000 and 300,000 files works as planned: the damaged scrub exits 1 and names file N/2 under `live:` and `snapshot 1:`. But the memory pass rule of the plan FAILS for both scrub columns. As step 6 says, the plan stopped there and reported. The orchestrator then decided: no change under `crates/`, go on with Task 2 (see "Orchestrator decision"). Task 2 is done: `docs/user/scrub.md`, the scrub section of `docs/research/gc-memory.md`, the help and doc check, and the phase gate (pass).

## Orchestrator decision (after the FAIL)

- Do not change `crates/`. Go on with Task 2.
- Reason (orchestrator): no site of `scrub.rs`, `scrub_objects` or a sorter is at the heap peak. The growth is the store open (the decode of one pack's `.idx`, about 120 bytes per object of that pack). `docs/research/gc-memory.md` already has this as item 3 of the #207 sketch ("Decode `.idx` files in windows", "less urgent, because the pack limit already bounds it"). The owner said no early optimization, so the windowed decode stays later work.
- Keep the numbers and the FAIL of the whole-process rule visible. They are in the research doc section "Scrub (#210)" and in `runs/gate-29-03.log` (`== memory rule`).
- Not verified by me: the claim that the whole-process number stops growing when the pack reaches the pack limit. The research doc says that this was not measured.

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
- Choices that were open at the stop: fix the open of the store (windowed `.idx` decode, a change in `crates/chunk-store`), or change the rule. Per the plan, I did not change the rule. The orchestrator chose neither: the FAIL stays recorded, and the `.idx` windows stay later work (see "Orchestrator decision").

## GC on a damaged store (Task 2 step 3, on the host)

Run first before the stop, then again for the gate log (same results; the gate log run changed `file 1` to `file 7`). Debug binary, a store with `a.txt` (`file 1`) and `b.txt` (`file 2`); the last digit of the stored content of `a.txt` changed in the `.pack`:

```
scrub     want=1 got=1   (bad objects 1, live: /a.txt)
gc        got=0          (kept 14 objects, removed 0; packs: compacted 1)
scrub     want=1 got=1   (the same object, live: /a.txt)
gc --full got=0          (kept 14, removed 0; compacted 1)
scrub     want=1 got=1   (the same object, live: /a.txt)
```

- GC keeps a bad chunk that a file still uses: the mark gives the chunk ID without a read of the chunk (`for_each_file_object`).
- The compaction copied the bad record as it is to the new pack (two matches of `file 2` in pack 3 after the GC), so the damage stays visible to scrub. No finding: GC does not hide the damage.
- From the code (not run): a bad manifest node stops the mark (`GC mark: object ..` error), so the GC deletes nothing and exits with an error. The mark walks the snapshots too, so this stays while a snapshot uses that file.
- `docs/user/scrub.md`, "What to do after damage", says this: GC does not remove damage; delete the listed files and copy them back from a backup; no command deletes a snapshot yet.

## Commits

| Task | Commit | Message |
|------|--------|---------|
| 1 | 5fc1a20 | feat(29-03): gc-memory script measures a clean and a damaged scrub |
| 1 | db45ee4 | docs(29-03): scrub memory run at 30,000 and 300,000 files (rev 5fc1a20) |
| - | 09cad96 | docs(29-03): summary: scrub memory rule FAIL at 300k, plan stopped |
| 1, 2 | 548482b | docs(29-03): scrub user doc, scrub memory section, phase gate log |

## Verification

- `bash -n` on `measure.sh` and `run.sh`, `/bin/bash -n` on `run.sh`: syntax-ok.
- `GCMEM_SCRUB_ONLY` in `measure.sh` and in `run.sh`, `--init` in `run.sh`: present.
- Smoke run at N = 1000 (rc=0): the first line `# rev=5fc1a20`; one match of the plant (the tiny content is stored as-is); `live: /d00000/f500` and `snapshot 1: /d00000/f500`; one table row with `bad objects` 1; no `want exit` and no `plant:` line.
- Measured log: `## N=30000` and `## N=300000`; `# scrub: rc=0` and `# scrub-damaged: rc=1` at each N; `live: /d00015/f15000`, `snapshot 1: /d00015/f15000`, `live: /d00150/f150000`, `snapshot 1: /d00150/f150000`; two table rows; no `want exit`, no `plant:` line; 0 host paths.
- The old mode (no switch) was not run in Docker. On the host at 20 files, the plant after `rehash --to sha256` found one match, and scrub exited 1 with both paths.
- Phase gate on the final tree (`runs/gate-29-03.log`, no `rc=[1-9]` line, no host path):
  - `cargo test --workspace` (sccache): 1877 passed, 0 failed, 15 ignored, rc=0. `retry_tests` did not fail.
  - `RUST_STABLE=stable scripts/safety/clippy.sh`: `CLIPPY os=Darwin toolchain=stable result=ok`, `UNSAFE files=35 tokens=153 result=ok`, rc=0.
  - `bash -n` on both scripts and `/bin/bash -n` on `run.sh`: rc=0.
  - shellcheck: not available.
  - Help and doc: the diff of the exit status block of `target/debug/slicefs scrub --help` and of `docs/user/scrub.md` is empty (`help-doc-same`, rc=0). The three option lines (`<STORE>`, `--json`, `-h, --help`) have the same text in the doc table.
  - GC on a damaged store: the `want=` and `got=` lines above.
  - Memory rule: the four anon numbers, FAIL, and the orchestrator decision.
- `docs/user/scrub.md`: 7 `## ` sections, 0 host paths, no text about legal terms.
- `docs/research/gc-memory.md`: 0 host paths; `300,000` 6 times; the `collect_content_keys` item now says it is fixed by phase 29.
- No file under `crates/` changed in this plan.

## Deviations from Plan

1. **Stopped at Task 1 step 6 (FAIL), then went on by the orchestrator decision.** The research doc section has the FAIL and the heap sites, and a conclusion that the plan did not foresee (scrub state does not grow; the whole-process peak is the #207 item 3).
2. **Target volume.** The launch note said to use the `slicefs-target` volume where the script allows it. Rule 7 says to keep the default volumes, so `SLICEFS_TARGET_VOL` was not set. The default `slicefs-gcmem-target` did not exist, so the smoke run made it and did a cold release build (quick in this run).
3. **Branch check.** The generic per-commit allow-list wants `agent-*` branches. Rule 1 names `exec/29-03`, so each commit asserted `HEAD == exec/29-03` (as in 29-02).
4. **Wait loops.** For the heaptrack run, the workspace tests and the clippy gate I used `until grep -q '^rc=' ...; do sleep N; done` with a timeout of at most 600 s, in place of a wait for the notification only (rule 5). No run was started twice.
5. **The doc uses the first measured run for MB/s and both runs for the anon range** (22 MiB at 30k, 37 to 55 MiB at 300k).

## Decisions (rule 15)

- The stop at the FAIL, then the orchestrator decision to go on (see above).
- The stale `collect_content_keys` item of `docs/research/gc-memory.md` now says that phase 29 fixed it, with a link to "Scrub (#210)".
- `docs/user/scrub.md` names the `--json` error line that is not escaped (it matters to scripts). It does not name the many-paths case of crafted metadata (29-02 notes), because only a crafted store can make it.
- The doc says "Mount the store" for step 1 of the repair, because no offline command deletes a file.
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
- FOUND: 548482b (ancestor of HEAD)
- FOUND: docs/user/scrub.md (Exit status:)
- FOUND: docs/research/gc-memory.md (## Scrub (#210))
- FOUND: .planning/phases/29-scrub-damage-report/runs/gate-29-03.log (== cargo test --workspace)
