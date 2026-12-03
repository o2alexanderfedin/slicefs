# Phase 37 pre-registration

## Status

DRAFT. Not frozen. The owner reads this draft before the freeze (plan 37-09). After the freeze, PREREG.freeze names the commit.

Open items for the freeze review. Plan 37-09 removes this list when it freezes the text. Each item needs an answer from the owner.

1. Host window. The baseline needs a quiet host or the owner accepts a loaded host. There is no answer yet, and the file runs/window.txt does not exist. The pilot shows the problem: 32 of 36 pilot rows were loaded. The median host load1 was 36.56 (limit HOST_LOAD1_MAX = 8.0). The median VM load1 was 48.65 (limit VM_LOAD1_MAX = 2.0). The section "Host state and void runs" has the rule for both cases.
2. Limit formula. The text of D11 says: if the A/A noise floor is larger, the limit is 2 x the A/A spread. tolerance.py does this word for word: the limit is the base tolerance when N is at most the base tolerance, and NOISE_FACTOR x N when N is larger. The variant max(base, 2 x N) is different for a spread N between 1% and 2% (median) and between 2.5% and 5% (tail): the variant gives a wider limit there. The draft keeps the wording of D11. The owner chooses.
3. Tail limit and median limit. Both limits use the same spread N. For N above 2.5% and up to 5%, the median limit (2 x N, that is 5% to 10%) is larger than the tail limit (5%). The tail then is the stricter check, which is the reverse of the usual order. For N from 2% to 2.5%, the median limit (4% to 5%) is still below the tail limit. The owner confirms or changes this.
4. Census start time. The census (tolerance.py census) takes first_start from all rows of the cell CSV files, with warm-ups and failed attempts. A run of any kind before the commit of the rule is therefore seen. The check "order" uses this value. The owner confirms that the strict form is wanted.
5. Score formulas. The formulas of the section "Score formulas" are drafts that this plan wrote from the research and from CONTEXT. CONTEXT gives the weights but no formula. The owner reads each formula, with the sub-scores N1 to N5, the D8 split share and the code impact counter.
6. Failed runs. The pilot shows that a product test can fail on a loaded host: lock_tail_tests::put_and_read_pass_a_held_keep_cap_wait (in crates/chunk-store/src/lock_tail_tests.rs) failed in 4 of 6 coverage-linux pilot runs. All 3 attempts of one warm run failed. A run with an rc other than 0 is not a final run, so the cell has 9 warm runs and the census is incomplete. The draft does not say how the baseline treats such a run (repeat later, mark the cell, ask for a quiet host, or fix the test in a separate product change). This phase makes no product code change. The owner decides.
7. Cold class of lab rows. tolerance.py compare needs WARM_RUNS warm and COLD_RUNS cold runs in every row. The draft therefore gives W1, W3 and W4 a cold class too (a run after a cache drop), although only W2 has a cold meaning in the research. The owner confirms.
8. Item count of N1. The draft takes the object count of the W1 store as the item count of the operation "verify a store". The research does not name this number.

## Scope and order

Frozen: this document, and scripts/baseline/tolerance.py at the blob that PREREG.freeze names.

Data, not rule: BASELINE.md, the files under runs/, and the Candidate 0 numbers of Phase 38 and Phase 40. Data never changes a rule.

Order: PREREG.md is committed before any file under labs/storage-lab/. The command `bash scripts/baseline/check-phase37.sh order` proves it. The command runs again in the first plan of Phase 38 and in Phase 40.

The baseline can run before the freeze (BASE-03). The noise rule is a procedure over the A/A floor, so no number of the baseline enters the rule.

## Owner decisions already taken

These decisions are quoted word for word. This document does not decide them again.

> D1/D2: the write log stays a local journal on each host. On S3, fsync is durable on the host disk; if the host disk is lost, the store rolls back to the last commit.

> D4: the S3 backend is a reference implementation on the AWS SDK for Rust (`aws-sdk-s3`), tested against an S3 emulator in Docker. It is an optional crate, not part of the default daemon build.

> D7 (delegated, "mind performance"): draft weights, frozen in Phase 37: bench numbers 35%, crash semantics 20%, NVMe 2.0 fit 20%, backend fit 15%, code impact 10%. Hard gates: no local bench loss beyond the pre-registered tolerance; NVMe N2 (no host-only assumptions in the contract) and N4 (host fallback and host check of device results).

> D12: prototypes and the bench live in an excluded workspace, `labs/storage-lab/`. The winning traits are written again in the product code, not copied from the lab.

Source: .planning/REQUIREMENTS.md

## Decisions settled here

### D3

> D3 head record: freeze a rule, not a shape. Keep today's shape (registry checkpoint inside `head`) unless the S3 bench shows one ref change costs more than one request; then the checkpoint becomes an object that `head` points to by content key.

Reversibility: one-way — the rule is frozen; the shape is decided by the measurement.

### D5

> D5: the store format changes only if the design the ADR picks needs it, in its own PR, with an `incompat` flag in FORMAT. No format change for tidiness.

Reversibility: costly — a format change touches the on-disk layout and the crash tests.

### D6

> D6: the host never trusts a device result alone. Sampled host re-verify of "verified" results and bit-exact host replay of a sample of ingest ("chunked") results. The device is never the only verifier of scrub. A wrong device result must be caught before any delete (N4).

Reversibility: one-way — it is a data-integrity contract in the trait and the scoring.

### D8

> D8: local by contract: gc-tmp, extsort, rehash-tmp, `ctl/`, the `gc.*` spool, flock locks, the punch probe. `mount.lock` becomes the writer fence and the exists-then-write race is fixed. FORMAT moves behind the trait because it is store identity. The split itself is scored.

Reversibility: costly — it sets what each prototype must cover.

### D9

> [D9] Q: 'Sync or async trait?' → Selected: 'Sync traits; the S3 backend has a private multi-thread tokio runtime inside it; local FS takes no thread hop. Phase 39 confirms'

Reversibility: reversible. The research marks it reversible and the prototypes test it before the ADR.
Phase 39 confirms D9.

### D10

> [D10] Q: 'Which S3 test server and CI lane?' → Selected: 'VersityGW 1.11.0 main, RustFS 1.0.7 second; the create-race gate test uses `aws-sdk-s3` (D4), not `object_store`; fault-mock lane on each PR; emulator lane on `main` and by hand'

Reversibility: reversible. The research marks it reversible.

The research summary named an `object_store` race test. This document follows CONTEXT, which names `aws-sdk-s3` (D4).

### D11

> No-bench-loss tolerance: median within 2% and p99 within 5% of the baseline; if the A/A noise floor is larger, the limit is 2 x the A/A spread. 10 warm runs and 5 cold runs per bench. Counts (syncs, requests by kind, bytes, GC copy bytes, peak RAM) are compared before wall time.

> Hard gates (pass/fail): conformance suite passes on all 3 backends, memory bound holds, GC safe, NVMe N2 and N4 hold, local bench within tolerance, workspace coverage at least 95%. The weighted score decides among the designs that pass. Weights from D7: bench 35%, crash semantics 20%, NVMe 2.0 fit 20%, backend fit 15%, code impact 10%. Tie-break: higher bench score, then smaller code impact.

Reversibility: one-way — frozen in PREREG.md before the first prototype measurement; a change is a dated amendment.

The second bullet has the same rating: one-way — frozen in PREREG.md.

## Criteria and weights

Weights: bench 35, crash semantics 20, NVMe 2.0 fit 20, backend fit 15, code impact 10

The hard gates come first. The weighted score decides only among the designs that pass every gate.

## Score formulas

Every score is computed from the outputs of the Phase 38 bench driver (counts, wall time, CPU time), from the conformance results, from the counters of the device mock and from INVENTORY.md. No criterion is left for later definition. Only the designs that pass every hard gate get a score.

**(a) R(v), the ratio to the best.** Let v be the value of one design. Let best be the best value among the designs that pass every gate. When lower is better, R = best / v. When higher is better, R = v / best. When v = best, R = 1. When all values are 0, R = 1. When best = 0 and v is not 0, R = 0. The value v of a row is the median over the runs of the row.

**(b) Bench (0 to 100), local backend only.** The rows are W1, W2 warm, W2 cold, W3, W4 full and W4 online. W2 warm uses the warm runs, W2 cold uses the cold runs, and the other rows use the warm runs. The score of one row is:

100 x (0.50 x M + 0.25 x R(cpu_s) + 0.25 x R(wall_s))

M is the mean of R over the count metrics: syncs_count, write_bytes, read_bytes and maxrss_bytes, and gc_copy_bytes in the two W4 rows. Bench is the mean of the 6 row scores.

**(c) Crash semantics (0 to 100).**

100 x (0.50 x C + 0.25 x R(reopen_wall_s) + 0.25 x R(reopen_read_bytes))

C is the share of the W5 rounds in which every check holds, over local, the S3 emulator and mem together. reopen_wall_s is the median wall time of the reopen after a crash, local backend, W5. reopen_read_bytes is the median number of bytes that the reopen after a crash reads, local backend, W5.

**(d) NVMe 2.0 fit (0 to 100).**

100 x (N1 + N2 + N3 + N4 + N5) / 25

- N1 is the count of the five operations (put 1,000 chunks, read 1,000 chunks, sweep 1,000,000 objects, compact 100 packs, verify a store) whose call count is at most ceil(items / (0.9 x max_batch_items)) + 2. The item count of "verify a store" is the object count of the W1 store (open item 8).
- N2 is 5 minus the number of distinct host-only kinds that the contract lint finds. The kinds are: Path, mmap, flock, a &mut file handle, and a per-object callback. N2 is at least 0. N2 is 0 when the device mock cannot implement the whole contract.
- N3 is 5 minus the number of host-policy items that the contract makes the device side implement or call back. The items are: FUSE and overlay, dirty budget, commit and head publication, write log, ref registry and roots, locks, GC pacing, and hash and chunk profile. N3 is at least 0.
- N4 is 5 x (the cases that end correct, or that catch a wrong result before any delete) / (all cases). A case is one operation of `info().ops` with one fault: refuse, fail or wrong result. When the design has no offload operation, N4 is 5 only when every offloadable operation (verify, sweep, compact, mark, ingest) has a host path, and N4 is 0 in the other case.
- N5 is round(5 x s). s is the share of the three operations scrub, compaction and sweep for which the device-internal bytes are at least 2 x the bytes that cross the host-device boundary. The counters of the device mock give both values, on the W1 store. An operation with no device path counts as not met.

**(e) Backend fit (0 to 100).**

100 x (0.40 x A + 0.20 x B + 0.20 x X + 0.20 x D)

- A is the mean over W1 to W4 of R(S3 requests of all kinds) with the injected latency of 20 ms.
- B is the mean over W1 to W4 of R(S3 wall time) with the injected latency of 80 ms.
- X is the mean over W1 to W4 of R(S3 bytes written plus S3 bytes read).
- D is the D8 split share: the number of the 9 D8 items that the design handles as D8 says, divided by 9. The 9 items are: gc-tmp, extsort, rehash-tmp, `ctl/`, the `gc.*` spool, flock locks and the punch probe (each stays local, with a written reason); `mount.lock` as a writer fence; and FORMAT behind the trait on all 3 backends.

The mem results enter through the gates and through the crash score.

**(f) Code impact (0 to 100).**

100 x (0.50 x R(L) + 0.50 x R(F))

- L is the number of lines of the trait definitions plus the local backend adapter of the prototype. Count the lines with `grep -v -e '^[[:space:]]*$' -e '^[[:space:]]*//' <files> | wc -l` over the files that the prototype lists.
- F is the number of product files with storage call sites (the prod rows of INVENTORY.md) that the migration plan of the prototype must change.

**(g) Total.** Total = 0.35 x Bench + 0.20 x Crash + 0.20 x NVMe + 0.15 x Backend + 0.10 x Code.

## Hard gates

A gate is pass or fail. The gates come before any score. A design that fails one gate is out.

- G1 conformance. Every property of the suite runs and passes on local FS, on the S3 emulator (VersityGW) and in the fault world. A property is not applicable on a backend only where its written rule (Phase 38, LAB-04) says so for that backend. Then no design runs it there. A design cannot mark a property not applicable for itself.
- G2 memory bound. The 1 GiB streamed write and the 256 MiB read hold at most 64 MiB of payload in one call and raise the peak RSS by at most 256 MiB, on all 3 backends.
- G3 GC safe. The GC pin-protocol property and the parked-writer test pass on all 3 backends. In the parked-writer test, a writer is parked between a dedup hit and the root publish, and no object is lost.
- G4 N2 holds: N2 = 5.
- G5 N4 holds: N4 = 5. By D6, the device is never the only verifier, and a wrong result is caught before any delete.
- G6 local bench within tolerance. `tolerance.py compare` of Candidate 0 (base) and the design (candidate), local backend, rows W1 to W4, prints `verdict pass`.
- G7 coverage. The product workspace line coverage is at least 95.00 (`scripts/safety/coverage-floor.txt`) at the commit where the ADR is decided and at each product merge (QUAL-03).

If no design passes, the ADR records that fact. No design is chosen without an amendment.

## Workloads

**Product benches** are the 11 cells of BASELINE.md (cell names as in scripts/baseline/run-all.sh):

- chunk-macos and chunk-linux: chunk-bench with `fastcdc:4:8:32` over the Boost 1_85_0 tar and tree.
- index1m-macos, index1m-linux, index10m-macos and index10m-linux: index-bench `run` at 1,000,000 and at 10,000,000 objects.
- tests-macos and tests-linux: `cargo test --workspace`. On Linux the run includes the vendored fuser lib tests.
- coverage-linux: coverage.sh.
- crash-linux: crash_load `run.sh crash kill`, 10 rounds, seed `3737373737373737`.
- boost-linux: the Boost mount run with the workload of runs/boost-workload.txt. The values are `skip_tree=0` (the full run: tar and tree) and `pilot_full_wall_s=242`. The tar-only pilot was not run, because the rule of that file picks the full run when the full pilot takes at most 1200 s. The Boost 1_85_0 tar has the sha256 `fda716c965911f8609aa52764c940469020e30ceeb79311ddf65f8c69d67ff71`.

**Lab workloads** (Phase 38 bench driver, Linux Docker; backends local, S3 emulator VersityGW 1.11.0, and mem; seed 37):

- W1 seeds a tree. The tree is the Boost 1_85_0 tree (the hash of the tar is above and in BASELINE.md), plus 2,000 random files of 4 KiB to 1 MiB (log-uniform sizes) and 2 random files of 256 MiB.
- W2 is 20,000 random reads of ranges of 4 KiB to 128 KiB in the W1 files, warm and cold.
- W3 is 5,000 writes of 4 KiB, each with fsync, with a commit every 50 writes (the #170 pattern).
- W4 removes every second W1 file in sorted path order. Then it runs a full GC (W4 full) and an online GC with W3 beside it (W4 online).
- W5 is a crash loop of 50 rounds on local, the S3 emulator and mem, seed `3737373737373737`. It kills at random points, reopens, and runs the conformance checks of root after objects, torn writes, fsync promise, epoch and replay.
- The S3 injected latency is 20 ms and 80 ms per request, fixed.
- The device mock and the KV-lower mock run conformance and counters only, with no wall time.

**D3 measurement.** 100 ref changes on the S3 emulator through the chosen design. A ref change is a ref create or update that today writes a registry checkpoint into `head`. The cost is the median of the requests of all kinds per ref change, from the `Metered` counters. When the cost is above 1.0, the checkpoint becomes an object that `head` points to by content key. The measurement is made in Phase 40, and the shape is recorded in the ADR.

## Run counts

Each row has WARM_RUNS warm runs and COLD_RUNS cold runs, after one warm-up run that is not timed. The constants are in the section "Tolerance rule".

What one run is:

- chunk-bench: one process over both inputs. Cold on Linux means after a cache drop. On macOS a cold run is a fresh copy of the input, labelled fresh-dir, not cold.
- index-bench: one `run` per size. The 1M and the 10M rows are separate. Warm uses the kept store. Cold uses a new store, and on Linux it uses `--drop-caches`. The create numbers come from the warm-up and the cold runs.
- tests: one full test command. Cold on Linux means after a cache drop. On macOS the run uses a new TMPDIR, labelled fresh-tmp.
- coverage: one coverage.sh run. Cold means after a cache drop.
- crash_load: one `run.sh crash kill` of 10 rounds. Cold means after a cache drop.
- Boost: one launcher run. Cold means after a cache drop.
- lab rows W1 to W4: one driver run for each (design, backend, workload). W2 cold is after a cache drop. The other rows get a cold class the same way (open item 7).
- W5: one run of 50 rounds for each (design, backend).

A Linux cache drop is VM-wide: a privileged container writes 3 to /proc/sys/vm/drop_caches. A run is therefore cold in the VM only. The VM disk is a file on the macOS host.

Each cell has a time limit (runs/timeouts.txt). A run that exceeds it is killed and has rc 124. A run with an rc other than 0 is not a final run. The pilot estimate for the 11 cells is 8.9 hours of run time on a loaded host (runs/queue.txt), with no re-run.

## Host state and void runs

```text
HOST_LOAD1_MAX = 8.0
VM_LOAD1_MAX = 2.0
FOREIGN_MAX = 0
MAX_RERUNS = 2
```

Idle means: host load1 is at most HOST_LOAD1_MAX, VM load1 is at most VM_LOAD1_MAX, and at most FOREIGN_MAX other containers are active. The check is made before and after the run.

A run outside these limits is repeated up to MAX_RERUNS times. After that the run is kept and marked loaded.

The owner can accept a loaded host for a window. In that case the answer is recorded in runs/window.txt. In that window, runs are kept at once and marked loaded. This draft has no such answer (open item 1).

Loaded rows are used. Every table gives the loaded count. The raw load values are in every row, so a later change of a limit classifies the rows again without a new run.

## Noise rule

For each row and cache class, the spread is N = (max - min) / median over the runs. When the median is 0, the divisor is the largest absolute value, and when that is also 0, the divisor is 1.

The value n_half = |median(odd runs) - median(even runs)| / median is reported but is not used.

The tail statistic is the max of the runs. It is the min for a metric where lower is worse. 10 runs give no p99, so the tail is the max.

The A/A floor of the product benches is in BASELINE.md. The A/A floor of the lab rows comes from Candidate 0. A cold row is judged only against a cold baseline.

## Tolerance rule

```text
MEDIAN_TOL = 0.02
TAIL_TOL = 0.05
NOISE_FACTOR = 2.0
WARM_RUNS = 10
COLD_RUNS = 5
```

The rule in code is scripts/baseline/tolerance.py at the blob that PREREG.freeze names.

The limit of the median is MEDIAN_TOL, or NOISE_FACTOR x N when N is larger than MEDIAN_TOL. The limit of the tail is TAIL_TOL, or NOISE_FACTOR x N when N is larger than TAIL_TOL. N is the spread of the baseline rows (see open items 2 and 3).

A change is its difference to the baseline median, divided by the divisor of the noise rule.

The check is one-sided: only a worse value fails. A metric is worse by the direction that its name suffix gives.

The metrics are judged in this order: counts (syncs, requests by kind, bytes, GC copy bytes, peak RAM), then CPU time, then wall time. A loss in any judged metric is a loss. A metric of the group info is reported and is not judged.

The names and the directions of the metrics follow the suffix grammar of tolerance.py. When this text and the code differ, the code at the frozen blob wins, and the difference is an amendment.

## Which baseline each gate uses

Phase 40 (DEC-01, gate G6) compares each prototype with Candidate 0. Candidate 0 is today's product code (the chunk store and the metadata through the facade), run through the Phase 38 bench driver with the procedure of this document.

Phase 44 (QUAL-02) runs the 11 product cells again with `scripts/baseline/run-all.sh` at the final commit. It compares each cell with BASELINE.md by `tolerance.py compare`.

The coverage floor is `scripts/safety/coverage-floor.txt`.

## Tie-break

Two totals within 1.0 point are a tie.

A tie goes to the higher Bench score. When the Bench scores are also within 1.0 point, the tie goes to the higher Code impact score (the smaller code impact). When these scores are also within 1.0 point, the owner decides in the ADR, with the numbers.

## Decision inputs

The gates come first, then the total.

Counts come before CPU time and wall time. On a loaded host the wall-time limit can be wide (NOISE_FACTOR x N). This is stated here and is not hidden.

S3 numbers come from a local emulator with injected latency. They give the shape, not the cost on a real S3.

NVMe numbers come from the mocks.

## Amendments

After the freeze, a change is a new section that is appended at the end of this file. Its heading has this form, numbered from 1:

```text
## Amendment N - YYYY-MM-DD - <reason in one line>
```

The body names the section that it replaces and gives the reason. No earlier text changes. A change of tolerance.py names its new blob in a line `tolerance_py_blob=<hash>`.

No amendment exists at the freeze.
