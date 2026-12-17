# Phase 52: Format-11 fixture and stability promise - Discussion Log

> **Audit trail only.** Do not use as input to planning, research, or execution agents.
> Decisions are captured in CONTEXT.md — this log preserves the alternatives considered.

**Date:** 2026-12-15
**Phase:** 52-format-11-fixture-and-stability-promise
**Areas discussed:** The promise, The fixture

---

## The promise

| Option | Description | Selected |
|--------|-------------|----------|
| Read, or convert | Each later release reads it, or converts it with a documented command; each format change after 11 comes with a read path or conversion plus a test against the v2.6.0 fixture | ✓ |
| Read and write | Later releases must keep writing format 11 too | |
| Read only | Promise reading only; no conversion promised | |

**User's choice:** Read, or convert
**Notes:** None

---

## The fixture

| Option | Description | Selected |
|--------|-------------|----------|
| BLAKE3 store, plain dir | Made once by the official v2.6.0 linux-musl binary in Docker; branch, tag, cloned ref, varied files, under ~300 KiB; plain dir with .gitattributes binary, MAKE.md and manifest | ✓ |
| Plus a SHA-256 store | A second store made with --hash sha256 | |
| One tar archive | A single store-v11.tar that the test unpacks | |

**User's choice:** BLAKE3 store, plain dir
**Notes:** None

---

## Decided autonomously

[auto] [CI check] — Q: "Where does the check run?" → Selected: "in-process read in cargo test plus a Docker FUSE read-only mount script" (reversible technical — decided autonomously: tests and scripts only)
[auto] [CI check] — Q: "How do tests open the fixture?" → Selected: "copy to a temp dir first" (reversible technical — decided autonomously: test code only)
[auto] [CI check] — Q: "Must a read leave the copy unchanged?" → Selected: "yes, compare shared names after reads" (reversible technical — decided autonomously: a test assertion)
[auto] [Broken read path] — Q: "How is a broken read shown to fail CI?" → Selected: "test-only read hook, fixture check must return Err" (reversible technical — decided autonomously: test code only)
[auto] [Rule text] — Q: "Where is the rule written?" → Selected: "doc comment of the fixture test file, fixture README, link from Stability section" (reversible technical — decided autonomously: text only)
[auto] [Docs] — Q: "Which docs change?" → Selected: "README, store-format.md, limits.md, upgrade.md, PROJECT.md" (reversible technical — decided autonomously: text only)

## Claude's Discretion

- Exact wording of the Stability section and README line, within the chosen promise.
- Whether the fixture test asserts read-write access or only a successful read.

## Deferred Ideas

- A second fixture store made with --hash sha256.
- A conversion command for a future format 12.
