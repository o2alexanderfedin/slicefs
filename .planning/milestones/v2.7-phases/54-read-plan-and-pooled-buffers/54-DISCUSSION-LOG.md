# Phase 54: Read plan and pooled buffers - Discussion Log

> **Audit trail only.** Do not use as input to planning, research, or execution agents.
> Decisions are captured in CONTEXT.md — this log preserves the alternatives considered.

**Date:** 2026-12-15
**Phase:** 54-read-plan-and-pooled-buffers
**Areas discussed:** Config switch, iovec reply

---

## Config switch

| Option | Description | Selected |
|--------|-------------|----------|
| One `pools` key | The existing `pools` / `--pools true|false` switches Codecs, Buffers and the Phase 55 slot together, as #648 says. | ✓ |
| One key per pool | `pools.codecs`, `pools.buffers`, `pools.slot`, as io-performance.md 9.7 rule 2 says. | |

**User's choice:** "Get into the shoes of a sysadmin. Least possible surprise."
**Notes:** Read as one documented `pools = true|false` key meaning "reuse memory between requests"; per-pool switches are developer knobs and get no public names.

---

## iovec reply

| Option | Description | Selected |
|--------|-------------|----------|
| Add patch 6 data_iov | `ReplyData::data_iov(&[IoSlice])`, modelled on ResponseIoctl, listed in PATCHES.md. | ✓ |
| No patch | Join all into one pooled reply buffer and keep reply.data; one more copy for uncompressed chunks. | |

**User's choice:** Add patch 6 data_iov (Recommended)

---

## Decided autonomously

[auto] [Buffers pool] — Q: "Shape and cap unit of the pool?" → Selected: "byte-capped Vec<u8> pool with 2-3 size classes" (reversible technical — decided autonomously: internal API)
[auto] [Buffers pool] — Q: "Default idle cap?" → Selected: "(workers + 2) x (128 KiB + max chunk), internal constant" (reversible technical — decided autonomously: one constant)
[auto] [Check in place] — Q: "API of the check in place?" → Selected: "check_into + decompress_into, old check kept for the collector" (reversible technical — decided autonomously: new functions beside the old)
[auto] [Read plan] — Q: "How are chunks joined?" → Selected: "leaf cursor + one batched read_many per READ, all existing safety rules kept" (reversible technical — decided autonomously: internal path, bytes unchanged)
[auto] [Read plan] — Q: "Second READ in flight?" → Selected: "no cold private reader; clone the cursor path" (reversible technical — decided autonomously: internal)
[auto] [Read plan] — Q: "Shared node cache?" → Selected: "out of scope" (reversible technical — decided autonomously: can be added later)
[auto] [Buffer handoff] — Q: "How does a pooled buffer cross layers?" → Selected: "read_into / read_many_into, DataResult holds an owning pooled guard" (reversible technical — decided autonomously: internal types)
[auto] [Proof] — Q: "How to prove syscalls?" → Selected: "strace in Docker for the doc row plus a counting SharedPacks test in CI" (reversible technical — decided autonomously: tests and doc)
[auto] [Proof] — Q: "How to prove copies?" → Selected: "test counters; kernel copies argued in the doc" (reversible technical — decided autonomously: test-only)
[auto] [Safety] — Q: "Stale bytes in reused buffers?" → Selected: "poison decorator test, safe Rust" (reversible technical — decided autonomously: test approach)
[auto] [Scope] — Q: "PR slices?" → Selected: "4 slices; slice 3+ after the Phase 52 fixture is merged" (reversible technical — decided autonomously: order only)
[auto] [Scope] — Q: "FSKit and tar view?" → Selected: "FSKit in scope for correctness, tar view out" (reversible technical — decided autonomously: scope line)

## Claude's Discretion

None.

## Deferred Ideas

- Shared node cache (8.3 item 5); manifest cache (R2); tar view read path; per-pool public switches.
