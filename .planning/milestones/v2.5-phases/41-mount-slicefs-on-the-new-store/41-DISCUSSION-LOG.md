# Phase 41: Mount SliceFS on the new store - Discussion Log

> **Audit trail only.** Do not use as input to planning, research, or execution agents.
> Decisions are captured in CONTEXT.md — this log preserves the alternatives considered.

**Date:** 2026-12-04
**Phase:** 41-Mount SliceFS on the new store
**Areas discussed:** Store format, Where the code joins, Refs and build, Mount behavior

---

## Store format

| Option | Description | Selected |
|--------|-------------|----------|
| Q1 recommended | One engine format for local and S3 (FORMAT 10, incompat) | ✓ |
| Q1 alt | Keep today's chunk-store format on local disk; engine only on S3 | |
| Q2 recommended | No migration tool; old stores refused with a clear message | ✓ |
| Q2 alt | A copy tool `slicefs migrate` | |

**User's choice:** Accept all

---

## Where the code joins

| Option | Description | Selected |
|--------|-------------|----------|
| Q3 recommended | ChunkStore API as a front over the engine Writer/Reader | ✓ |
| Q3 alt | Callers use the engine directly; ChunkStore removed | |
| Q4 recommended | Keep SliceFS trees as engine objects; SliceFS `Refs` walker skips parents | ✓ |
| Q4 alt | Switch to the engine FILE/DIR pages | |
| Q5 recommended | Only the engine collector; old GC deleted | ✓ |
| Q5 alt | Keep the old GC for the local disk | |

**User's choice:** Accept all

---

## Refs and build

| Option | Description | Selected |
|--------|-------------|----------|
| Q6 recommended | Branch = engine branch, tag = engine tag; pins and temp refs as tags with `pin/` and `tmp/` prefixes | ✓ |
| Q6 alt | Keep the old registry checkpoint as one object a branch points to | |
| Q7 recommended | Cargo feature `s3` on slicefs-cli, off by default | ✓ |
| Q7 alt | A separate binary `slicefs-s3` | |

**User's choice:** Accept all

---

## Mount behavior

| Option | Description | Selected |
|--------|-------------|----------|
| Q8 | Explicit `--branch` required for a writable mount | |
| Q8 | Host name as default branch, `--branch` overrides | ✓ |
| Q9 | Read-only mount follows new commits (poll) | ✓ |
| Q9 | Read-only mount is a snapshot at mount time | |

**User's choice:** Host name default; follow new commits.

---

## Decided autonomously

[auto] [Locks] — Q: "How do engine locks fit the lock ranks?" → Selected: "Engine locks below Rank::Store; no engine call under Rank::Store; debug check" (reversible technical — decided autonomously: internal code)
[auto] [Order of PRs] — Q: "In which order does the work go?" → Selected: "chunk-store, metadata objects, head and segments, mount lock, S3, two-machine test" (reversible technical — decided autonomously: only the order of work)
[auto] [Faults] — Q: "How do the MemIo fault tests move?" → Selected: "To the in-memory backend of crates/storage, each with a failing-without-fault test" (reversible technical — decided autonomously: test code only)
[auto] [Two-machine test] — Q: "How is it built?" → Selected: "Docker Compose, two SliceFS containers plus VersityGW, then RustFS" (reversible technical — decided autonomously: a test script)
[auto] [Open time and memory] — Q: "Add a local index cache now?" → Selected: "No; measure first" (reversible technical — decided autonomously: no format change needed later)
[auto] [Write log] — Q: "Which write log?" → Selected: "storage_engine::BranchLog" (reversible technical — decided autonomously: exists and matches D1/D2)

## Claude's Discretion

- The default poll interval of a read-only mount.

## Deferred Ideas

- Local index cache; remote write log; real AWS runs.
