---
phase: 72-pessimistic-step-fallback-655
plan: 03
subsystem: cli-config
tags: [step-fallback, config-key, cli-flag, env, toml, store-option, docs, red-first, mutation-check]

requires:
  - phase: 72-pessimistic-step-fallback-655
    provides: "StepFallback (Off, After), check_step_fallback, ConfigBuilder::write_step_fallback, Config::write (Plan 72-02)"
provides:
  - "parse_step_fallback (slicefs-cli cli.rs): exactly off, or digits only, 1 to u32::MAX; one parse for flag, variable and file"
  - "the flag --step-fallback of slicefs mount (Cmd::Mount::step_fallback), the variable SLICEFS_WRITE_STEP_FALLBACK, the TOML key [write] step_fallback, one KEYS row (KEYS.len() 29)"
  - "slicefs::mount::step_fallback (crate-private) and the whole-store option --step-fallback (default 3) in store_options"
  - "docs/user/commands.md (regenerated) and docs/user/config.md (row, scope sentence, paragraph) in plain English"
affects: [72-04, 72-05, 72-06, 72-07, 72-08]

actuals:
  tokens: 5450    # chars/4 over the diff of the plan (21811 chars, git diff plan_head_before..HEAD -- crates)
  tasks: 3
  commits: 3
plan_head_before: d36c34c2438d8ae8e56224a5e8d04e2a0b054fbd
plan_head_after: 133b51b985896c7e73b2453c521cd2f7cd1756d1

tech-stack:
  added: []
  patterns:
    - "a key with a non-String type still takes the shared KEYS row: the row parses the text with the one parse function; a flag is read as raw text by config_file::load"
    - "a value of the whole store is listed once in store_options; the host compares by name, so no extra refusal code is needed"

key-files:
  created:
    - .planning/phases/72-pessimistic-step-fallback-655/72-03-tdd-red.log
    - .planning/phases/72-pessimistic-step-fallback-655/72-03-mutations.log
  modified:
    - crates/slicefs-cli/src/cli.rs
    - crates/slicefs-cli/src/config_file.rs
    - crates/slicefs-cli/src/cmd/mount.rs
    - crates/slicefs-cli/tests/config_file_tests.rs
    - crates/slicefs/src/mount.rs
    - docs/user/commands.md
    - docs/user/config.md

key-decisions:
  - "parse_step_fallback is stricter than u32::from_str: only ASCII digits (so +3 is refused) and a number above u32::MAX gets its own text that names 4294967295. Both stay inside planning decision 5 (only 0 is refused as a value; the type bound is u32)."
  - "Cmd::Mount::step_fallback passes through with_config unchanged: with_config only sees config.mount, and the flag is already in Config::write through config_file::load. The field exists so clap accepts and validates the flag and so --help shows it."
  - "The existing join refusal test a_join_with_another_whole_store_value_is_refused got the --step-fallback case (3 runs, off is refused with the standard text); no new refusal code."

patterns-established:
  - "Mutation harness as in 72-01/72-02 (script in the session scratchpad); this plan stages the tests, applies one break to an uncommitted file, restores it from a byte copy and compares."

requirements-completed: []  # STEP-01 is NOT marked complete here: the final plan marks STEP-01..03.

duration: 85min
completed: 2026-12-29
status: complete
---

# Phase 72 Plan 03: The user surface of write.step_fallback Summary

**`write.step_fallback` is set by `--step-fallback`, `SLICEFS_WRITE_STEP_FALLBACK` or `[write] step_fallback` (`off` or a whole number of 1 or more) through one KEYS row and one parse; it is a whole-store option (default 3) that a later mount cannot change; and the user pages describe it in plain English.**

## Accomplishments

- `parse_step_fallback`: `off` gives `Off`; digits only give `After(n)` through `check_step_fallback`. Refused: `0`, empty, `x`, `-1`, `+3`, `3.5`, `OFF`, `Off`, `OFF `, ` off`, `off `; text says "use off or a whole number of 1 or more". `4294967296` says the largest value is 4294967295. `4294967295` is accepted.
- One KEYS row after `mount.stall_limit` (`KEYS.len()` is 29). Precedence flag, variable, file is tested. Errors name `--step-fallback`, `SLICEFS_WRITE_STEP_FALLBACK` or `write.step_fallback`. An empty variable is no value.
- `store_options` lists `--step-fallback` (default `3`, given only when the key is set, text form `off` or the number). The real join test shows a mount with `--step-fallback off` is refused when the store process runs with 3.
- The binary (clean environment) exits 1 for a bad variable and a bad file key (plain and `--json`), makes no store, and accepts `off` from the file.
- `docs/user/commands.md` is regenerated from `--help`; `docs/user/config.md` has the key row, the scope sentence, `[write]` in the list of tables, and a paragraph. Both went through `af:plain`.

## Task Commits

1. **Task 1 (tracer): flag, variable and file key, one parse, --help, commands page** - `843f1a73` (feat)
2. **Task 2: whole-store option and binary checks, mutation log** - `4a51b1c7` (feat)
3. **Task 3: docs/user/config.md** - `133b51b9` (docs)

**Plan metadata:** the commit of this SUMMARY and the state files (docs).

## Red evidence

| Item | Log | Result |
|------|-----|--------|
| `the_step_fallback_text_is_off_or_a_whole_number_of_1_or_more`, `the_step_fallback_flag_goes_into_the_mount_command`, `the_step_fallback_key_comes_from_a_flag_a_variable_or_the_file`, `the_key_table_matches_the_names_and_the_flags` (29), `a_key_and_its_flag_use_the_same_parser` (new `0` case) | `72-03-tdd-red.log` | 5 FAILED against the stub (parse refuses every text, row missing) |
| `a_whole_store_value_is_given_by_a_flag_a_variable_or_a_key_of_the_file` | `72-03-tdd-red.log` | FAILED (`--step-fallback` not in `store_options`) |
| `the_step_fallback_comes_from_the_config_and_is_a_whole_store_option` | `72-03-tdd-red.log` | FAILED |
| `a_join_with_another_whole_store_value_is_refused` (new case) | `72-03-tdd-red.log` | FAILED (the join of `off` ran) |
| `a_bad_step_fallback_exits_1_and_names_its_source` (binary) | `72-03-mutations.log` | no base-red run: it was written after the row, so M26 is its red evidence |

## Mutations

`72-03-mutations.log`: M14 (`store_options` omits `--step-fallback`), M17 (`parse_step_fallback` accepts 0), M26 (the row reads another variable name), M27 (the row has no flag, so the flag value does not reach `Config`) are all `RESULT Mn: red`; the harness restores each file from a byte copy and compares. The tree under `crates/` was clean after the run.

## Deviations from Plan

### Auto-fixed Issues

None (Rules 1-3 did not trigger).

### Differences from the plan text (no behavior risk)

1. **`with_config` is not given the value from `config.write`.** The plan says to add a line "in the shape of `stall_limit: c.stall_limit.or(stall_limit)` (from `config.write`)". `with_config` takes only `&MountConfig` and the flag is already in `Config::write` (`config_file::load` reads flags as raw text), so the field passes through unchanged. A signature change was not needed.
2. **`parse_step_fallback` accepts digits only** (`+3` refused). The plan list did not name `+3`; `u32::from_str` would accept it. The stricter rule matches "a whole number".
3. **A larger overflow text.** `4294967296` is refused with its own text (the plan list did not name it).
4. **Tests added beyond the plan list:** the flag-into-field test (`the_step_fallback_flag_goes_into_the_mount_command`), the `slicefs` unit test of `step_fallback(config)` and `store_options`, and the `--step-fallback` case in the existing join refusal test.
5. **`a_bad_step_fallback_exits_1_and_names_its_source` had no base-red run** (see Red evidence); the mutation M26 shows it can fail.
6. **Docs:** the sentence of the list of tables now names `[write]`, and the scope sentence names the key. No line of the `mount.stall_limit` text was removed or rewritten (guard count 0). The counters `Steps dropped` and `Step fallbacks` are named in the paragraph; they are built in Plan 72-06 (the docs are for the release of the whole phase).

## Known Stubs

None.

## Threat Flags

None new. T-72-07 (input) is mitigated by the one parse and `check_step_fallback` (M17 red). T-72-08 (a later mount with another value) is mitigated by `store_options` (M14 red) and shown by the join test. T-72-09: the diff of `docs` has no home path and no e-mail. T-72-SC: no package was added (`git diff 6bec6f9e -- Cargo.lock crates/*/Cargo.toml` is empty).

## Verification

- `-p slicefs-cli --lib` 90 passed; `--test config_file_tests` 6 passed; `-p slicefs --lib mount::` 114 passed (58 s); `mount::join_tests` and the new unit test pass.
- `docs-check.py selftest`, `pages docs/user/*.md README.md`, `index` and `commands target/debug/slicefs` pass.
- Gates: clippy gate (`RUST_STABLE=stable scripts/safety/clippy.sh`), `time-inventory.sh --gate`, `storage-inventory.sh --gate` and `fault-ledger.sh --strict` exit 0.

## Owner questions (one-way doors)

- User-visible names, built as planning decision 4 says: flag `--step-fallback` of `slicefs mount`, variable `SLICEFS_WRITE_STEP_FALLBACK`, TOML `[write] step_fallback`. After a release a rename breaks scripts and config files.
- `--step-fallback` is a whole-store option: a later mount that gives another value is refused (as `--stall-limit`).
- `report.rs` `MOUNT_KEYS` does not list the key (research Open Question 7, decided: not needed by STEP-01..03).

## Issues

None opened. No flake was seen.

## Next Phase Readiness

Plan 72-04 adds the locked twins of the other step kinds and removes the interim exit; Plan 72-06 adds the counters that the paragraph of `docs/user/config.md` names.

## Self-Check

PASSED: the two created logs exist; `843f1a73`, `4a51b1c7` and `133b51b9` are ancestors of HEAD; `grep -cE "^RESULT M(14|17|26|27): red"` on the mutation log gives 4.
