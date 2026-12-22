---
phase: 61-several-mounts-2
plan: 01
subsystem: gc, ctl, store process, Linux check, docs
tags: [several-mounts, MULTI-03, E1, gc, tracer, af:plain]
status: complete
requires:
  - phase: 60-08
    provides: several roots of one store in one store process, the interim GC guard
provides:
  - slicefs gc and the timer of a mount run beside several mounted roots (E1); the Phase 60 guard is gone
  - multi-mount.sh step 5: gc beside two written roots with a live writer, sha256 of every file, scrub
  - the guard tests rewritten as GC-runs tests
  - docs without the guard (troubleshooting, user and design limits, store-format); rows F46-F48 removed
  - first FSKit CI run of the "Multi-mount check (fskit)" step on a GitHub macOS runner (baseline for 61-10)
affects: [61-02, 61-03, 61-08, 61-09, 61-10, 61-12, 61-13]
actuals:
  tokens: 15500
  tasks: 3
  commits: 2
plan_head_before: 84a595e77f2189591eca7ce44d0549753ff7c462
plan_head_after: ad4351ad14443af6f96981b76a446545087c7456
tech-stack:
  added: []
  patterns:
    - "The check of each GC round (slicefs gc and the timer) is the readers check only (header::refuse_beside_readers)"
    - "A note text that a test checks comes from one text function (mount::alone_note), so its literal occurs once"
key-files:
  created: []
  modified:
    - crates/slicefs/src/gc.rs
    - crates/slicefs/src/ctl.rs
    - crates/slicefs/src/mount.rs
    - crates/slicefs/src/store_host.rs
    - crates/slicefs/src/collector.rs
    - scripts/docker-linux-test/multi-mount.sh
    - docs/user/troubleshooting.md
    - docs/user/troubleshooting.facts
    - docs/user/limits.md
    - docs/design/limits.md
    - docs/design/store-format.md
decisions:
  - "E1 applied: the engine round is the GC cut over all mounted roots; no count of roots anywhere in SliceFS"
  - "live_mount_locks, probe_counted, ctl_dir_of and Entry::mount_id stay for 61-08/61-09, with a narrow allow(dead_code) and a reason"
metrics:
  duration: 24 min (wall time of this executor, the CI run included)
  completed: 2026-12-21
---

# Phase 61 Plan 01: GC beside several mounted roots (tracer) Summary

`slicefs gc` and the collector timer now run while several roots of one store are mounted and written: the Phase 60 guard is removed from gc.rs, ctl.rs, mount.rs, store_host.rs and collector.rs, and on Linux FUSE a GC beside roots A and B (with a writer in B and a cross-root hit) freed the 8 MiB of garbage, kept every file of both roots (sha256) and left `scrub` clean.

## Tasks

| Task | Name | Commit | Files |
|---|---|---|---|
| 1 (tracer) | End to end on Linux FUSE: gc beside two mounted, written roots | 254e5df5 | gc.rs, ctl.rs, mount.rs, store_host.rs, collector.rs, multi-mount.sh |
| 2 | Docs and the fact table without the guard, through af:plain | ad4351ad | troubleshooting.md, troubleshooting.facts, limits.md (user, design), store-format.md |
| 3 | FSKit CI steps on a GitHub macOS runner | (this SUMMARY) | 61-01-SUMMARY.md |

## What changed

- gc.rs: no count of roots before the first round or before each round. `run_rounds_checked` gets the readers check (`header::refuse_beside_readers`) for each round and each poll. `run_gc`, `gc_report` and `gc_with` now need `Sync` on the app (the check runs on the watcher thread of a round); all callers pass `App` (`cargo test -p slicefs-cli --no-run` passes).
- ctl.rs: `roots_here`, `roots_in`, `more_roots_text`, `refuse_more_roots`, `refuse_more_roots_in` removed. `probe_counted`, `live_mount_locks`, `ctl_dir_of` stay (61-08, 61-09) with new doc comments.
- mount.rs: `guard_of` is now `readers_check` (readers check only). The note of a read-only mount alone that cannot make its lock file: `mount::alone_note` ("note: slicefs root list and slicefs report of this machine do not show this read-only mount: {e}").
- store_host.rs: `MORE_ROOTS_SKIP` and `root_count` removed.
- collector.rs: the doc comments name the readers check, not the guard.

## Rewritten tests (setups kept)

| Phase 60 test | Phase 61 test | What it proves now |
|---|---|---|
| store_host `gc_is_refused_while_two_roots_are_mounted` | `gc_runs_while_two_roots_are_mounted` | gc Ok with two roots (also with one record missing); files of A, B (one shared) read back |
| `gc_is_refused_beside_two_read_only_mounts_alone` | `gc_runs_beside_two_read_only_mounts_alone` | gc Ok beside two live mount locks; the tag base reads back |
| `no_gc_with_two_roots` | `the_timer_runs_rounds_with_two_roots` | ManualClock: rounds run, no skip line, files read back; rounds go on after the end of b |
| `a_tag_root_beside_a_writable_root_stops_gc` | `a_tag_root_beside_a_writable_root_keeps_its_files_through_gc` | rounds run beside a tag root; both roots read back |
| `read_only_first_then_writable` | `gc_runs_with_a_read_only_mount_first_then_a_writable_root` | timer rounds and slicefs gc run; the file reads back |
| ctl `roots_here_counts_live_locks_and_live_records` | `live_mount_locks_lists_only_held_locks` | a held lock is listed; a free lock file and a record with no lock file are not |
| ctl `a_lock_that_cannot_be_probed_fails_the_count` | `a_lock_that_cannot_be_probed_fails_the_list` | the list errors and names the file (WR-02) |

The note test `a_read_only_mount_alone_with_no_ctl_gets_a_note` compares with `mount::alone_note`. All of them: `cargo test -p slicefs --lib -- store_host:: ctl:: collector:: gc::` 61 passed, on the ManualClock where the old tests used it (no real sleep).

## Linux FUSE (`run.sh multi-mount`, then `run.sh smoke`)

`RESULT multi-mount: PASS`. The GC steps:

```text
  stored-once: ok (growth 1005 bytes)
  gc time gc-beside-two-roots: 7 s
  gc-beside-two-roots: ok
  writes-during-gc: ok
  gc: freed 12 packs, 8459105 bytes; copied 4515 bytes; expired 0; names freed 0; damaged 0; missing 0; skipped 0
  gc: freed 0 packs, 0 bytes; copied 0 bytes; expired 0; names freed 0; damaged 0; missing 0; skipped 0
  files-after-gc: ok
  scrub-after-gc: ok
  b-writes-again: ok
  gc time gc-beside-ro-then-writable: 6 s
  gc-beside-ro-then-writable: ok
  ro-reads-after-gc: ok
  gc time gc-beside-two-read-only: 0 s
  gc-beside-two-read-only: ok
  ro-reads-after-gc: ok
  ro2-reads-after-gc: ok
```

The round freed the 8 MiB `junk.bin` of A (12 packs) and kept the 16 MiB `same.bin` of B, whose chunks are in packs of A that A no longer uses. Every sha256 line of A and B matched (`a-small-sha`, `a-big-sha`, `b-small-sha`, `b-big-sha`, `same.bin` and `w-1..10.bin` through `files-after-gc` and again in step 4 `b-writes-again`). `run.sh smoke` (all single-root scripts, multi-mount, fixture-v11, quick-start): exit 0, no FAIL line.

## FSKit CI (Task 3)

- Run: https://github.com/o2alexanderfedin/slicefs/actions/runs/50902383651 (workflow_dispatch on `gsd/phase-61-several-mounts-2`, `versions=1_85_0`, `skip_tree=true`)
- SHA: ad4351ad14443af6f96981b76a446545087c7456
- "Report check (fskit)": success, 2 s (`RESULT report-check: PASS`)
- "Multi-mount check (fskit)": success, 5 s (`RESULT multi-mount-fskit: PASS`)
- "Build slicefs (release)": 81 s (21:24:23 to 21:25:44 UTC); "Large copy (fskit)": 61 s
- The Boost round trip with `SKIP_TREE` ended (46 s) before the poll sent the cancel.

## af:plain

| file | kind | af:plain | same-facts |
|---|---|---|---|
| docs/user/troubleshooting.md | changed (guard blocks removed) | yes | ok |
| docs/user/limits.md | changed | yes | ok |
| docs/design/limits.md | changed | yes | ok |
| docs/design/store-format.md | changed | yes | ok |

One af:plain pass (writing-plainly rules) over five fragments (user-limits-gc, user-limits-ro, design-limits-ro, design-limits-gc, store-format-ro); `docs-check.py same-facts` draft to final: ok for each. troubleshooting.md lost only text (the two refusal blocks and their paragraph); its remaining section was in the same pass context. Checks: both facts checks ok (troubleshooting 48 rows, reporting-bugs 17), `pages` ok on the four pages, `inbound` and `index` ok; no `more than one root` or `GC guard` in the four pages; no F46-F48 row.

## Verification

- `cargo build -p slicefs-cli`, `cargo clippy -p slicefs --all-targets -- -D warnings`: ok
- The plan greps: no count/refusal functions in ctl.rs, no `MORE_ROOTS_SKIP`/`root_count`, no "interim guard" and no "not counted by the GC guard" in crates/slicefs/src, no `gc-refused-*` step, `gc-beside-two-roots` present
- `storage-inventory.sh --gate`, `time-inventory.sh --gate`: ok
- Store format 11 (header.rs:52), ctl `SCHEMA` 1 and JSON schema 2 unchanged
- Tracer gate (interactive, human_verify_mode end-of-phase, automated verify): the verify ran again end to end through `run.sh smoke` (it runs multi-mount.sh again): pass

## Deviations from Plan

**1. [Rule 3] `Sync` bound on the gc entry points.** The readers check of each round runs on the watcher thread of the round (`GuardCheck` is `Sync`); the app of `gc_with` had no `Sync` bound. Added to `run_gc`, `gc_report`, `gc_with`; every caller passes `App`.

**2. [Rule 3] Dead code after the count went away.** `ctl_dir_of` (its only caller was gc.rs), `live_mount_locks` (its only production caller was `root_count`) and `Entry::mount_id` (read only by `root_count`) got a narrow `allow(dead_code, reason = "61-08 and 61-09: ...")`, since the plan keeps them for root list and report. `live_mount_locks` has the allow only outside tests.

**3. [Rule 2] More guard text than the plan listed.** `docs/design/limits.md` also had the bullet "No GC beside two roots (interim)" (lines 111-124), replaced by "GC beside all mounts". The collector.rs tests used "a second root is mounted" as the failing check; now "a reader holds the store lock". The test `a_lock_that_cannot_be_probed_fails_the_count` also used the removed functions; it keeps its `live_mount_locks` half.

**4. multi-mount.sh helper names.** The plan named `check_files`; step 5 (a) adds `gc_runs`, `check_sum` and `check_writes`, and the gc time goes into the log (Pitfall 8). The bounds stay at 60 s or less.

## Known Stubs

None.

## Threat Flags

None. T-61-01 (a GC round deletes a pack that a mounted root uses) is mitigated as planned: the Linux step with a cross-root hit and a live writer, sha256 of every file and scrub; 61-02 and 61-03 add the engine and in-process proofs.

## Self-Check: PASSED

- Files: all 11 modified files exist; this SUMMARY exists.
- Commits: 254e5df5 and ad4351ad are ancestors of HEAD.
