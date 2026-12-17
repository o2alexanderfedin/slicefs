# Phase 53: Seed CLI: tag only, required name, idempotent - Discussion Log

> **Audit trail only.** Do not use as input to planning, research, or execution agents.
> Decisions are captured in CONTEXT.md — this log preserves the alternatives considered.

**Date:** 2026-12-15
**Phase:** 53-seed-cli-tag-only-required-name-idempotent
**Areas discussed:** Scope of the break, Repeat texts, Store settings flags

---

## Scope of the break

| Option | Description | Selected |
|--------|-------------|----------|
| Yes, same change | import refuses no store, requires --name, drops v2.6.1 warnings | ✓ |
| Seed only | keep import's warnings until a later release | |

**User's choice:** Yes, same change

| Option | Description | Selected |
|--------|-------------|----------|
| No, --name is required | clap refuses a missing --name; no escape flag | ✓ |
| Add --no-name | keeps the old tag named by its ID; permanent flag | |
| Auto name from source dir | name the tag after the source directory | |

**User's choice:** No, --name is required

---

## Repeat texts

| Option | Description | Selected |
|--------|-------------|----------|
| Short #623 texts | note/error texts per #623, no-store text with the path, exit 0/1 | ✓ |
| Exact ROADMAP texts | no-store text without the path | |
| Separate exit code | 'name taken' exits with its own code | |

**User's choice:** Short #623 texts

---

## Store settings flags

| Option | Description | Selected |
|--------|-------------|----------|
| Keep as mismatch checks | flags stay and refuse a store with other settings | |
| Remove them from seed | settings live only on store create | |

**User's choice:** "Get into the shoes of a sysadmin, and keep only the ones that make sense. Least possible surprise."
**Notes:** Interpreted as: remove --hash, --chunk-profile, --boundary-salt and --format-line from seed and import; they live only on store create; seed --help shows only --name, --dedup-from, --jobs, --tar-view; release notes say where the flags went.

---

## Decided autonomously

[auto] [Repeat] — Q: "Mechanism for no writes on repeat" → Selected: "hash-only pre-pass when tag N exists" (reversible technical — decided autonomously: internal code path)
[auto] [Repeat] — Q: "What 'store unchanged' means in the test" → Selected: "recursive path+size list plus bytes of name/, lease/, gc/" (reversible technical — decided autonomously: test-only)
[auto] [Repeat] — Q: "dedup-from line on a repeat with no writer" → Selected: "no dedup-from line when no writer opens" (reversible technical — decided autonomously: follows from the pre-pass)
[auto] [Migration] — Q: "How to migrate script calls and docs" → Selected: "update all in this phase to store create → seed --name → root clone" (reversible technical — decided autonomously: scripts are internal)
[auto] [No store] — Q: "What counts as no store" → Selected: "no header object; header-only store is valid" (reversible technical — decided autonomously: matches existing header detection)

## Claude's Discretion

- Internal API of the pre-pass and of the `run_seed*` library wrappers.
- Which file is the "operator guide" (docs/user/README.md is the closest).

## Deferred Ideas

None
