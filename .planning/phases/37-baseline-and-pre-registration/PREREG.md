# Phase 37 pre-registration

## Status

DRAFT. Not frozen. The owner reads this draft before the freeze (plan 37-09). After the freeze, PREREG.freeze names the commit.

## Scope and order

This section is written in Task 2 of plan 37-07.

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

This section is written in Task 2 of plan 37-07.

## Hard gates

This section is written in Task 2 of plan 37-07.

## Workloads

This section is written in Task 2 of plan 37-07.

## Run counts

This section is written in Task 2 of plan 37-07.

## Host state and void runs

```text
HOST_LOAD1_MAX = 8.0
VM_LOAD1_MAX = 2.0
FOREIGN_MAX = 0
MAX_RERUNS = 2
```

The rest of this section is written in Task 2 of plan 37-07.

## Noise rule

This section is written in Task 2 of plan 37-07.

## Tolerance rule

```text
MEDIAN_TOL = 0.02
TAIL_TOL = 0.05
NOISE_FACTOR = 2.0
WARM_RUNS = 10
COLD_RUNS = 5
```

The rule in code is scripts/baseline/tolerance.py at the blob that PREREG.freeze names.

The rest of this section is written in Task 2 of plan 37-07.

## Which baseline each gate uses

This section is written in Task 2 of plan 37-07.

## Tie-break

This section is written in Task 2 of plan 37-07.

## Decision inputs

This section is written in Task 2 of plan 37-07.

## Amendments

After the freeze, a change is a new section that is appended at the end of this file. Its heading has this form, numbered from 1:

```text
## Amendment N - YYYY-MM-DD - <reason in one line>
```

The body names the section that it replaces and gives the reason. No earlier text changes. A change of tolerance.py names its new blob in a line `tolerance_py_blob=<hash>`.

No amendment exists at the freeze.
