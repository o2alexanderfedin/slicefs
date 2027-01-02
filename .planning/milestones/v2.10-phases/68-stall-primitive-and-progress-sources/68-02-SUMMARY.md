---
phase: 68-stall-primitive-and-progress-sources
plan: 02
subsystem: config
tags: [config, stall-limit, cli-flag, store-options, docs]
status: complete

requires:
  - phase: 68-stall-primitive-and-progress-sources
    provides: "Plan 68-01 (Stall primitive); this plan shares no file with it"
provides:
  - "MountConfig.stall_limit, ConfigBuilder::mount_stall_limit, STALL_LIMIT_DEFAULT (60 s), STALL_LIMIT_MAX (66, from SUBMIT_WAIT), check_stall_limit"
  - "mount::stall_limit(config) (crate-private) and the --stall-limit row of store_options"
  - "slicefs mount --stall-limit <SECONDS>, SLICEFS_MOUNT_STALL_LIMIT, TOML mount.stall_limit"
  - "Docs: config.md row and paragraph, ADR 0002 key row, regenerated commands.md"
affects: [69, 70, 71, 72, 73]

actuals:
  tokens: 6700
  tasks: 3
  commits: 4
plan_head_before: fb777ca61e0809c17fac6f7e80ca7e961449c8f4
plan_head_after: d165c70e7a736e65889f38344059966d5f7517a2
commits: 4

tech-stack:
  added: []
  patterns:
    - "One check function (check_stall_limit) for flag, variable, file key and ConfigBuilder::build"
    - "Store-wide option row named by its flag in store_options"

key-files:
  created: []
  modified:
    - crates/slicefs/src/config.rs
    - crates/slicefs/src/mount.rs
    - crates/slicefs-cli/src/cli.rs
    - crates/slicefs-cli/src/config_file.rs
    - crates/slicefs-cli/src/cmd/mount.rs
    - docs/user/config.md
    - docs/user/commands.md
    - docs/design/adr/0002-composition-root.md

key-decisions:
  - "STALL_LIMIT_MAX = (SUBMIT_WAIT.as_secs() - 1) / 3 = 66, so a change of SUBMIT_WAIT moves the bound"
  - "The limit is not passed to Tuning: no wait reads it in this phase"
  - "#[allow(clippy::large_enum_variant)] with a reason on Cmd, instead of boxing a field of Cmd::Mount (see Deviations)"

requirements-completed: [STALL-02]
---

# Phase 68 Plan 02: mount.stall_limit Summary

The public setting `mount.stall_limit` (flag `--stall-limit`, variable `SLICEFS_MOUNT_STALL_LIMIT`, TOML key): whole seconds 1 to 66, default 60, an option of the whole store, with one start check that names the bound `SUBMIT_WAIT > 3 x stall_limit` (200 s). No wait reads it yet.

## Accomplishments

- `check_stall_limit` is the only check. `parse_stall_limit` (clap and the key table) and `ConfigBuilder::build` all call it, so the three sources and a library user get the same refusal and the same text.
- Precedence is flag, then variable, then file, then default 60 s. A flag has no clap default, so the default comes from `mount::stall_limit(config)`.
- `store_options` has a `--stall-limit` row. A later mount that gives another value is refused with `--stall-limit: the store process has 60, this mount has 30`.
- `docs/user/config.md`, the ADR table and the generated `docs/user/commands.md` list the key. The two new doc texts went through `af:writing-plainly`.

## Tasks

| Task | Name | Commit |
| ---- | ---- | ------ |
| 1 | Config field, setter, check, getter, store-wide row | c6e61832 |
| 2 | Flag, key row, three-source precedence | 82fac85c |
| 3 | Docs of the key | 34b6355d |
| fix | clippy large_enum_variant on Cmd (Task 2 follow-up) | d165c70e |

## Verification

- `cargo test -p slicefs --lib -- config:: mount::`: 99 passed (includes the 3 new or extended tests of Task 1).
- `cargo test -p slicefs-cli --lib`: 87 passed (includes `the_stall_limit_key_comes_from_a_flag_a_variable_or_the_file`, `the_key_table_matches_the_names_and_the_flags` with 28 keys, and the extended whole-store test).
- `cargo check --workspace --all-targets`: no error. `scripts/safety/clippy.sh`: ok. `scripts/time-inventory.sh --gate`: unclassified=0, fixed-wait=0.
- `docs-check.py` selftest, commands, pages, index and both `facts` runs of CI: ok.
- `Cargo.lock` and `crates/*/Cargo.toml` equal to the base of the plan.

## Deviations from Plan

**1. [Rule 3 - Blocking] clippy `large_enum_variant` on `Cmd`**
- **Found during:** final clippy run (`scripts/safety/clippy.sh`) after Task 2.
- **Issue:** the new `stall_limit: Option<u64>` field made `Cmd::Mount` larger than the limit that clippy allows against the other variants. The plan did not foresee it.
- **Fix:** `#[allow(clippy::large_enum_variant, reason = ...)]` on `Cmd`, the same form as `storage-engine/src/writer.rs` and `record.rs`. Boxing a field would change the clap derive and each exhaustive destructure of `Cmd::Mount`, for a value that the process parses once.
- **Files modified:** `crates/slicefs-cli/src/cli.rs`
- **Commit:** d165c70e

**2. Test order (TDD).** Task 1 and Task 2 tests were written with the code, not run red first. Each test asserts the exact text and values of the plan and passed on the first run, except one count in the extended join test (`host.roots()` is 1 after the refused join, as in the existing assertions; I first wrote 2 by mistake and fixed it before the first run result was recorded).

## Known Stubs

- No wait reads `mount.stall_limit` until Phases 69-72. `mount::stall_limit(config)` is read by `store_options` only. The purpose sentence in the docs is the owner-approved contract of the key. Phase 73 (DOC-02) writes the full user text.

## Threat Flags

None. T-68-04 (range check from one function, bound from `SUBMIT_WAIT`) and T-68-05 (store-wide row) are mitigated and tested. The new error text names a number and the bound only.

## Self-Check: PASSED

All 8 modified files exist. Commits c6e61832, 82fac85c, 34b6355d and d165c70e are in the history of HEAD.
