---
phase: 33-offline-root-and-pin-commands
plan: 04
subsystem: metadata
tags: [registry, selectors, ttl, hex, parsers, rust]

requires:
  - phase: 33-offline-root-and-pin-commands
    provides: "33-01: RefId::parse/hex, RefKind::name, validate_name; 33-03: reserved properties"
provides:
  - "Registry::resolve(sel, accept) and SelectorError (NotFound, TooShort, Ambiguous, WrongKind): full ID, then exact name over accepted kinds, then a unique hex prefix of at least 6 digits"
  - "parse_ttl, TtlError, MAX_TTL_SECS (3650 days): a number and one unit s|m|h|d|w"
  - "ObjectKey::from_hex: exactly 66 hex digits, either case"
  - "root list text: the PROPS column leaves out name, default and expires"
affects: [33-05, 33-06, 33-07, 33-08, 33-09]

actuals:
  tokens: 7000
  tasks: 2
  commits: 4

plan_head_before: b3fdea875803724087c5df7058eba1d0c68d28b8
plan_head_after: 6d60b127dbacdb606801d7eb5e41626332972658

tech-stack:
  added: []
  patterns:
    - "One selector function for every command that takes a <ref>: the order is fixed (ID, name, prefix) and an ambiguity always lists its candidates"
    - "A prefix matches over all kinds, so an ID prefix shared with a pin is ambiguous even for a branch-only command"

key-files:
  created: []
  modified:
    - crates/metadata/src/registry.rs
    - crates/slicefs-traits/src/key.rs
    - crates/slicefs-cli/src/roots.rs
    - crates/slicefs-cli/tests/root_commands_tests.rs

key-decisions:
  - "Selector error text escapes control characters in the selector and in stored names"
  - "A hyphen-only or empty selector is NotFound; a non-hex text that is no name is NotFound; only a hex text of 1 to 5 digits is TooShort"

requirements-completed: []

status: complete
---

# Phase 33 Plan 04: Selector, TTL and hash parsers Summary

Three strict, pure parsers that every selecting command uses: `Registry::resolve` (REG-04, D16), `parse_ttl` (PIN-01 `--ttl`) and `ObjectKey::from_hex` (PIN-01 `pin add <hash>`), plus the extra `root list` PROPS fix.

## What was built

- **`registry.rs`:** `SelectorError` and `Registry::resolve`. Order: (a) a full ID (hyphenated or 32 hex) gives that ref, `NotFound` or `WrongKind`; (b) an exact `name` among the accepted kinds gives one ref or `Ambiguous`, a name that only another kind holds is `WrongKind`; (c) hyphens removed, hex of 6 or more digits is matched as a prefix over all kinds (one ref, `Ambiguous`, `WrongKind` or `NotFound`), fewer digits are `TooShort`. `Ambiguous` keeps every candidate and prints at most 20 lines (full ID, kind, name or `-`), then `and N more`. Control characters are escaped in all texts.
- **`registry.rs`:** `parse_ttl`, `TtlError`, `MAX_TTL_SECS`: ASCII digits and one lower-case unit; checked arithmetic; zero and over 3650 days refused. Hand-parsed.
- **`key.rs`:** `ObjectKey::from_hex` (exactly 66 hex digits, either case, no panic on multi-byte text) and a new test module.
- **`roots.rs` (extra item):** the PROPS column of `root list` text skips `name`, `default` and `expires` (they have the NAME, FLAGS and EXPIRES columns). The JSON `props` object is unchanged and still holds every property.

## Tests

- `cargo test -p metadata --lib registry::tests`: 36 passed before Task 2; the new tests are `resolve_full_id`, `resolve_name_over_accepted_kinds`, `resolve_name_before_prefix`, `resolve_prefix_rules`, `ambiguous_lists_candidates_and_caps_the_list`, `selector_errors_escape_control_characters`, `parse_ttl_accepts_each_unit`, `parse_ttl_refuses_bad_text`.
- `cargo test -p slicefs-traits --lib key`: 2 passed (`from_hex_round_trips_to_hex`, `from_hex_refuses_other_lengths_and_chars`).
- `cargo test -p slicefs-cli --test root_commands_tests`: 11 passed (new: `list_text_props_column_leaves_out_the_reserved_properties`). Mutation check by hand: with the filter reverted to `name` only, that test fails; the filter was restored.
- `scripts/safety/clippy.sh`: clean, unsafe gate ok (see Deviations 2).
- `cargo test --workspace` (host): 2016 passed, 0 failed, 16 ignored.
- `scripts/docker-linux-test/run.sh test`: exit 0, 2125 passed, 0 failed, 16 ignored.
- Task grep gates: `pub fn resolve` 1, `pub enum SelectorError` 1, `fn ambiguous_lists_candidates_and_caps_the_list` 1, `pub fn parse_ttl` 1, `pub fn from_hex` 1, `fn from_hex_round_trips_to_hex` 1.

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 1 - plan text] The cap test checks more than the plan says**
- The plan asks for "20 candidate lines and 'and 5 more'". The test also checks that the 20 lines are the first 20 in ID order (the 21st ID is absent), that the first candidate shows its name, that exactly 20 matches print no `more` line, and that `candidates` holds all 25. Stronger, not weaker.

**2. [Rule 3 - lint] `scripts/safety/clippy.sh` on the pinned toolchain**
- `chunks_exact(2)` in `from_hex` hit `chunks_exact_to_as_chunks`; replaced with an index loop (commit 6de4cf7). In the test file, the new `plant_props` helper needed a type alias (`type_complexity`), and the `BTreeMap` import became unused; both fixed in the PROPS commit.

**3. [Rule 1 - bug in my test] Column padding**
- The first version of the new binary test assumed one-space padding in the text table; the columns are padded to the widest cell. The test now compares the last whitespace-separated tokens. No product code changed for this.

### Plan interpretation

- Extra item (from the orchestrator, not in the plan): the PROPS fix and its binary test. The test seeds the default branch and asserts `default` in FLAGS and `-` in PROPS, and also a pin with `expires` and a free property `k=v`: EXPIRES shows the time, PROPS shows only `k=v`. `plant` in the test file now calls a new `plant_props`; its signature and the other tests are unchanged.
- `docs/user/roots.md` does not exist on this branch and not on `develop` either (the only files in `docs/user/` are `limits.md`, `scrub.md`, `upgrade.md`). Nothing was created. The plan 33-11 that writes it must say that PROPS shows the properties other than `name`, `default` and `expires`.
- `requirements.mark-complete` was not run: the plan has no instruction to mark REG-04 or PIN-01 complete (REG-04 names were delivered in 33-01; PIN-01 needs 33-08).
- The first `cargo test --workspace` run was killed by my own 590 s timeout (exit 124, no failure); it was rerun in the background with a longer limit and passed.
- The commit trailer is `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>` as the task says, not the harness reminder's model.

## Notes for later plans

- `resolve` returns `&RefEntry`; the caller maps `SelectorError` to its own text (Display is already complete, with candidates). A selecting command passes `|k| k == RefKind::Branch` or similar.
- A name that is also an ID prefix is a name first (D16); `validate_name` already refuses a name that is a full ID.
- `parse_ttl` gives seconds; the caller adds `Now` and stores `expires` as an absolute decimal u64.

## Known Stubs

None.

## Threat Flags

None. T-33-11 to T-33-14 are mitigated and tested as planned (ambiguity lists candidates and prefixes match over all kinds; strict TTL grammar with zero and over-cap refused; `from_hex` takes exactly 66 digits; names escaped in selector errors).

## Commits

- f17da3c feat(33-04): selector resolution (Task 1)
- 1597e8a feat(33-04): strict TTL text and full commit hash parsers (Task 2)
- 6de4cf7 fix(33-04): from_hex without chunks_exact, for the pinned clippy
- 6d60b12 fix(33-04): root list PROPS column leaves out default and expires (extra item)

## Self-Check: PASSED

- FOUND: crates/metadata/src/registry.rs (`pub fn resolve`, `pub fn parse_ttl`)
- FOUND: crates/slicefs-traits/src/key.rs (`pub fn from_hex`)
- FOUND: crates/slicefs-cli/tests/root_commands_tests.rs (`list_text_props_column_leaves_out_the_reserved_properties`)
- FOUND commits: f17da3c, 1597e8a, 6de4cf7, 6d60b12
