# Phase 55: Decoded-chunk slot and cold-read measurement - Discussion Log

> **Audit trail only.** Do not use as input to planning, research, or execution agents.
> Decisions are captured in CONTEXT.md — this log preserves the alternatives considered.

**Date:** 2026-12-15
**Phase:** 55-decoded-chunk-slot-and-cold-read-measurement
**Areas discussed:** Trust policy, Measurement

---

## Trust policy

| Option | Description | Selected |
|--------|-------------|----------|
| Check once at decode | The slot holds only checked bytes; memory is trusted; each pack fetch is still checked. | ✓ |
| Check again each use | Hash the whole chunk again on each READ served from the slot. | |

**User's choice:** Check once at decode (Recommended)

---

## Measurement

| Option | Description | Selected |
|--------|-------------|----------|
| Linux Docker only | Same setup as the existing rows; adds a 16 MiB-chunk row. | |
| Linux and macOS | Also a first macOS (FUSE-T/FSKit) baseline; not comparable with the earlier rows. | ✓ |

**User's choice:** Linux and macOS

---

## Decided autonomously

[auto] [Slot] — Q: "Where does the slot live after Phase 54?" → Selected: "per inode, as a Buffers entry" (reversible technical — decided autonomously: internal)
[auto] [Slot] — Q: "Memory bound?" → Selected: "global byte cap replacing the 64-entry clear" (reversible technical — decided autonomously: one constant)
[auto] [Slot] — Q: "Busy slot?" → Selected: "reuse the decoded bytes via Arc (updates D-07)" (reversible technical — decided autonomously: internal)
[auto] [Slot] — Q: "When is the slot used?" → Selected: "only when the chunk is larger than the request" (reversible technical — decided autonomously: internal)
[auto] [Slot] — Q: "Idle trim?" → Selected: "drop on release or inode eviction" (reversible technical — decided autonomously: internal)
[auto] [Switch] — Q: "On/off switch?" → Selected: "the single pools key" (reversible technical — decided autonomously: no new name)
[auto] [Proof] — Q: "How to show decoded once?" → Selected: "decode counter test, sequential and 2 in flight; additive slot part in the pools line" (reversible technical — decided autonomously: tests)
[auto] [Rows] — Q: "Which rows?" → Selected: "existing rows plus a 16 MiB-chunk row" (reversible technical — decided autonomously: doc rows)
[auto] [RSS] — Q: "Which RSS?" → Selected: "fresh read-only mount" (reversible technical — decided autonomously: method)
[auto] [Script] — Q: "Where to keep script and raw output?" → Selected: "next to ab.sh" (reversible technical — decided autonomously: file location)

## Claude's Discretion

None.

## Deferred Ideas

- Shared decoded-chunk LRU across files; per-pool public switches.
