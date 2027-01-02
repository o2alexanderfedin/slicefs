---
phase: 72-pessimistic-step-fallback-655
plan: 06
subsystem: stats-and-docs
tags: [step-fallback, live-stats, steps-line, store-host, docs, release-note, red-first, mutation-check]

requires:
  - phase: 72-pessimistic-step-fallback-655
    provides: "steps_dropped and step_fallbacks in BusyCounters, the fallback at the four write sites (72-01 to 72-05)"
provides:
  - "LiveStats::steps_dropped and LiveStats::step_fallbacks (flat keys next to busy_sources, which keeps seven keys)"
  - "text rows Steps dropped and Step fallbacks in Live mount counters"
  - "steps: line of the unmount ends with steps_dropped= and step_fallbacks="
  - "S7 report fields busy_steps_dropped= and busy_step_fallbacks="
  - "user docs and release note of write.step_fallback, the counters and AppBuilder::step_policy"
affects: [72-07, 72-08]

actuals:
  tokens: 4633    # chars/4 over the diff of crates and docs (18532 chars, git diff plan_head_before..HEAD -- crates docs)
  tasks: 3
  commits: 3
plan_head_before: 942e618c8f9833839e369b2de879926935a91ca1
plan_head_after: 1ceb522283d7a2dd8810be68a8f494008c9320bc

tech-stack:
  added: []
  patterns:
    - "additive JSON keys with #[serde(default)] on both sides; the new rows go at the end of a section, the new fields at the end of the steps: line"

key-files:
  created:
    - .planning/phases/72-pessimistic-step-fallback-655/72-06-tdd-red.log
    - .planning/phases/72-pessimistic-step-fallback-655/72-06-mutations.log
  modified:
    - crates/slicefs/src/stats.rs
    - crates/slicefs/src/store_host.rs
    - crates/slicefs/src/filesystem.rs
    - crates/slicefs-cli/tests/step_fallback.rs
    - crates/slicefs-cli/tests/stress_harness.rs
    - docs/user/README.md
    - docs/releases/whats-new.md

key-decisions:
  - "human_stats is now pub(crate) so the store-host test can check the text rows. No public item changed."
  - "The release note adds a new heading ### Changes before ### Fixes, as the plan allowed."

requirements-completed: []  # STEP-02 is not marked here (dispatch rule: do not mark STEP-01..03 in REQUIREMENTS.md).

duration: about 1 h 15 min (the -p slicefs --lib run alone takes 263 s)
completed: 2026-12-30
status: complete
---

# Phase 72 Plan 06: Step counters in stats, the steps line and the docs Summary

**`slicefs stats` shows `live.steps_dropped` and `live.step_fallbacks` (JSON) and the rows `Steps dropped` and `Step fallbacks` (text). A write with 16 dropped steps gives 3 and 1 through the real ctl `stats` request of the in-process store host. The unmount `steps:` line and the S7 line show both counters. The user page and the release note say what they count.**

## Accomplishments

- **Task 1 (tracer).** `LiveStats` has two flat `u64` keys after `busy_sources`; `LiveStats::of` fills them from the snapshot. `busy_sources` keeps its seven keys (the old test `a_stats_request_reads_the_live_counters_of_every_root` still asserts "the seven keys" and passes). `human_stats` prints the two rows after `Busy limit`. The new store-host test `a_stats_request_reads_the_step_counters_of_a_fallback_write` writes 16 KiB, arms 16 drops, writes 16 KiB again, and reads `steps_dropped == 3` and `step_fallbacks == 1` in the ctl reply, in `stats::live_stats`, in the JSON and in the text, with `busy_sources` all 0. Parse tests: an old `live` object (only `busy_sources`, or `{}`) gives 0 for both counters; a test-only struct that knows only `busy_sources` parses the new object. The human test shows nine rows.
- **Task 2.** `steps_line()` appends ` steps_dropped={} step_fallbacks={}` at the end (the readers `flusher_tests` and the two docker scripts read from the start or copy the rest, so appending is safe; `flusher_tests` 28 passed). The S7 line has `busy_steps_dropped={} busy_step_fallbacks={}` after `busy_limit={}`. Test `steps_line_shows_the_step_counters` in `step_fallback.rs`.
- **Task 3.** `docs/user/README.md` (item `Live mount counters`) and `docs/releases/whats-new.md` (new `### Changes` item, and one item under `### Changes for programs that embed SliceFS`). All three texts went through `af:plain` and the `writing-plainly` rules. The docs checks, `make-notes.sh --self-test` (108 cases), the leak check (no home path, no e-mail in changed doc lines) and the no-new-package check pass.

## Red evidence

| Item | Log | Result |
|---|---|---|
| `a_stats_request_reads_the_step_counters_of_a_fallback_write`, `the_human_output_has_a_live_section` | `72-06-tdd-red.log` (run 1, stub: `of()` leaves 0, no rows) | both FAILED; the two parse tests passed (see below) |
| `steps_line_shows_the_step_counters` | `72-06-tdd-red.log` (`# break:` block) | FAILED against the old line |
| mutations M15, M16, M36, M37 | `72-06-mutations.log` | each `RESULT … red` (one test, panicked, exit not 0) |

Mutations: M15 `LiveStats::of` leaves the two fields 0 (store-host test red); M16 the two rows are not printed (human test red); M37 `#[serde(default)]` removed from `LiveStats` (old-object parse test red); M36 `steps_line` omits the counters (red).

## Deviations from Plan

### The two parse tests are not red in the stub run

The stub already has the two fields and keeps `#[serde(default)]`, so `an_old_live_object_gives_zero_step_counters` and `an_old_client_parses_the_new_live_object` pass at once. Their guard is M37 (the old-object test turns red when `#[serde(default)]` is removed). This is a property that holds by design, not new behavior; the plan's red list names only the store-host test, the human-row test and the steps-line test.

### The plan's guard mutation for the seven keys was not run

The acceptance line for `"the seven keys"` lists a guard mutation (the counters put inside `BusySources`). I did not run it: the existing seven-key assert is unchanged and passes, and the plan's mutation list (M15, M16, M36, M37) is complete.

### Other differences (no behavior risk)

1. `human_stats` went from private to `pub(crate)` for the store-host test.
2. The three tasks have one commit each. The tracer task has `feat` with its tests inside; the red runs are in the logs, as in Plan 72-05.
3. The `docs-check.py facts` runs print NOTE lines about line drift of the fact tables (rows F10 and so on). They are older than this plan and the exit code is 0. Not changed.
4. The 72-05 Summary says the stress report prints the step counters. The S7 line did not have them before this plan; they are in now.

## Known Stubs

None.

## Threat Flags

None new. T-72-16: two integers, no path or name. T-72-17: serde defaults both ways, tested, M37 red. T-72-18: the diff check finds no home path and no e-mail. T-72-SC: `git diff --quiet 6bec6f9e -- Cargo.lock crates/*/Cargo.toml` is clean.

## Verification

- `-p slicefs --lib` 878 passed; `stats::` 29; `store_host::` 47; `-p slicefs-cli --test step_fallback` 50; `--test flusher_tests` 28; `--test stress_harness --no-run` builds; `-p slicefs-cli --lib` 90.
- `scripts/safety/clippy.sh`: result ok.
- No flake was seen. No issue was opened.

## Owner questions (one-way doors)

The JSON keys `live.steps_dropped` and `live.step_fallbacks` and the text rows `Steps dropped` and `Step fallbacks` become a public contract at the next release (scripts can read them). They are built as planning decision 4 names them and are additive. The owner can still rename them before the release.

## Next Phase Readiness

STEP-02 is in place (code, tests, docs). Plans 72-07 and 72-08 (real-contender seam, final checks) can start.

## Self-Check

PASSED: both logs exist; the commits `22e32f88`, `40da5ea9` and `1ceb5222` are ancestors of HEAD.
