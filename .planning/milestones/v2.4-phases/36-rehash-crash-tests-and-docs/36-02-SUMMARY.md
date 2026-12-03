---
phase: 36-rehash-crash-tests-and-docs
plan: 02
subsystem: scrub
tags: [scrub, refs, registry, json, docs]
status: complete
requires:
  - phase: 31-registry-commits-and-format-9
    provides: gc_roots_lenient, Registry::iter, short_prefix_lens, the scrub of the objects of every ref (31-09)
provides:
  - scrub step 1 (root nodes) and step 3 (path pass) over the head tree and each distinct tree of the refs
  - the additive JSON field damaged[].files[].ref and the text label "ref <short ID> (<name>)"
  - the stop of the path pass at the use cap (damaged_truncated)
affects: [36-05 docs check, scrub --json readers]
actuals:
  tokens: 7630
  tasks: 2
  commits: 4
plan_head_before: 66c3591
plan_head_after: 79851056db992861c0e453d861a24e0a85a2beb7
tech-stack:
  added: []
  patterns:
    - "RootLabel enum (Live, Ref { id, text }); Use borrows the label, only FileUse owns strings"
key-files:
  created: []
  modified:
    - crates/slicefs-cli/src/scrub.rs
    - crates/slicefs-cli/tests/scrub_report_tests.rs
    - docs/user/scrub.md
key-decisions:
  - "The JSON field `ref` holds the full ref ID in the hyphen form (`RefId` Display), the same text as `id` of `root list --json` and as the `ref <id>` error lines of scrub, so a script can join them. The plan said 'full ID hex'; the hyphen form is hex with hyphens and `<ref>` selectors accept it."
  - "A tree that the head and refs share is walked one time; its uses name `live`, or else the first ref in ID order (the doc says so)."
  - "The tree of each ref comes from one `read_commit` per ref in scrub.rs (GcRoots has no ref-to-tree map, and registry.rs is outside this plan); a target that does not read adds no root, as the verify pass already reports it."
  - "The cap stop runs before each tree, so `damaged_truncated` is set only when a tree is left unwalked."
  - "`version` stays in the JSON, always null (owner call, CONTEXT)."
requirements-completed: [OPS-01]
duration: about 75 min
completed: 2026-12-01
---

# Phase 36 Plan 02: Scrub over every ref Summary

Scrub now reads the root node of, and after damage walks, the head tree and each distinct tree of the refs; a use in a ref tree is `root: "ref"` with the new JSON field `ref` (full ref ID) and the text line `ref <short ID> (<name>): <path>`; the path pass stops at the use cap.

## Branch and commits

Branch `feat/phase-36-plan-02` (from `origin/plan/phase-36`, as the orchestrator said; the plan text names `feat/phase-36-scrub-refs` from `develop`). Not pushed.

| Task | Commit | Content |
|------|--------|---------|
| 1 (tracer) | a874679 | per-ref roots for steps 1 and 3, `RootLabel` enum, `FileUse.ref_id` (`rename = "ref"`), `FileUse.label` (text only), test `a_tag_only_chunk_names_the_tag_path` |
| 2 | 8537576 | cap stop, three unit tests, one integration test, `docs/user/scrub.md`, `damaged_truncated` doc |
| - | 3f8fcd3 | this SUMMARY (first version) |
| - | 7985105 | docs only: removes the sentence "These tests had no refs." from `docs/user/scrub.md` (no source; the gc-memory run had a snapshot) |

## What was built

- `scrub_with`: the root list is the head tree (`RootLabel::Live`), then for each registry entry (in ID order, zipped with `short_prefix_lens`) the tree of its commit when a `HashSet<ObjectKey>` does not have it yet. Step 1 reads each root node; the `Walk` finds of step 2 match any root; step 3 walks each root in order; step 4 stays on the head tree (`bad_root[0]`). Memory: the root list has at most one entry more than the ref count (the registry is in RAM already); the walks still stream.
- Step 3 stops before the next tree when `findings.recorded >= caps.paths` and sets `truncated`.
- JSON is additive: `live` uses are unchanged (`root`, `version: null`, `path`, ...); `ref` uses add `"ref": "<full ID>"`. No field is removed or renamed.
- Module doc of `scrub.rs` (steps 1, 3, 4, Memory), the `roots_verified`, `corrupted_roots`, `damaged_truncated` and `FileUse` field docs. No "Phase 36" text is left in `scrub.rs`.
- `docs/user/scrub.md`: "What scrub does" (each distinct tree once, the cap, the root-node check), "Run time and memory" (one walk per distinct tree), a second output example copied from a real run of `a_tag_only_chunk_names_the_tag_path` (`  ref 018bcf (v1): /big.bin`, `Roots verified : 2`), the use line list, the JSON rows (`roots_verified`, `corrupted_roots`, `root`, new `damaged[].files[].ref`, `version` always `null`, `damaged_truncated`), and "What to do after damage" for a `ref` path (mount a branch with `--root`; delete a tag or pin with `slicefs root delete <store> <ref>`).

## TDD record

- Task 1 RED: `a_tag_only_chunk_names_the_tag_path` failed with `left: Array []` (no use listed), `roots_verified: 1`, `corrupted_roots: 0`. GREEN after the change: 10/10 in `scrub_report_tests`.
- Task 2: the new tests passed at once with the code of Task 1 (dedup and stop were written together). Fail-once run: with the stop disabled (`if false && ...`) and the dedup disabled (`|| true`), `the_path_pass_stops_at_the_use_cap` failed (`files_total` 2, want 1), `refs_on_one_tree_are_walked_once` failed (four uses: `live` and three refs, want one), `a_tag_only_chunk_names_the_tag_path` failed (`roots_verified` 3, want 2). Restored: 11/11 integration, 24/24 `--lib scrub`.
- Tracer gate: the Task 1 `<verify>` passed end to end before Task 2.

## Gate results

| Gate | Result |
|------|--------|
| Before commit a874679: `scripts/safety/clippy.sh`, `cargo test --workspace` (the exact Task 1 tree) | clippy EXIT=0; workspace EXIT=0, 2264 passed, 0 failed |
| Plan gate (Task 2 tree, `G=target/36-02-gate`): clippy | EXIT=0 (`CLIPPY ... result=ok`, `UNSAFE ... result=ok`) |
| Plan gate: host `cargo test --workspace` | EXIT=0, 2268 passed, 0 failed |
| Plan gate: Docker `scripts/docker-linux-test/run.sh test` (own volume `slicefs-target-p3602`, removed after) | EXIT=0, 2382 passed, 0 failed |
| Acceptance greps | `rename = "ref"` 1; `fn a_tag_only_chunk_names_the_tag_path` 1; `Phase 36` in scrub.rs 0; `fn refs_on_one_tree_are_walked_once` 1; ``files[].ref` `` in scrub.md 1; `directories of the live root` 0 |
| No "-ing" verb forms in new text | only `string`/`String` (table type) hit |

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 2 - Missing coverage] Two more unit tests**
- `a_ref_whose_commit_does_not_read_adds_no_root` (a damaged tag commit: no root, `roots_verified` 1) and `a_ref_label_has_the_name_only_when_the_ref_has_one` (no ` (<name>)` part with no name), for the new branches. Coverage was not measured here (`run.sh coverage` not run); the 95.00 % floor runs in CI.
- Commit: 8537576

**2. [Rule 2 - Doc made false] Doc text outside the plan's list of sections, in the same files**
- `damaged_truncated` (code doc and JSON row), `roots_verified` and `corrupted_roots` rows, "Run time and memory", and "What to do after damage" for `ref` paths.
- Commit: 8537576

**3. Process: commit split**
- One commit per task, each after a green `cargo test --workspace` and clippy (the user rule), so no RED-only commit; the RED runs are recorded above. The cap stop moved to the Task 2 commit as the plan orders it.

**4. Branch**
- `feat/phase-36-plan-02` from `origin/plan/phase-36` (orchestrator instruction) in place of the plan's `feat/phase-36-scrub-refs` from `develop`. The name is outside the executor's `agent-*` allow-list; it was used on the orchestrator's instruction.

**5. Form of the `ref` value**
- The plan says "full ID hex"; the code writes the hyphen form (`RefId` Display, for example `018bcfe5-6800-7707-8707-070707070707`), the same text as `id` of `root list --json`. A change to the 32-digit form is one line (`entry.id.hex()` in `RootLabel::of_ref`) plus the expected values of two tests.

**6. Gate scope of the last commits**
- 3f8fcd3, 7985105 and the SUMMARY fix are docs only, on the code tree that passed the plan gate. No test or script reads `docs/user/scrub.md` (`grep -rn 'scrub\.md' crates scripts`: only a comment in `cli.rs` about the exit block, which did not change), so the gate was not run again.
- Other readers checked: `grep -rn 'Roots verified\|roots_verified\|corrupted_roots' scripts .github` and the same names plus `live: ` in `docs/`: no hit outside `scrub.md`.

Not changed: `docs/research/gc-memory.md` line 308 ("walks the directories of each root") is a record of a Phase 29 measurement and stays true; no change needed.

## Known Stubs

None.

## Self-Check: PASSED

- FOUND: crates/slicefs-cli/src/scrub.rs, crates/slicefs-cli/tests/scrub_report_tests.rs, docs/user/scrub.md
- FOUND: a874679, 8537576, 3f8fcd3, 7985105 (ancestors of HEAD)
