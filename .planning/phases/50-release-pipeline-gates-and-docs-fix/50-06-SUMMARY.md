---
phase: 50-release-pipeline-gates-and-docs-fix
plan: 06
subsystem: release / allocator
tags: [musl, allocator, mimalloc, jemalloc, spike, release]
status: complete
outcome: "keep the system allocator for musl; mimalloc (default and v2) and jemalloc fail the memory rule"
stopped_at: "Task 1: the spike verdict is fail for mimalloc 3.x (default), mimalloc v2 and jemalloc; option 4 chosen by the orchestrator; nothing pushed, no PR, local branches and worktree removed"
requires: [50-02]
provides: []
affects: [REL-01, REL-03, "#180"]
tech-stack:
  added: []
  patterns: ["allocator name by DI: main -> AppBuilder::global_allocator -> App -> MountOptions -> alloc_tune::allocator_line (local commits only)"]
key-files:
  created: []
  modified:
    - crates/slicefs-cli/Cargo.toml (local branch only)
    - Cargo.lock (local branch only)
    - crates/slicefs-cli/src/main.rs (local branch only)
    - crates/slicefs-cli/src/lib.rs (local branch only)
    - crates/slicefs-cli/src/cmd/mount.rs (local branch only)
    - crates/slicefs/src/app.rs (local branch only)
    - crates/slicefs/src/alloc_tune.rs (local branch only)
    - crates/slicefs/src/mount.rs (local branch only)
    - crates/slicefs-cli/tests/alloc_tune_tests.rs (local branch only)
decisions:
  - "mimalloc (default features) fails the spike bar on musl x86_64: peak RSS 2-4.6x glibc; not pushed"
  - "jemalloc (tikv-jemallocator 0.8.0) also fails: 3 throughput rows and 3 VmHWM rows; not pushed"
  - "A bigwrite exit 1 from the #98 memory cap (bw-rss-bounded-256) is an allocator result, not a broken run (verdict.py counts it as a rule failure)"
  - "mimalloc with the feature v2 also fails: VmHWM 1.62x to 3.80x glibc in all 11 rows, 7 throughput rows below 0.80"
  - "Final decision (orchestrator, option 4): keep the system allocator for musl; #180 stays with the 50-02 state"
  - "slicefs-store is not shipped and gets no mimalloc"
metrics:
  started: 2026-12-11T04:12Z
  completed: 2026-12-11T05:22Z
  duration: about 70 min
actuals:
  tokens: 3440
  tasks: 1
  commits: 3
plan_head_before: 44610e240da7b8c3cc4b8b4ccc4a830c85bcd663
plan_head_after: ef4be405 (local only; branch deleted, see Final decision)
---

# Phase 50 Plan 06: mimalloc for the musl binary - Summary

## Final decision

**Keep the system allocator for musl. mimalloc (default 3.x and v2) and jemalloc fail the memory rule.** The orchestrator chose option 1 (mimalloc `v2`, the crates the owner approved) after the first checkpoint; its spike failed too, so the orchestrator rule chose option 4. Nothing was pushed and no PR exists. The local branches `feature/50-06-musl-allocator` (09e19239 test, cac03c1c feat, ef4be405 v2) and `spike/50-06-jemalloc` (1cea8a75) and the worktree `../slicefs-50-06` were removed on the orchestrator's order; the commits stay in the reflog of the main repository for a time. The scratch logs stay.

**The spike gate stopped the plan. mimalloc brings the musl read, random check and metadata rows to about glibc speed (the write rows do not gain), but its peak RSS is 1.8 to 4.6 times glibc in all 11 VmHWM rows, and one bigwrite run went over the #98 cap of 256 MiB. The jemalloc fallback also fails the bar. Nothing was pushed, no PR exists, Tasks 2 and 3 did not run.**

Worktree: `../slicefs-50-06` (absolute: the slicefs-50-06 sibling of the main checkout). Branches, local only, never pushed:
- `feature/50-06-musl-allocator`: 09e19239 (test, red), cac03c1c (feat). Clean tree.
- `spike/50-06-jemalloc`: 1cea8a75 (jemalloc in place of mimalloc, measurement only).

Spike folder (`$SPIKE`): `/private/tmp/claude-501/s/369519666953/scratchpad/50-06-scratch/spike` (logs `r{1,2,3}-{mimalloc,gnu,musl}.log`, `alt/r{1,2,3}-{jemalloc,gnu}.log`, `run-spike.sh`, `verdict.py`, `verdict.md`, `alt/verdict.md`).

## Audit (Task 1 step 1, 2026-12-11)

| Package | gsd-tools verdict | Newest version | Created | Downloads (total / recent) | Owners | Repo |
|---|---|---|---|---|---|---|
| mimalloc | OK | 0.1.52 | 2019-06-24 | 90,550,611 / 36,292,392 (2.82 M/wk) | octavonce, daanx | github.com/purpleprotocol/mimalloc_rust |
| libmimalloc-sys | OK | 0.1.49 | 2019-06-24 | 90,460,499 / 36,172,802 (2.81 M/wk) | octavonce, daanx | same repo |
| tikv-jemallocator (fallback) | OK | 0.8.0 | 2020-07-21 | 126,552,012 / 31,556,766 (2.45 M/wk) | BusyJay | github.com/tikv/jemallocator |
| tikv-jemalloc-sys (fallback) | OK | 0.8.0+5.4.0-1-g27ab18c | 2020-07-21 | 134,625,476 / 33,999,399 (2.64 M/wk) | BusyJay | same repo |

No postinstall. Owners of mimalloc unchanged from planning.

## Musl clippy baseline (Task 1 step 2, control = origin/develop 44610e24)

Both commands exit 0 (`-D warnings` does not apply to dependencies). Warnings, the same in the baseline and on the branch (identical location list):
- `vendor/fuser/src/ll/fuse_abi.rs:635, 644, 689, 815, 825` (struct never constructed)
- `Cargo.toml:29, 31, 38, 40, 42` (unused workspace dependency)

No warning in a changed file.

## Red (Task 1 step 3, commit 09e19239)

```
error[E0425]: cannot find function `allocator_line` in module `alloc_tune`
  --> crates/slicefs-cli/tests/alloc_tune_tests.rs:41:28
error[E0599]: no method named `global_allocator` found for struct `App` in the current scope
  --> crates/slicefs-cli/tests/alloc_tune_tests.rs:63:20
error[E0599]: no method named `global_allocator` found for struct `AppBuilder` in the current scope
  --> crates/slicefs-cli/tests/alloc_tune_tests.rs:64:73
error: could not compile `slicefs-cli` (test "alloc_tune_tests") due to 6 previous errors
```

## Green (Task 1 step 5, commit cac03c1c)

- Mac: `cargo test -p slicefs-cli --test alloc_tune_tests`: `test result: ok. 5 passed`.
- Docker musl: `cargo test --locked -p slicefs-cli --test alloc_tune_tests --target x86_64-unknown-linux-musl`: `test result: ok. 4 passed` (exit 0).
- Docker musl: `--test dirty_budget_tests --test memory_bound_tests --test replay_memory_tests --no-run`: exit 0, three executables. Each has one global allocator: the libraries set none.
- `Cargo.lock`: only added lines (`libmimalloc-sys` 0.1.49, `mimalloc` 0.1.52, one `"mimalloc",` in `slicefs-cli`); removed version lines: 0.
- Acceptance greps of Task 1: all at their expected values (unsafe word count: alloc_tune.rs 4, the other five changed files 0).

## Binaries (Task 1 step 6)

| Arm | Source | `file` | Size (bytes) | `nm \| grep -c mi_malloc_aligned` |
|---|---|---|---|---|
| mimalloc | cac03c1c, x86_64 musl | ELF 64-bit LSB pie, static-pie linked | 27,190,608 | 1 |
| musl (control) | origin/develop 44610e24 (git archive), x86_64 musl | ELF 64-bit LSB pie, static-pie linked | 27,032,496 | 0 |
| gnu | cac03c1c, x86_64 glibc | ELF 64-bit LSB pie, dynamically linked | 28,535,640 | 0 |
| jemalloc (fallback) | 1cea8a75, x86_64 musl | ELF 64-bit LSB pie, static-pie linked | 27,560,152 | 0 (589 `_rjem_` symbols) |

`MIMALLOC_SHOW_STATS=1 slicefs --version` (in `slicefs-fusetest`) prints `slicefs 0.1.0` and then the mimalloc statistics block (excerpt):

```
 arenas          peak       total     current
  reserved  :     1.0 GiB     1.0 GiB     1.0 GiB
  committed :     5.3 MiB     5.3 MiB     5.3 MiB
  heaps     :     1           1           1
 process   : user: 0.022 s, system: 0.028 s, faults: 30, peak rss: 9.9 MiB, peak commit: 5.3 MiB
```

So mimalloc serves the Rust heap of the musl binary.

## Spike (Task 1 step 7): mimalloc against glibc, musl control

Host: local Docker (OrbStack) on the dev Mac, image `slicefs-fusetest`, one new container per run, the run.sh options, 45 s wait. `POOL_BENCH_QUICK=1 pool-bench.sh` and `bigwrite.sh 256`. 3 rounds; order r1 mimalloc, gnu, musl; r2 gnu, musl, mimalloc; r3 musl, mimalloc, gnu. Time window 04:22:16 to 04:52:45 UTC, 2026-12-11. Numbers are indicative (one host, short phases; the bigwrite rows come from whole seconds).

| Phase | mimalloc (r1, r2, r3) | glibc (r1, r2, r3) | musl (r1, r2, r3) | mimalloc median | glibc median | musl median | mimalloc/glibc | Rule | musl/glibc (info) |
|---|---|---|---|---|---|---|---|---|---|
| pool n=1 write MiB/s | 31.7, 13.2, 13.7 | 11.1, 22.7, 11.8 | 14, 14.5, 13.8 | 13.7 | 11.8 | 14.0 | 1.16 | >= 0.80 ok | 1.19 |
| pool n=1 read MiB/s | 615.4, 347.8, 359.6 | 290.9, 395.1, 507.9 | 351.6, 196.3, 240.6 | 359.6 | 395.1 | 240.6 | 0.91 | >= 0.80 ok | 0.61 |
| pool n=1 random write MiB/s | 136.8, 28.7, 20.2 | 26.9, 43.1, 17.6 | 26.1, 45.2, 25.2 | 28.7 | 26.9 | 26.1 | 1.07 | >= 0.80 ok | 0.97 |
| pool n=1 random check MiB/s | 313.7, 195.1, 222.2 | 240.6, 293.6, 164.1 | 177.8, 150.2, 181.8 | 222.2 | 240.6 | 177.8 | 0.92 | >= 0.80 ok | 0.74 |
| pool n=1 metadata files/s | 3021.1, 2118.6, 3205.1 | 4032.3, 3184.7, 3194.9 | 2785.5, 1890.4, 2132.2 | 3021.1 | 3194.9 | 2132.2 | 0.95 | >= 0.80 ok | 0.67 |
| pool n=2 write MiB/s | 55.1, 13.4, 13.2 | 28.1, 38.5, 15.8 | 21.1, 26.6, 15.2 | 13.4 | 28.1 | 21.1 | 0.48 | >= 0.80 FAIL | 0.75 |
| pool n=2 read MiB/s | 603.8, 695.7, 780.5 | 1032.3, 680.9, 524.6 | 191.6, 145.5, 124.5 | 695.7 | 680.9 | 145.5 | 1.02 | >= 0.80 ok | 0.21 |
| pool n=2 random write MiB/s | 81.4, 25.8, 24.9 | 52.5, 40.6, 32.1 | 54.7, 61.4, 14.6 | 25.8 | 40.6 | 54.7 | 0.64 | >= 0.80 FAIL | 1.35 |
| pool n=2 random check MiB/s | 320, 290.9, 310.7 | 385.5, 293.6, 220.7 | 131.1, 92.2, 115.9 | 310.7 | 293.6 | 115.9 | 1.06 | >= 0.80 ok | 0.39 |
| pool n=2 metadata files/s | 3558.7, 3623.2, 3759.4 | 5102, 3012, 4484.3 | 2506.3, 1773, 2092.1 | 3623.2 | 4484.3 | 2092.1 | 0.81 | >= 0.80 ok | 0.47 |
| bigwrite cp 256 MiB, MiB/s (whole seconds) | 51.2, 12.8, 21.3 | 32, 21.3, 15.1 | 28.4, 25.6, 18.3 | 21.3 | 21.3 | 25.6 | 1.00 | >= 0.80 ok | 1.20 |
| bigwrite random write 512 MiB, MiB/s (whole seconds) | 7.8, 5.4, 5.9 | 8.5, 7.5, 6.4 | 7, 5.7, 4.9 | 5.9 | 7.5 | 5.7 | 0.78 | >= 0.80 FAIL | 0.76 |
| bigwrite cmp 256 MiB, MiB/s (whole seconds) | 51.2, 51.2, 85.3 | 64, 64, 85.3 | 51.2, 32, 42.7 | 51.2 | 64.0 | 42.7 | 0.80 | >= 0.80 ok | 0.67 |
| pool n=1 VmHWM A MiB | 110, 110, 115 | 45, 47, 47 | 45, 45, 45 | 110.0 | 47.0 | 45.0 | 2.34 | <= 1.50 FAIL | 0.96 |
| pool n=1 VmHWM B MiB | 90, 84, 121 | 44, 43, 44 | 42, 41, 42 | 90.0 | 44.0 | 42.0 | 2.05 | <= 1.50 FAIL | 0.95 |
| pool n=1 VmHWM M MiB | 50, 50, 49 | 14, 14, 14 | 12, 12, 12 | 50.0 | 14.0 | 12.0 | 3.57 | <= 1.50 FAIL | 0.86 |
| pool n=1 VmHWM V MiB | 38, 45, 36 | 9, 10, 9 | 7, 7, 7 | 38.0 | 9.0 | 7.0 | 4.22 | <= 1.50 FAIL | 0.78 |
| pool n=2 VmHWM A MiB | 129, 128, 154 | 48, 51, 51 | 48, 49, 49 | 129.0 | 51.0 | 49.0 | 2.53 | <= 1.50 FAIL | 0.96 |
| pool n=2 VmHWM B MiB | 112, 118, 112 | 49, 49, 46 | 47, 47, 42 | 112.0 | 49.0 | 47.0 | 2.29 | <= 1.50 FAIL | 0.96 |
| pool n=2 VmHWM M MiB | 51, 54, 56 | 15, 14, 14 | 12, 12, 12 | 54.0 | 14.0 | 12.0 | 3.86 | <= 1.50 FAIL | 0.86 |
| pool n=2 VmHWM V MiB | 46, 48, 46 | 10, 10, 10 | 7, 7, 7 | 46.0 | 10.0 | 7.0 | 4.60 | <= 1.50 FAIL | 0.70 |
| bigwrite VmHWM after cp MiB | 247, 239, 243 | 77, 78, 78 | 74, 74, 74 | 243.0 | 78.0 | 74.0 | 3.12 | <= 1.50 FAIL | 0.95 |
| bigwrite VmHWM after random write MiB | 247, 249, 261 | 139, 137, 137 | 125, 123, 133 | 249.0 | 137.0 | 125.0 | 1.82 | <= 1.50 FAIL | 0.91 |
| bigwrite VmHWM after cmp MiB | 247, 249, 261 | 141, 137, 137 | 125, 123, 133 | 249.0 | 137.0 | 125.0 | 1.82 | <= 1.50 FAIL | 0.91 |

```
bigwrite memory cap (#98) failed: r3-mimalloc: bw-rss-bounded-256
VERDICT fail
```

Reading:
- **Memory is the reason for the stop.** In every one of the 11 VmHWM rows, each mimalloc round is above 1.5 times each glibc round (closest: 247 against 141, 1.75x). A re-run cannot change that.
- **The #98 bound broke once:** round 3, `bw-rss-bounded-256: FAIL (VmHWM 261 MiB > cap 256 MiB)`. Rounds 1 and 2 were at 247 and 249 MiB, just under the cap. This is the bounded-memory rule (threat T-50-25).
- **Read, random check and metadata recover:** pool n=2 read 0.21 (musl) to 1.02 (mimalloc), random check 0.39 to 1.06, metadata 0.47 to 0.81. The write rows do not gain: two mimalloc medians are below plain musl in the same session (n=2 write 13.4 against 21.1; n=2 random write 25.8 against 54.7). The two pool write FAILs (0.48, 0.64) are noisy: mimalloc round 1 is 3 to 4 times its rounds 2 and 3, and glibc moves about 2 times between rounds. The bigwrite random write FAIL (0.78) comes from whole seconds.
- The musl control repeats the 50-02 pattern (read and metadata 0.21 to 0.67 of glibc; RSS 0.70 to 0.96).

## Fallback spike (Task 1 step 9): jemalloc against glibc

Local branch `spike/50-06-jemalloc` (1cea8a75): `tikv-jemallocator = "0.8.0"` in place of mimalloc, `tikv_jemallocator::Jemalloc` as the static, `GLOBAL_ALLOCATOR = Some("jemalloc")`; the libraries do not change. Default features. Build with musl-gcc: ok. Arms jemalloc and gnu (the same gnu binary), 3 rounds, order r1 jemalloc, gnu; r2 gnu, jemalloc; r3 jemalloc, gnu. Time window 04:57:58 to 05:21:37 UTC. All 6 runs: pool-bench exit 0, bigwrite exit 0.

| Phase | jemalloc (r1, r2, r3) | glibc (r1, r2, r3) | jemalloc median | glibc median | jemalloc/glibc | Rule |
|---|---|---|---|---|---|---|
| pool n=1 write MiB/s | 12.6, 12.6, 12.5 | 6, 12.9, 14 | 12.6 | 12.9 | 0.98 | >= 0.80 ok |
| pool n=1 read MiB/s | 711.1, 470.6, 666.7 | 463.8, 313.7, 640 | 666.7 | 463.8 | 1.44 | >= 0.80 ok |
| pool n=1 random write MiB/s | 23.1, 28.2, 18.7 | 20.4, 25.2, 20.4 | 23.1 | 20.4 | 1.13 | >= 0.80 ok |
| pool n=1 random check MiB/s | 181.8, 222.2, 198.8 | 258.1, 310.7, 246.2 | 198.8 | 258.1 | 0.77 | >= 0.80 FAIL |
| pool n=1 metadata files/s | 3322.3, 3215.4, 3424.7 | 3649.6, 4184.1, 3952.6 | 3322.3 | 3952.6 | 0.84 | >= 0.80 ok |
| pool n=2 write MiB/s | 13, 15, 13.5 | 11.4, 9, 14 | 13.5 | 11.4 | 1.18 | >= 0.80 ok |
| pool n=2 read MiB/s | 695.7, 820.5, 969.7 | 1032.3, 969.7, 914.3 | 820.5 | 969.7 | 0.85 | >= 0.80 ok |
| pool n=2 random write MiB/s | 20, 26, 29.6 | 26, 21.8, 22.6 | 26.0 | 22.6 | 1.15 | >= 0.80 ok |
| pool n=2 random check MiB/s | 280.7, 333.3, 340.4 | 326.5, 238.8, 351.6 | 333.3 | 326.5 | 1.02 | >= 0.80 ok |
| pool n=2 metadata files/s | 3268, 3937, 4065 | 4807.7, 5102, 4524.9 | 3937.0 | 4807.7 | 0.82 | >= 0.80 ok |
| bigwrite cp 256 MiB, MiB/s (whole seconds) | 16, 21.3, 9.8 | 21.3, 23.3, 17.1 | 16.0 | 21.3 | 0.75 | >= 0.80 FAIL |
| bigwrite random write 512 MiB, MiB/s (whole seconds) | 5.9, 5.8, 6 | 6.2, 6, 6 | 5.9 | 6.0 | 0.98 | >= 0.80 ok |
| bigwrite cmp 256 MiB, MiB/s (whole seconds) | 64, 85.3, 51.2 | 85.3, 85.3, 128 | 64.0 | 85.3 | 0.75 | >= 0.80 FAIL |
| pool n=1 VmHWM A MiB | 59, 77, 59 | 48, 47, 46 | 59.0 | 47.0 | 1.26 | <= 1.50 ok |
| pool n=1 VmHWM B MiB | 77, 67, 67 | 44, 41, 43 | 67.0 | 43.0 | 1.56 | <= 1.50 FAIL |
| pool n=1 VmHWM M MiB | 18, 18, 18 | 14, 14, 14 | 18.0 | 14.0 | 1.29 | <= 1.50 ok |
| pool n=1 VmHWM V MiB | 11, 11, 11 | 9, 10, 10 | 11.0 | 10.0 | 1.10 | <= 1.50 ok |
| pool n=2 VmHWM A MiB | 68, 88, 93 | 49, 48, 49 | 88.0 | 49.0 | 1.80 | <= 1.50 FAIL |
| pool n=2 VmHWM B MiB | 81, 81, 78 | 45, 45, 45 | 81.0 | 45.0 | 1.80 | <= 1.50 FAIL |
| pool n=2 VmHWM M MiB | 18, 18, 19 | 15, 15, 14 | 18.0 | 15.0 | 1.20 | <= 1.50 ok |
| pool n=2 VmHWM V MiB | 13, 13, 13 | 9, 10, 10 | 13.0 | 10.0 | 1.30 | <= 1.50 ok |
| bigwrite VmHWM after cp MiB | 109, 104, 116 | 78, 77, 78 | 109.0 | 78.0 | 1.40 | <= 1.50 ok |
| bigwrite VmHWM after random write MiB | 230, 202, 199 | 140, 155, 140 | 202.0 | 140.0 | 1.44 | <= 1.50 ok |
| bigwrite VmHWM after cmp MiB | 230, 202, 199 | 140, 155, 140 | 202.0 | 140.0 | 1.44 | <= 1.50 ok |

```
VERDICT fail
```

jemalloc is closer: it stays under the #98 cap (max 230 MiB), but 3 VmHWM rows are 1.56 to 1.80x and 3 throughput rows fail (0.75 to 0.77; the bigwrite rows are whole seconds).

## Spike 3: mimalloc with the feature `v2` against glibc (orchestrator choice 1)

Commit ef4be405 (local): `mimalloc = { version = "0.1.52", features = ["v2"] }` for musl only; `Cargo.lock` did not change (features are not in the lock). Binary `$SPIKE/bin/mimalloc-v2/slicefs`: static-pie, 27,167,560 bytes, `mi_malloc_aligned` 1, `MIMALLOC_SHOW_STATS` prints the v2 format (`heap stats:` with `segments`). Same driver and rules, arms mimalloc-v2, gnu, musl, logs in `$SPIKE/v2/`. Order r1 mimalloc-v2, gnu, musl; r2 gnu, musl, mimalloc-v2; r3 musl, mimalloc-v2, gnu. Time window 05:27:50 to 05:57:39 UTC, 2026-12-11. All 9 runs: pool-bench exit 0, bigwrite exit 0 (the #98 cap held: highest 239 MiB).

| Phase | mimalloc-v2 (r1, r2, r3) | glibc (r1, r2, r3) | musl (r1, r2, r3) | mimalloc-v2 median | glibc median | musl median | mimalloc-v2/glibc | Rule | musl/glibc (info) |
|---|---|---|---|---|---|---|---|---|---|
| pool n=1 write MiB/s | 12.6, 19.4, 13.1 | 11.7, 17.8, 14 | 11.3, 21.2, 8.6 | 13.1 | 14.0 | 11.3 | 0.94 | >= 0.80 ok | 0.81 |
| pool n=1 read MiB/s | 500, 463.8, 450.7 | 592.6, 571.4, 761.9 | 344.1, 363.6, 336.8 | 463.8 | 592.6 | 344.1 | 0.78 | >= 0.80 FAIL | 0.58 |
| pool n=1 random write MiB/s | 17.8, 45.1, 17.2 | 17.6, 29.9, 24.2 | 24.9, 40.6, 8.6 | 17.8 | 24.2 | 24.9 | 0.74 | >= 0.80 FAIL | 1.03 |
| pool n=1 random check MiB/s | 271.2, 288.3, 283.2 | 304.8, 347.8, 238.8 | 182.9, 235.3, 156.9 | 283.2 | 304.8 | 182.9 | 0.93 | >= 0.80 ok | 0.60 |
| pool n=1 metadata files/s | 3322.3, 3597.1, 1945.5 | 4386, 4807.7, 4329 | 2770.1, 3030.3, 2695.4 | 3322.3 | 4386.0 | 2770.1 | 0.76 | >= 0.80 FAIL | 0.63 |
| pool n=2 write MiB/s | 9.9, 20.6, 13.1 | 16.9, 26.3, 19.3 | 10.6, 8.9, 36.5 | 13.1 | 19.3 | 10.6 | 0.68 | >= 0.80 FAIL | 0.55 |
| pool n=2 read MiB/s | 363.6, 653.1, 1000 | 941.2, 1000, 1000 | 163.3, 220.7, 141.6 | 653.1 | 1000.0 | 163.3 | 0.65 | >= 0.80 FAIL | 0.16 |
| pool n=2 random write MiB/s | 20.9, 24.7, 28.6 | 27.7, 44.4, 20.9 | 23.9, 20.5, 25.7 | 24.7 | 27.7 | 23.9 | 0.89 | >= 0.80 ok | 0.86 |
| pool n=2 random check MiB/s | 344.1, 336.8, 329.9 | 359.6, 200, 275.9 | 137.3, 160, 91.4 | 336.8 | 275.9 | 137.3 | 1.22 | >= 0.80 ok | 0.50 |
| pool n=2 metadata files/s | 4016.1, 4347.8, 4184.1 | 5681.8, 5714.3, 4878 | 2907, 3194.9, 1996 | 4184.1 | 5681.8 | 2907.0 | 0.74 | >= 0.80 FAIL | 0.51 |
| bigwrite cp 256 MiB, MiB/s (whole seconds) | 23.3, 28.4, 19.7 | 21.3, 32, 21.3 | 25.6, 25.6, 21.3 | 23.3 | 21.3 | 25.6 | 1.09 | >= 0.80 ok | 1.20 |
| bigwrite random write 512 MiB, MiB/s (whole seconds) | 6.7, 8.4, 7.5 | 5.9, 11.4, 6.7 | 7.9, 6.2, 6 | 7.5 | 6.7 | 6.2 | 1.12 | >= 0.80 ok | 0.93 |
| bigwrite cmp 256 MiB, MiB/s (whole seconds) | 85.3, 51.2, 64 | 85.3, 128, 85.3 | 64, 64, 51.2 | 64.0 | 85.3 | 64.0 | 0.75 | >= 0.80 FAIL | 0.75 |
| pool n=1 VmHWM A MiB | 78, 75, 81 | 48, 47, 48 | 45, 45, 44 | 78.0 | 48.0 | 45.0 | 1.62 | <= 1.50 FAIL | 0.94 |
| pool n=1 VmHWM B MiB | 84, 86, 91 | 44, 44, 43 | 42, 42, 41 | 86.0 | 44.0 | 42.0 | 1.95 | <= 1.50 FAIL | 0.95 |
| pool n=1 VmHWM M MiB | 33, 33, 33 | 14, 14, 14 | 12, 12, 12 | 33.0 | 14.0 | 12.0 | 2.36 | <= 1.50 FAIL | 0.86 |
| pool n=1 VmHWM V MiB | 32, 30, 32 | 9, 9, 9 | 7, 7, 7 | 32.0 | 9.0 | 7.0 | 3.56 | <= 1.50 FAIL | 0.78 |
| pool n=2 VmHWM A MiB | 112, 145, 146 | 49, 50, 50 | 48, 49, 48 | 145.0 | 50.0 | 48.0 | 2.90 | <= 1.50 FAIL | 0.96 |
| pool n=2 VmHWM B MiB | 143, 136, 151 | 45, 50, 44 | 43, 43, 51 | 143.0 | 45.0 | 43.0 | 3.18 | <= 1.50 FAIL | 0.96 |
| pool n=2 VmHWM M MiB | 37, 39, 39 | 15, 15, 15 | 12, 12, 12 | 39.0 | 15.0 | 12.0 | 2.60 | <= 1.50 FAIL | 0.80 |
| pool n=2 VmHWM V MiB | 38, 38, 38 | 10, 10, 10 | 7, 7, 7 | 38.0 | 10.0 | 7.0 | 3.80 | <= 1.50 FAIL | 0.70 |
| bigwrite VmHWM after cp MiB | 209, 212, 207 | 77, 78, 78 | 74, 74, 74 | 209.0 | 78.0 | 74.0 | 2.68 | <= 1.50 FAIL | 0.95 |
| bigwrite VmHWM after random write MiB | 227, 239, 222 | 139, 137, 138 | 123, 127, 126 | 227.0 | 138.0 | 126.0 | 1.64 | <= 1.50 FAIL | 0.91 |
| bigwrite VmHWM after cmp MiB | 227, 239, 222 | 139, 138, 138 | 123, 127, 126 | 227.0 | 138.0 | 126.0 | 1.64 | <= 1.50 FAIL | 0.91 |

VERDICT fail

v2 lowers the peak RSS against 3.x (bigwrite after cp 243 to 209 MiB, pool n=1 M 50 to 33 MiB), but every one of the 11 VmHWM rows is still 1.62 to 3.80 times glibc, and 7 throughput rows are below 0.80 in this session.

## Choices that were given to the orchestrator (named only, not measured)

1. mimalloc with the feature `v2`.
2. mimalloc with `override` (C allocations too).
3. jemalloc.
4. Keep the system allocator for musl (the 50-02 state).

## slicefs-store decision

`slicefs-store` (`crates/storage-cli`) is not shipped (`scripts/release/build.sh` builds only `-p slicefs-cli --bin slicefs`). It gets no mimalloc and keeps the system allocator.

## Benefit of the binary-only place (design, verified on the local branch)

The libraries set no global allocator. The three test binaries of `slicefs-cli` with their own `#[global_allocator]` compile for musl (`--no-run`, exit 0), and a program that embeds SliceFS keeps its own allocator and gives its name to `AppBuilder::global_allocator`. This code was on `feature/50-06-musl-allocator` (cac03c1c); the branch is deleted (Final decision). A later plan that picks an allocator can take the design from this SUMMARY; the pre-push gates of rule 6 never ran on it.

## Not done (stop branch)

Tasks 2 and 3 did not run: no script or workflow edit (the two uncommitted edits of `smoke-linux.sh` and `release-linux.yml` were reverted with `git checkout -- <file>`), no push, no PR, no PR run, no crash run (crash run: not dispatched). No `cargo tree` per target lines and no local smokes. The pre-push gates of rule 6 did not run (`scripts/safety/clippy.sh`, `storage-inventory.sh --self-test` and `--gate`, `check-daemon.sh`, `selftest.sh`, `check-workflow.py`); a later agent that pushes this branch must run them. The musl clippy of rule 6 did run (same warnings as the baseline).

## Deviations from Plan

1. **[Process] Worktree at `../slicefs-50-06`**, not `.claude/worktrees/slicefs-50-06` (the exec rules and the user name this path). The Mac cargo builds had no sccache; no effect on results.
2. **[Process] Docker target volume `slicefs-50-02-target`**, not `slicefs-target-50-par` (the user allowed its reuse; the warm cache made the musl builds take under 1 min).
3. **[Process] The control musl binary was built from `git archive origin/develop`** in a scratch folder, not from the worktree, so that edits during the build could not leak into it. The musl clippy baseline ran in its own container (the first try failed: the `rust:1.100.0-bookworm` image has no clippy; `rustup component add clippy` added it).
4. **[Process] Base moved** from 972f7038 (plan) to 44610e24 (origin/develop at start). The facts of the plan were checked again with grep: `cmd/mount.rs` lines 23 and 65 and `mount.rs` line 1258 match; the Allocator `match` is at `mount.rs:1277-1280`; the literals with `..MountOptions::default()` need no change.
5. **[Rule 1 - harness] `verdict.py` counts a bigwrite exit 1 from the #98 memory cap as a rule failure, not as "broken".** The script as first written printed `VERDICT broken: bigwrite-exit not 0 in .../r3-mimalloc.log`. The only failed step in that log is `bw-rss-bounded-256: FAIL (VmHWM 261 MiB > cap 256 MiB)`: an allocator result, not a driver, image or binary fault. The plan says "exit 2 is never step 9"; it was reclassified because a re-run cannot change the result (every mimalloc VmHWM round is above 1.5x every glibc round). Any other failed bigwrite step still gives `broken`. With the fix: `VERDICT fail`, exit 1. The fixed script also gives exit 1 on the 50-02 logs (the same table as 50-02).
7. **[Process] The v2 arm is named `mimalloc-v2`** (folder `$SPIKE/bin/mimalloc-v2`, logs `$SPIKE/v2/`), so the default mimalloc binary and logs stay for comparison.
6. **[Process] GSD executor steps that conflict with the owner rules were skipped**: no agent-branch guard, no `gsd_run` commit, no STATE.md / ROADMAP.md / REQUIREMENTS.md update; this SUMMARY is in the main checkout and not committed.

## Self-Check: PASSED

- v2 spike: `$SPIKE/v2/r{1,2,3}-{mimalloc-v2,gnu,musl}.log` and `$SPIKE/v2/verdict.md` exist; `verdict.py $SPIKE/v2 mimalloc-v2 musl` exit 1.

- Commits 09e19239, cac03c1c on `feature/50-06-musl-allocator` and 1cea8a75 on `spike/50-06-jemalloc`: present in the worktree.
- `git ls-remote --heads origin 'feature/50-06*' 'spike/50-06*'`: empty (nothing pushed).
- Spike logs, `verdict.md` and `alt/verdict.md` exist in `$SPIKE`.
