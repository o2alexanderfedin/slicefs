---
phase: 71-release-replay-and-commit-on-a-busy-store-422
plan: 13
subsystem: docs (release note, user and design pages), slicefs gc (busy type, coordinator task), slicefs-cli (gc help)
tags: [d-25, q1, q2, q3, exit-code, ex-tempfail, gc, release-note, docs, ste, mutation]
status: complete

requires:
  - phase: 71-12
    provides: cmd::exit_code, gc_exit_code (3 before 75), GC_EXIT_HELP, the regenerated commands.md
provides:
  - "slicefs::is_busy_error also sees storage_engine::Error::Busy (not CollectorBusy, BranchBusy, Stopped, LeaseLost)"
  - "gc: a round error keeps the engine error as its source (gc::RoundFailed, private; same text 'gc: <engine text>'); a busy gc round exits 75"
  - "collector::run_rounds_into (pub(crate)): the sums of the rounds before an error; gc ends a busy round after a failed index step as IndexStepFailed (3 wins over 75)"
  - "GC_EXIT_HELP: 'When the index step fails and the store is also busy, the code is 3'; commands.md regenerated"
  - "the release note of Phase 71 (docs/releases/whats-new.md) and 75 in the exit tables (README.md, roots.md x2)"
  - "D-25 corrections: request-handling.md, write-log.md, limits.md, config.md, install.md"
affects: [71-14]

tech-stack:
  added: []
  patterns:
    - "An error wrapper with the same Display and the typed source, so the exit-code predicate walks the chain"
    - "A crate-private run that fills the sums through &mut, so the public signature stays and the caller keeps the sums at an error"

key-files:
  created:
    - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-13-red-gc.log
    - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-13-mutations.log
    - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-13-suites.log
    - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-13-suites-first-run.log
  modified:
    - crates/slicefs/src/lib.rs
    - crates/slicefs/src/gc.rs
    - crates/slicefs/src/collector.rs
    - crates/slicefs-cli/src/cmd/mod.rs
    - crates/slicefs-cli/src/cmd/offline.rs
    - crates/slicefs-cli/src/cli.rs
    - crates/slicefs-cli/tests/collector_wiring_tests.rs
    - docs/user/commands.md
    - docs/releases/whats-new.md
    - docs/user/README.md
    - docs/user/roots.md
    - docs/user/limits.md
    - docs/user/config.md
    - docs/user/install.md
    - docs/design/request-handling.md
    - docs/design/write-log.md

key-decisions:
  - "The busy rule of the engine goes into slicefs::is_busy_error only (one arm: storage_engine::Error::Busy). chunk_store::is_store_busy is a released public predicate and stays as it is"
  - "gc exit order: 1 (a failure that is not busy, damage) before 3 (a failed index step) before 75 (busy). A busy round after a round that failed the index step ends as IndexStepFailed (3); the report gets the line of the busy round, the store-index line and the disk usage line. Reversible"

requirements-completed: [REL-01, REL-02, REL-03]

duration: ~2h
completed: 2026-12-29

actuals:
  tokens: 17200    # chars/4 over the diff 1a7b136c..e0b7d36a (68846 chars)
  tasks: 4         # Task A, Task B (coordinator), Task 1, Task 2
  commits: 8       # git rev-list --count 1a7b136c..e0b7d36a, before the SUMMARY commit
plan_head_before: 1a7b136c622faabec0198256533bf1d92deecf7a
plan_head_after: e0b7d36a17457abb2f9fd84f365f4bd1a3a13714
---

# Phase 71 Plan 13: the release note, the D-25 doc corrections, and the gc busy type Summary

**A gc round that gives up on a busy store now keeps its engine error as the source, so `slicefs gc` exits 75. When an earlier round failed the store-index step, gc still exits 3. The gc help says this as one rule. The release note names the Phase 71 changes. The exit tables list 75, and the design and user pages that Phase 71 made false are corrected in plain English.**

## Task A (coordinator decision): the busy type of a gc round

Cause: `gc_with` made text of a round error (`map_err(|e| format!("gc: {e}"))`), and `is_busy_error` did not know `storage_engine::Error::Busy`. 71-12 wrote that no busy gc path exists. The code says otherwise (found by reading, not reproduced with a real engine round; the tests inject the error through a scripted collector): the copy step of a round calls `self.writer.flush()?` (`storage-engine/src/collect.rs`, the end of the copy of the live objects), and since 71-03 `flush_turn` gives `Busy(slot_stall)` after the stall limit with no store progress. So a gc round on a busy store gave up, and gc exited 1. (A busy store in the index step is not a round error: `index_failed` counts it in `index_errors`, so gc exits 3 there.)

Fix (`cc44d117`):
- `slicefs::is_busy_error`: one more arm, `storage_engine::Error::Busy(_)`. The other engine kinds with "busy" in their name (`CollectorBusy`, `BranchBusy`) and `Stopped`, `LeaseLost` are not busy.
- `gc.rs`: the private `RoundFailed(storage_engine::Error)`. Its text is `gc: <engine text>` (the same text as before), and its source is the engine error.
- The precedence hole (found during the work): `run_rounds_checked` dropped the sums of the earlier rounds at an error. With only the two changes above, a run whose round 1 failed the index step and whose round 2 gave up busy would exit 75, not 3. The new `collector::run_rounds_into` (`pub(crate)`) fills the sums through `&mut`, and `run_rounds_checked` keeps its public signature. `gc_with` ends a busy round error after a failed index step as `IndexStepFailed` (3). It says the line of the busy round, the `store index:` line and the disk usage line first. A round error that is not busy keeps exit 1, also after a failed index step. The order is 1, then 3, then 75.
- Doc comments: `IndexStepFailed`, `run_gc` (the errors list), `is_busy_error`, `cmd::exit_code`.

### Tests

| Test | Level | File | Red at `c39c73f7` |
|------|-------|------|-------------------|
| `an_engine_busy_error_is_busy_and_the_other_engine_kinds_are_not` | unit | `crates/slicefs/src/lib.rs` | yes |
| `a_gc_round_that_gives_up_on_a_busy_store_keeps_the_busy_type` | unit (gc run, scripted collector, manual clock) | `crates/slicefs/src/gc.rs` | yes |
| `a_busy_round_after_a_failed_index_step_ends_with_the_index_error` | unit | `crates/slicefs/src/gc.rs` | yes (`left: None`) |
| `a_failed_round_after_a_failed_index_step_keeps_the_round_error` | unit, guard | `crates/slicefs/src/gc.rs` | green (guard of exit 1) |
| `gc_exit_code_of_a_busy_gc_round_is_75_and_3_after_a_failed_index_step` | unit through the real `gc_report` and `gc_exit_code` | `crates/slicefs-cli/src/cmd/offline.rs` | yes (`left: 1, right: 75`) |
| `gc_whose_round_gives_up_on_a_busy_store_exits_75` | integration (App with a busy collector, `cmd::exit_code`) | `crates/slicefs-cli/tests/collector_wiring_tests.rs` | yes |

Red log: `71-13-red-gc.log`.

No end-to-end test through the binary: `slicefs gc` runs the collector in the child process, with the real clock and the directory backend of the child. The child has no collector seam, and a test cannot hold the pack writes of another process. The e2e rig of 71-11 (`busy_exit_codes.rs`) works only because the busy work runs in a mount of the test process and the child talks to it through the control socket. gc has no such path. No hook was added for it.

### Mutations (`71-13-mutations.log`)

| Mutation | Change | Killing tests | Result |
|----------|--------|---------------|--------|
| MA1 | no `storage_engine::Error::Busy` arm in `is_busy_error` | lib unit, gc x2, offline, collector_wiring | red |
| MA2 | `RoundFailed::source` gives `None` (the old text-only error) | gc x2, offline, collector_wiring | red |
| MA3 | the arm also takes `CollectorBusy` and `BranchBusy` | `an_engine_busy_error_is_busy_and_the_other_engine_kinds_are_not` | red |
| MA4 | no 3-wins rule (every round error ends the run) | `a_busy_round_after_a_failed_index_step_ends_with_the_index_error`, offline | red |
| MA5 | the 3-wins rule takes every round error, not only a busy one | `a_failed_round_after_a_failed_index_step_keeps_the_round_error` | red |

Each mutation was reverted, and `git diff --quiet -- crates` passed after each (in the log).

## Task B (coordinator decision): the gc help text

`GC_EXIT_HELP` said for 3 "The code is 3 also when the store is busy" and then 75 "the store is busy". Now the 3 line says "When the index step fails and the store is also busy, the code is 3". `gc_help_lists_each_exit_status` asserts the new line and the absence of the old line (red with the old text, then green). `docs/user/commands.md` regenerated with `python3 -I scripts/docs-check.py commands --write target/debug/slicefs` (27 command paths); then `commands: ok`. Commit `7ecc3b5b`.

## Plan 71-13 docs

Task 1 (tracer, `4ec12261`):
- `docs/releases/whats-new.md`: a new `### Changes` section (the changes since v2.9.2): a release on a busy store does not fail; the gate wait of a release and of a `releasedir` has a limit; the replay waits on a busy store at the mount start (a truncate, a write, a size change, a release); commits try again (`root commit`, the commit after the replay, the final commit), outside the gate; the final commit at the unmount (75 with the log and the lease kept; 1 when bytes are lost); the new exit code 75 (3 wins for gc). In `### Changes for programs that embed SliceFS`: `MetaError::Busy` + `#[non_exhaustive]` (one compile error; add a `Busy { .. }` arm and a wildcard arm; built only through `busy` and `busy_unknown`); `sync`, `flush` and `close` now give the busy error after `Tuning::slot_stall` with no progress ("They waited with no limit before") and the limit of the bound (a close waits for each upload thread; a backend call that never returns is not bounded); `final_failure_is_busy()` and the busy reason in `StopReport::failure` (`StopReport` keeps its fields; no typed field is described); the control-socket value and the older client (parse error, exit 1, as before); one line of the additive items, with the four `#[doc(hidden)]` items named as not a stable API. The v2.9.2 items are not changed. No level-2 heading.
- `docs/user/README.md` "Exit status": the 75 row of the plan.
- `docs/user/roots.md`: 75 in "Exit status of `slicefs gc`" (with the message `gc: all upload slots stayed busy for <n> ms`) and in "Exit status"; the 3 row says that 3 wins when the store is also busy (coordinator decision).
- The tracer verify ran once, with the edits of both tasks in the tree (not as a separate gate before Task 2): selftest, pages, index, both CI `facts` runs and `make-notes.sh --self-test` were ok. The whole verify list ran again at HEAD `e0b7d36a` (see "docs-check results").

Task 2 (`726c85eb`):
- `docs/design/request-handling.md`: a release hands back like a write (also in the `SLOT_YIELD` constants row, `e0b7d36a`); the bounds (70.2 s for a write, flush, fsync or release job; 120.2 s for a `setattr` with a truncate only); the gate wait of `release` and `releasedir`; the "known effect" paragraph replaced by the commit retry (`commit_retrying`, `retried_unit`, the final unit; whole tries; no gate between tries; give-up with `MetaError::Busy` and code 75), the D-15 value zero with its reason, and the remaining known effect (the timer commit has no retry and its cut has no hand-back); the release item of the park (weight 0, no deadline, no end at the stall, ends when stored, at a stop or at the close of the park). No constants row: the D-15 value is an inline `Some(Duration::ZERO)` in `ctl.rs`, not a named constant.
- `docs/design/write-log.md` (R3-B1): the #847 sentence rewritten (a busy record waits; a stop only after the stall limit, exit 75, log and lease kept; another open error stops the mount at once; the gone-inode rule and the store read error rule kept). The unmount section: the unit tries again first (also after the stop signal); "In both cases the mount exits with code 1" replaced by 75 (first row, busy) / 1 (first row, another error; second row).
- `docs/user/limits.md` (#170 and #734 sentences only), `docs/user/config.md` (`mount.stall_limit`: a release also stops its wait after 10 s; commit and replay retry; the waits of a commit and of the unmount end with the busy error; the unmount exit 75 or 1), `docs/user/install.md` (`docker stop`: code 75 for a last commit that gives up on a busy store).

Plain-English pass (`579a49a7`, `e0b7d36a`): the writing-plainly rules (af:plain) on all added lines. Changes: one long replay sentence split (the grep "truncate ... waits" still holds); "did nothing" to "does nothing". The new text has no -ing verb form and no perfect tense (a grep of the added lines finds only the nouns "nothing" and "setting").

Coordinator decision: exit code 75 is next to the gc exit codes in `docs/user/roots.md`.

## docs-check results (at `e0b7d36a`)

- `selftest`: `SELFTEST ok`
- `pages docs/user/*.md README.md docs/design/request-handling.md docs/design/write-log.md docs/releases/whats-new.md`: `pages: ok`
- `index`: `index: ok`
- `facts docs/user/troubleshooting.facts docs/user/troubleshooting.md`: `facts: ok` (52 rows); `facts docs/user/reporting-bugs.facts docs/user/reporting-bugs.md`: `facts: ok` (18 rows). (The plan's bare `facts` prints the usage; these are the CI forms.)
- `inbound` of the changed pages: `inbound: ok`
- `commands target/debug/slicefs`: `commands: ok`
- `make-notes.sh --self-test`: `SELFTEST make-notes.sh ok cases=108`
- The home-path and e-mail grep of the changed doc lines against the phase base: no hit. No license text. No name of a program that embeds SliceFS or of the company of the build-delivery product.
- Acceptance greps: whats-new `MetaError::Busy` 1, `non_exhaustive` 1, `with no limit before` 1, `never returns` 1, `truncate ... waits` 1, the #847 v2.9.2 line 1, `test_busy_error` 1, `replay_log_typed` 1, `^## ` 0; README `| 75 |` 1; roots `| 75 |` 2; request-handling "moves the retry of a commit out of the gate" 0, `commit_retrying` 1; limits "A release or a commit that" 0; install "code 75" 2; config "the flusher, a commit, a release, a truncate" 0; write-log "truncate ... waits|stall" 1, "In both cases the mount exits with code 1" 0.

## Suites

`71-suites.sh` (cap 60 min), `71-13-suites.log`, HEAD `579a49a7` (all code of the plan; later commits change docs only): `SUITES runs=3 failed=0`.

| Suite | Passed | Failed | Ignored |
|-------|--------|--------|---------|
| `-p slicefs --lib` | 947 | 0 | 0 |
| `-p slicefs-cli --lib` | 97 | 0 | 0 |
| `-p slicefs-cli --test busy_exit_codes` | 1 | 0 | 0 |
| `--test cli_error_tests` | 5 | 0 | 0 |
| `--test collector_tests` | 12 | 0 | 0 |
| `--test collector_wiring_tests` | 6 | 0 | 0 |
| `--test gc_cli_tests` | 10 | 0 | 1 |
| `--test gc_clock_tests` | 1 | 0 | 0 |

The first job (`71-13-suites-first-run.log`, HEAD `7ecc3b5b`) had the first two suites green with the same counts. Its third set named a test target that does not exist (`help_tests`, an error of this executor, not a flake), so cargo refused that set. The help tests are in `-p slicefs-cli --lib`. Paths in both logs are replaced with `<repo>`, `<home>`, `<tmp>`.

`cargo clippy -p slicefs -p slicefs-cli --all-targets`: no warning outside the vendored `fuser`. No package added: `git diff --quiet 1a7b136c HEAD -- Cargo.lock 'crates/*/Cargo.toml'` exits 0.

## Commits

| Task | Commit | Message |
|------|--------|---------|
| A (red) | `c39c73f7` | test(71-13): red tests: a busy gc round keeps its type and exits 75, 3 after a failed index step |
| A (fix) | `cc44d117` | fix(71-13): a gc round that gives up on a busy store keeps its type and exits 75 |
| A (mutations) | `6e669654` | test(71-13): mutation log of the gc busy type |
| B | `7ecc3b5b` | docs(71-13): gc help says 3 wins over 75 as one rule; commands.md regenerated |
| 1 | `4ec12261` | docs(71-13): release note of Phase 71 and exit code 75 in the exit tables |
| 2 | `726c85eb` | docs(71-13): the design, limits, config and install texts that Phase 71 made false |
| plain | `579a49a7` | docs(71-13): plain-English pass |
| plain | `e0b7d36a` | docs(71-13): request-handling: SLOT_YIELD row names the release; the hand-back callers as one rule |

## af:plain

| file | kind | af:plain | same-facts |
|---|---|---|---|
| docs/releases/whats-new.md | new section + new items | yes | ok |
| docs/design/request-handling.md | changed paragraphs + new item + row | yes | ok |
| docs/design/write-log.md | changed paragraphs | yes | n/a (written in STE from the plan facts; no earlier draft to compare) |
| docs/user/README.md | new row | yes | n/a (the row text of the plan) |
| docs/user/roots.md | changed row + new rows | yes | n/a (written in STE; no earlier draft) |
| docs/user/limits.md | changed sentences | yes | n/a (written in STE; no earlier draft) |
| docs/user/config.md | changed sentences | yes | n/a (written in STE; no earlier draft) |
| docs/user/install.md | changed sentences | yes | n/a (written in STE; no earlier draft) |
| docs/user/commands.md | generated from `--help` | n/a | n/a |

**Process note (as in 69-06 and 70-07):** the texts were written in STE with the `af:plain` / `af:writing-plainly` rules loaded, then one review pass on all added lines. Only two pages have a draft before that pass, so `same-facts` ran for those two only. `same-facts` ran on the `4ec12261` draft of `whats-new.md` and the `726c85eb` draft of `request-handling.md` against HEAD: both `same-facts: ok`. `docs-check.py summary 71-13-SUMMARY.md 1a7b136c HEAD` flags the seven `n/a` rows for that reason (it is not a CI check), as in 70-07.

## Deviations from Plan

**1. [Coordinator task A, Rule 1 - Bug] A busy gc round lost its type.** See Task A. 71-12's note that no busy gc path exists is wrong: the copy flush of a round gives `Busy` since 71-03.

**2. [Rule 1 - Bug, found in Task A] The 3-wins decision had a hole across rounds.** `run_rounds_checked` dropped the sums at a round error. Fixed with the crate-private `run_rounds_into`; the public signature did not change.

**3. [Coordinator task B] The gc help line reworded; commands.md regenerated.**

**4. [D-25 scope] `docs/user/config.md` had one more sentence that Phase 71 made false** ("The mount syncs the write log and exits with code 1" for the WAL strategies that keep the log). It now says 75 when the store was busy and 1 for another error. `docs/user/install.md` "code 1 if it cannot store an open file" became "code 75 or code 1".

**5. [D-25 scope] `request-handling.md`: the `retry::SLOT_YIELD` constants row now names the release** (Phase 71 made "a write, a flush and an fsync" incomplete).

**6. [Plan text] The plan's `facts` verify command with no arguments prints the usage.** The CI form (`facts <facts file> <page>`, two pages) was run instead.

## Flakes and issues

None seen in this plan's runs. The failed first suite job was a wrong target name in the command (see "Suites"), not a flake.

## Owner questions

- (Reversible, decided) gc exit order 1, 3, 75, also across rounds: a busy round after a round that failed the index step exits 3, and its report has the line of the busy round. Say if you want 75 there.

## Self-Check

PASSED. Files: `71-13-red-gc.log`, `71-13-mutations.log`, `71-13-suites.log`, `71-13-suites-first-run.log`, `docs/releases/whats-new.md`, `docs/user/commands.md` exist. Commits `c39c73f7`, `cc44d117`, `6e669654`, `7ecc3b5b`, `4ec12261`, `726c85eb`, `579a49a7`, `e0b7d36a` are ancestors of HEAD. No home path, tmp path or e-mail address in the SUMMARY or the logs of this plan. The tree has no mutation (`git diff --quiet -- crates`).
