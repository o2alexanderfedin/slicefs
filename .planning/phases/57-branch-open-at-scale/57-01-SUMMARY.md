---
phase: 57-branch-open-at-scale
plan: 01
subsystem: storage-engine-design
tags: [store-index, one-way-door, old-binaries, docs, probe]

requires: []
provides:
  - "docs/design/store-index.md: the proposal page for the owner OK (layouts A/B/C, D1-D14, old binaries with probe facts, rehash)"
  - "scripts/docker-linux-test/old-binaries.sh and run.sh mode old-binaries (reused by plan 57-11)"
affects: [57-05, 57-06, 57-08, 57-09, 57-10, 57-11]

actuals:
  tokens: 13200
  tasks: 2
  commits: 4

plan_head_before: cef1ca9177ecd7e872da4c02f1589c4bfbc2af31
plan_head_after: d486b4edec4f880322fad544e43c5345bb0fd455

key-files:
  created:
    - docs/design/store-index.md
    - scripts/docker-linux-test/old-binaries.sh
  modified:
    - scripts/docker-linux-test/run.sh

key-decisions:
  - "Owner answer 2026-12-18: layout-b-changes: D2 folder = sindex/ (not index/); bits in the manifest value; D14 = yes, a background upload of sealed one-entry packs bounded by the new slot count, if 57-02 shows one or two putting threads; all other D items as recommended; store-create note accepted"
requirements-completed: []
status: complete
---

# Phase 57 Plan 01: Store index proposal and old-binary probe 

**All three tasks are done. The owner answered the checkpoint on 2026-12-18 (see Owner answer).**

## Owner answer

Date: 2026-12-18. The owner answered four questions in the session. Answers word for word:

- Layout: "B, D1-D14 as proposed (Recommended)"
- Folder name: "sindex/ (Recommended)"
- Shard bits: "In the manifest (Recommended)"
- D14: "Yes, if measured (Recommended)"

Resume word: `layout-b-changes: D2 folder = sindex/; D4 bits = in the manifest value; D14 = yes`.

| # | Chosen value |
|---|---|
| D1 | `snap/<h2>/<hex>`, snapshot form, role byte 3 for a run and role byte 4 for a filter |
| D2 | New `Space::Index`; delta keys `d-<snap hex>-<len>`, one per commit; one immutable manifest `m-<inverse round>` per GC round, written last by the collector; **the folder is named `sindex/`** (changed from the proposal `index/`; the two layout tests in `engine_layout_tests.rs` that assert no `index/` folder stay as they are) |
| D3 | Full `Loc` with a dictionary per run: 50 B + 41 B per pack |
| D4 | `bits` is a parameter of each build, chosen by GC for about 32 MiB per shard; shard = first bits of the id digest; **`bits` is stored in the manifest value**, not in the key |
| D5 | A separate filter object per shard: 10 bits and 7 probes, cached on the local disk |
| D6 | One unsharded delta object per commit, plus one key |
| D7 | GC rebuilds from the sorted file when deltas reach 1/8 of the base bytes or 64 objects |
| D8 | The first GC of the new build makes the index of an old store |
| D9 | Page size 16 KiB (327 entries) |
| D10 | One lookup per put now; batches later |
| D11 | The delta is written at commit |
| D12 | Index writes on when a manifest exists, with a `Tuning` switch to turn them off |
| D13 | Pin links as today, and measure the first commit after open |
| D14 | Yes: a background upload of sealed one-entry packs, bounded by the new slot count, because 57-02 measured one putting thread in the #709 case (`max_in_flight` 1; the `WINDOW` lock in `file.rs` serializes chunk puts above 1 MiB) |
| Store-create note | Accepted: the new build lists `sindex` in its `STORE_DIRS` and does not require it in `has_engine_spaces` |

Effect on later plans: the folder name `index/` in plans 57-05 to 57-11 reads as `sindex/`. This is a name change only; the key syntax, the role bytes, the entry bytes, the filter and the manifest are as proposed. No re-plan is needed for it.

## Accomplishments

- `docs/design/store-index.md` (commits a0a2946d, 4a306b23 and the commit after it): why, the six rules, the shared proposal, layouts A/B/C with derived sizes and costs at 5,037 / 10M / 100M / 1B ids, the 18 Phase 62 rows copied whole from `chunk-store.md`, D1-D14 with the one-way column, the old-binary table, the probe, the rehash rules.
- `scripts/docker-linux-test/old-binaries.sh` and `run.sh old-binaries` (commit 4a306b23): host download with a fail-closed `SHA256SUMS` check (exactly one line, must match), then the script in Docker with its own `timeout`s.
- No file under `crates/` or `vendor/` changed (guard prints `guard-present` after each task).

## Probe: step lines and fact lines, word for word

Run: `scripts/docker-linux-test/run.sh old-binaries` (third run, with an empty `lock-index` file in the store root beside `index/d-probe`; the logs of runs 1 and 2 are in the scratchpad as `old-bin-probe.log` and `old-bin-probe2.log`; run 2 gave the same step lines and the same facts but for the object count of the v2.7.0 control line). Steps: 10 (5 for each tag), facts: 2 `store-create` lines.

```text
fact v2.6.0 store-create-control exit=2 line=error: unrecognized subcommand 'store'
fact v2.6.0 store-create exit=2 line=error: unrecognized subcommand 'store' tree=same
v2.6.0 root-create: ok
v2.6.0 branch-write: ok
v2.6.0 gc: ok
fact v2.6.0 rehash-dry-run-control exit=1 line=slicefs rehash error: no committed state found on the branch of /tmp/old-bin/work/v2.6.0.ctl
v2.6.0 rehash-dry-run: ok
v2.6.0 read-back: ok
fact v2.7.0 store-create-control exit=0 line=store exists, same settings: nothing was written
fact v2.7.0 store-create exit=0 line=store exists, same settings: nothing was written tree=same
v2.7.0 root-create: ok
v2.7.0 branch-write: ok
v2.7.0 gc: ok
fact v2.7.0 rehash-dry-run-control exit=0 line=Objects of another hash: 165, about 1575539 bytes. A real run writes every value into the new store; this is an estimate of how many objects change their hash.
v2.7.0 rehash-dry-run: ok
v2.7.0 read-back: ok
```

Reading of the facts:

- Research A11 (an old `store create` calls a store with `index/` "not a store") is **not confirmed**: v2.7.0 answers "exists", exit 0, tree unchanged, with `index/d-probe` and `lock-index` in the copy. The control before `index/` gives the same line. `has_engine_spaces` needs the engine folders, and `index/` is then one more user entry. v2.6.0 has no `store create` at all (exit 2, usage error). In v2.6.0 the check that refuses foreign entries (`only_store_dirs`, `dir.rs:60`) has one caller: `only_engine_leftovers`, used for a crashed `rehash` target (`rehash.rs:256`). That case was not run.
- All five steps passed on both tags with an `index/d-probe` junk file in the copy; `gc` left it unchanged.
- First run, fixed in the script: v2.6.0 `rehash --dry-run` with no `--branch` failed ("no committed state found on the branch of ..."). The control line shows the same answer on a base store with no `index/`: a v2.6.0 behavior, not an index cost. The step now passes `--branch`.
- Limit of the probe: the `index/` content is junk (location probe only). No role-3 object exists, so the old collector rule (F14) rests on the code of both tags, not on a run.
- The step `root-create` runs `root create` (empty branch) and `root clone` of the tag (the branch with the seeded files), because `root create` alone has no seeded files for the read back.

## Deviations from Plan

**1. [Rule 1 - Bug] Probe script: first run FAIL of v2.6.0 `rehash-dry-run`.** Found in the first run. Cause: v2.6.0 asks for a commit on the branch of the host. Fix: `--branch <branch>` in the step, and a `rehash-dry-run-control` fact line for the answer without it. Files: `scripts/docker-linux-test/old-binaries.sh`. Commit 4a306b23.

**2. [Plan wording] v2.6.0 has no `store create`.** The plan expected `store create` on both tags. The fact line records the usage error. Two `store-create` fact lines still exist (one for each tag), as the verify needs.

**3. [Deviation from research 4.5] D4 cell.** The page puts `bits` in the manifest value (research 3.2) and adds "shard rule: yes" to the one-way cell of D4. Research 4.5 says `bits` is "in the key" and "Key syntax yes; policy no". Research 3.2 and 4.5 disagree on where `bits` is; the page keeps 3.2 and says so in the D4 cell. The owner answers this too.

**4. [Scope] Extra fact lines.** `store-create-control` and `rehash-dry-run-control` and the `lock-index` file are not in the plan. They are controls that make the facts readable.

Otherwise: Tasks 1 and 2 as written. The page does not use the STALE words, and it names no `.planning` file, memory note or program that embeds SliceFS. D14 uses the wording of the plan, so "plan 57-02" appears in the public text twice.

## Checks run

- `python3 -I scripts/docs-check.py pages docs/design/store-index.md`: ok.
- `python3 -I scripts/docs-check.py same-facts <draft> docs/design/store-index.md` (draft = the first plain version, saved in the scratchpad; the probe section was added after the pass): ok.
- The 18-row python check of Task 1: `ok 18`. `grep -c "^| D14 "` = 1, `grep -c "^## Three layouts"` = 1, link grep >= 1.
- `bash -n` of both scripts; `old-binaries.sh` has git mode 100755.
- Probe verify greps on the log: 10 step lines, 2 `store-create` fact lines.

## af:plain

| file | kind | af:plain | same-facts |
|---|---|---|---|
| docs/design/store-index.md | new | yes | ok |

The text was written under the af:plain rules in one pass (skill loaded before writing). The draft copy was saved, then a review pass changed 8 phrases (`-ing` forms and a noun chain). The probe section was written in the same style after the same-facts run.

## Threat Flags

None. The old binaries run only in the container, on a copy of a store in `/tmp`, after a `SHA256SUMS` check (T-57-01).

## Open item

The owner answer is not recorded. The plan is at the `checkpoint:decision` of Task 3.
