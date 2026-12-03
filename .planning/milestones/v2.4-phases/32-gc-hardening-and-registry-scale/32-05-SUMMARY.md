---
phase: 32-gc-hardening-and-registry-scale
plan: 05
subsystem: metadata
tags: [gc, registry, bench, docs, limits, rust]

requires:
  - phase: 32-gc-hardening-and-registry-scale
    provides: "visited set in the strict mark, temp-space estimate (plan 32-04)"
provides:
  - "crates/metadata/tests/ref_scale_bench.rs: #[ignore] bench, parameters FILES, REFS, BENCH_DIR, markdown tables on stdout"
  - "docs/research/ref-scale.md: method, machine, before and after mark numbers, registry size, commit time, known costs"
  - "measured soft limit of 10,000 refs in docs/user/limits.md and docs/design/limits.md"
affects: [33 ref commands]

actuals:
  tokens: 4700
  tasks: 2
  commits: 2

plan_head_before: a40c4b7bf15ad33e5bd8a6613610648fac7c1f22
plan_head_after: 0906beee5f0c318a4b0a26c167d9fb554d1f9720

tech-stack:
  added: []
  patterns:
    - "A hand-run #[ignore] bench with env-var parameters; its stdout table is copied into a research page"

key-files:
  created:
    - crates/metadata/tests/ref_scale_bench.rs
    - docs/research/ref-scale.md
  modified:
    - docs/user/limits.md
    - docs/design/limits.md

key-decisions:
  - "The soft limit of 10,000 refs stands: measured, no fix needed. The quadratic GcRoots::push_commit is recorded, not fixed"

status: complete
---

# Phase 32 Plan 05: Many-refs bench and the measured soft limit Summary

One ignored bench builds a 1,000,000-file store and N tags on N distinct commits that share it, and was run once by hand in release mode after the visited set. With 10,000 refs the registry is 768,900 bytes, a commit takes 95-104 ms, and the GC mark takes 11.24 s (3.95 s for 1 root). Before the fix the mark cost about 4 s per distinct root.

## Measured table (log of the run, release, macOS 26.2, x86_64 Intel Xeon W-3245, local disk, 1,194 s in total)

| refs | checkpoint B | B per ref | put_ref ms | commit ms (min-max) | gc_roots ms | meta roots | mark s | marked objects | mark s per extra root |
|---|---|---|---|---|---|---|---|---|---|
| 1 | 80 | 80.0 | 20.6 | 85-85 | 0.0 | 1 | 3.95 | 30296 |  |
| 100 | 7498 | 75.0 | 21.4 | 85-107 | 0.6 | 100 | 4.03 | 31401 | 0.00087 |
| 10000 | 768900 | 76.9 | 21.4 | 95-104 | 503.3 | 10000 | 11.24 | 140317 | 0.00073 |

`push_commit` of 10,000 / 16,384 distinct pairs: 445 ms / 1,193 ms (quadratic; recorded, not fixed). Store: 1,000,000 files, 30,290 objects, `bulk_store` 2.45 s.

## What was built

- **Bench (`ref_scale_bench.rs`):** one `#[test] #[ignore]`. For each ref: one file edit, `commit_head` (timed alone), `put_ref` of a tag at that commit (free path). At each size in `REFS`: checkpoint bytes, mean `put_ref`, `gc_roots`, the mark (`live_objects_exact`, then `gc_abort`, nothing deleted), then 3 untagged commits for the commit time. After the loop: `GcRoots::push_commit` of 10,000 and 16,384 synthetic pairs. The store folder is never printed.
- **`docs/research/ref-scale.md` (new):** question, short answer, method, before numbers (research table, 100 and 10,000 labelled extrapolated, not run), after table copied from the log, registry size and commit time, known costs not fixed, platform.
- **`docs/user/limits.md`:** the "no test measures it" bullet replaced by the measured numbers, the hard caps, the platform and a link.
- **`docs/design/limits.md`:** summary row and "Limit to note" bullet carry the measured numbers; the "shared subtrees are not skipped" bullet is replaced (visited set, cap, measured mark times); new bullets for the per-part registry copy and the floor, the raw-hash refusal (`GcRunning`, `TargetUnresolved`), and the quadratic `push_commit`.

## Tests

- `cargo test -p metadata --test ref_scale_bench`: 0 passed, 0 failed, 1 ignored.
- Smoke (debug) `FILES=3000 REFS=1,3`: both tables printed. Release pre-flight `FILES=100000 REFS=1,100,1000` (output not used in docs): mark 1.06 s at 1,000 roots, 0.68 ms per extra root, before the long run was started.
- `cargo test --workspace` (host) before the Task 1 commit: 1973 passed, 0 failed, 16 ignored.
- `cargo clippy -p metadata --all-targets`: no warning.
- `scripts/docker-linux-test/run.sh test`: exit 0, 2082 passed, 0 failed, 16 ignored.
- Doc gates: no "no test measures it", no "shared subtrees are not skipped", link `ref-scale.md` in both limits pages, 0 local or home paths, no licensing text; the three rows of the research table equal the log rows.

## Commits

- 5ec63e7 test(32-05): ignored bench of registry and GC mark cost with many refs (GC-03, REG-06)
- 0906bee docs(32-05): measured cost of many refs, soft limit of 10,000 refs, GC limits after GC-02 and GC-03

## Deviations from Plan

**1. Commit-time column.** The bench times `commit_head` alone (the plan's edit and commit were first timed together); a reviewer advised this so the column matches its label and the research rows.

**2. Pre-flight run.** A short release run at 1,000 roots was made before the long run to check the mark scales (not in the plan). Its numbers are not in the docs.

**3. Task 1 commit gate.** The workspace test ran on the first version of the bench file; the later change (timing `commit_head` alone) was checked by clippy and the smoke run, not by a second full workspace run. The Docker gate ran on the final tree.

**4. Machine line.** The research page names the CPU model (Intel Xeon W-3245) and macOS version, as the plan asks; no host name or folder path.

## Known Stubs

None.

## Threat Flags

None. T-32-15: the bench never prints its folder; path gate on the three docs passes. T-32-16: `#[ignore]`, 10 GB precondition (about 500 GiB free), store is a `TempDir` removed at the end.

## GC-03 and REG-06 status

Both are met: the mark at 1, 100 and 10,000 refs that share a 1M-file state is measured with the fix (3.95 s, 4.03 s, 11.24 s); the 10,000-ref registry is measured (768,900 B, commit 95-104 ms) and the soft limit is in `docs/user/limits.md`.

## Self-Check: PASSED

Files found: `crates/metadata/tests/ref_scale_bench.rs`, `docs/research/ref-scale.md`, the two limits pages, this summary, `target/ref-scale-bench.log` (not committed). Commits 5ec63e7 and 0906bee are ancestors of HEAD.
