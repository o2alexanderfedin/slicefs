# Phase 37: Baseline and pre-registration - Discussion Log

> **Audit trail only.** Do not use as input to planning, research, or execution agents.
> Decisions are captured in CONTEXT.md — this log preserves the alternatives considered.

**Date:** 2026-12-02
**Phase:** 37-Baseline and pre-registration
**Areas discussed:** Scoring rule (D11, D3), Design rules (D5, D6, D8)

---

## Scoring rule (D11, D3)

| Option | Description | Selected |
|--------|-------------|----------|
| Q1 recommended | Median within 2%, p99 within 5%, or 2 x A/A spread if larger; 10 warm and 5 cold runs; counts before wall time | ✓ |
| Q1 alt | Fixed 5% limit on the median | |
| Q1 alt | A/A noise floor only | |
| Q2 recommended | Gates: conformance on 3 backends, memory bound, GC safe, NVMe N2+N4, bench tolerance, coverage >= 95%; tie-break: bench score, then code impact | ✓ |
| Q2 alt | Tie-break: smaller code impact first | |
| Q3 recommended | D3: freeze a rule; keep head shape unless one ref change costs > 1 S3 request | ✓ |
| Q3 alt | Use the content key now | |

**User's choice:** Accept all
**Notes:** None.

---

## Design rules (D5, D6, D8)

| Option | Description | Selected |
|--------|-------------|----------|
| Q1 recommended | D5: format change only if the ADR design needs it, own PR, `incompat` flag | ✓ |
| Q1 alt | No format change in v2.5 (counts against design B) | |
| Q2 recommended | D6: never trust a device result alone; sampled host re-verify and replay; N4 | ✓ |
| Q2 alt | Trust device results with an attestation | |
| Q3 recommended | D8: local-by-contract list; `mount.lock` as writer fence; FORMAT behind the trait; split scored | ✓ |
| Q3 alt | Every file goes through the object interface | |

**User's choice:** Accept all
**Notes:** After the answers, the owner asked to pause before the freeze to read this log.

---

## Decided autonomously

[auto] [Baseline runs] — Q: "Where does each run happen?" → Selected: "chunk-bench and index-bench on macOS host and Docker Linux; Boost mount run and crash_load only in Docker" (reversible technical — decided autonomously: only run scripts change)
[auto] [Baseline runs] — Q: "How is a cold cache made?" → Selected: "Linux: drop caches in privileged Docker; macOS: first run on a new store directory, labeled" (reversible technical — decided autonomously: method is documented, can re-measure)
[auto] [Documents] — Q: "Where do the three documents go?" → Selected: "Phase 37 directory: BASELINE.md, INVENTORY.md, PREREG.md" (reversible technical — decided autonomously: moving a file is cheap)
[auto] [Inventory] — Q: "How is the inventory made?" → Selected: "scripts/storage-inventory.sh grep plus a human review; reused by QUAL-04" (reversible technical — decided autonomously: only a script and a document)
[auto] [D9] — Q: "Sync or async trait?" → Selected: "Sync; private tokio runtime inside the S3 backend only" (reversible technical — decided autonomously: research marks it reversible, Phase 39 tests it)
[auto] [D10] — Q: "Which S3 test server and CI lane?" → Selected: "VersityGW 1.11.0 main, RustFS 1.0.7 second; race test on aws-sdk-s3; mock lane per PR, emulator lane on main and by hand" (reversible technical — decided autonomously: research marks it reversible)

## Claude's Discretion

None.

## Deferred Ideas

None.
