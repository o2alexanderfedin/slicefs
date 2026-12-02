---
phase: 33-offline-root-and-pin-commands
plan: 05
subsystem: cli
tags: [roots, registry, selectors, set, unset, clone, default-branch, clap, rust]

requires:
  - phase: 33-offline-root-and-pin-commands
    provides: "33-02: with_offline_store driver; 33-03: default and expires reserved properties; 33-04: Registry::resolve"
provides:
  - "slicefs root set <store> <ref> <key> [<value>]: one synced RefPut at the same target (rename, default move, free keys)"
  - "slicefs root unset <store> <ref> <key>: removes a property; default and expires included"
  - "slicefs root clone <store> <source> [--name N] [--kind branch|tag]: O(1) ref at the source commit, parent = that commit, no property copied"
  - "cli.rs: RootCmd::Set, RootCmd::Unset, RootCmd::Clone, CloneKind"
  - "docs/user/roots.md: the ref selector rules and a section for each new command"
affects: [33-06, 33-08, 33-09, 33-10, 33-11]

actuals:
  tokens: 9300
  tasks: 2
  commits: 2

plan_head_before: 30d07f6e8025dfb56dc90c309498568ccd05bb35
plan_head_after: f211c9c81d81e2899385691e962c441f9422580f

tech-stack:
  added: []
  patterns:
    - "A property change is built in decide (pure, on a clone of the resolved entry) and written in act with one put_ref at the old target, so no commit hash, target or object changes"
    - "A clone puts a ref at the target of another ref, so put_ref takes the named-target path with no closure walk"

key-files:
  created: []
  modified:
    - crates/slicefs-cli/src/roots.rs
    - crates/slicefs-cli/src/cli.rs
    - crates/slicefs-cli/tests/root_commands_tests.rs
    - docs/user/roots.md

key-decisions:
  - "set refuses expires and unset removes it; unset of a missing key is an error that writes nothing; a clone copies no property (CONTEXT, Claude's discretion)"
  - "unset name is allowed (the plan does not forbid it); a name that two refs share is not refused by set or clone, a selector reports it as ambiguous"

requirements-completed: []

status: complete
---

# Phase 33 Plan 05: root set, unset and clone Summary

`root set`, `root unset` and `root clone` are in the binary on the one offline driver. A property change is one synced `RefPut` at the same target, and a clone is one `RefPut` at the target of another ref.

## What was built

- **`cli.rs`:** `RootCmd::Set { store, target, key, value }`, `RootCmd::Unset { store, target, key }`, `RootCmd::Clone { store, source, name, kind }` and `CloneKind { Branch, Tag }` (default branch). `target`, `source` and the set value take `allow_hyphen_values`, so `name -x` reaches the name check.
- **`roots.rs`:** `run_set`, `run_unset`, `run_clone` on `with_offline_store`. Each `decide` resolves the ref with `Registry::resolve(sel, |_| true)` (all kinds) and builds the new entry on a clone, so a refusal writes nothing.
  - `set name`: `validate_name`. `set default`: no value, branch only, value `1` (the registry moves the property off the old default in `apply_put`). `set expires`: refused with a message that names `pin add --ttl` and `root unset <ref> expires`. Other keys: 1 to 64 byte key, value at most 1024 bytes, then `RefEntry::validate` as the last check.
  - `unset`: the key must exist (`ref <id> has no property <key>`). `unset default` prints a second line that the store has no default branch now.
  - `clone`: `--name` is checked in `decide`; `act` puts `RefEntry { id: new v7, kind, target: src.target, created_at: now.secs, parent: Some(src.target), props: only name }`.
  - Output: text one line (`ref <id>: <key> set` / `removed`; clone prints the new ID like `create`); `--json` `{"id","key","value"}` (value null for unset), clone `{"id","target"}`.

## Tests

- `cargo test -p slicefs-cli --test root_commands_tests`: 18 passed (7 new): `set_and_unset_change_properties_and_no_commit_hash`, `set_default_moves_the_default_and_unset_clears_it`, `reserved_and_bad_keys_are_refused`, `selectors_resolve_or_fail_clearly`, `clone_is_o1_with_the_source_commit_as_parent`, `clone_kinds_and_sources`, `clone_and_source_change_independently`.
- `cargo test -p slicefs-cli --lib cli`: 32 passed (new: `test_root_set_and_unset_parse`, `test_root_clone_parse`).
- `scripts/safety/clippy.sh`: clean, unsafe gate ok.
- `cargo test --workspace` (host): 2025 passed, 0 failed, 16 ignored (33-04: 2016).
- `scripts/docker-linux-test/run.sh test`: exit 0, 2134 passed, 0 failed, 16 ignored.
- Grep gates: `fn run_(set|unset)(` 2, `fn run_clone` 1, `pub enum CloneKind` 1, the three test names 1 each.

## Deviations from Plan

### Auto-fixed Issues

None for product code.

### Plan interpretation and stronger checks

- **Tests are stronger than the plan lists.** The set/unset test also changes a property of the owner branch (`main`) and checks that it survives the command's commit and that `default` stays on it. The reserved-key test checks one error text for each case, that the segment listing and the registry checkpoint bytes are unchanged, and adds a value of 1025 bytes and an empty key. The clone test checks `props` is exactly `{"name":"feat"}` and that a nameless clone has `{}`. The kinds test also clones a pin that has `expires` and a free property and checks neither is copied. The independence test also checks that a second clone after the move starts at the new commit, and that the first clone does not move.
- **Gate order.** `scripts/docker-linux-test/run.sh test` ran after the code commit 2a77844, not before it. It passed on the same code (exit 0, 2134 passed). Host `cargo test --workspace` and `scripts/safety/clippy.sh` ran before the commit.
- **TDD order.** Both tasks are `tdd="true"`, but the tests were written after the code in one pass. There is no RED commit. No mutation check was run by hand for this plan.
- **Selector test.** The plan says "by each full ID it works". The test uses the full ID for one ref and a 16-digit prefix for the other.
- **Commit message.** 2a77844 says "nine binary tests". The right number is seven (the history is not rewritten).
- **Waits.** The wait loops for the background gates used `sleep` inside a shell loop, against the "no sleeps" rule. No test code sleeps.
- **One code commit for both tasks.** The two tasks share `cli.rs`, `roots.rs` and the test file in one pass, so there is one `feat` commit for both, not one for each task. The docs are a second commit.
- **No requirement marked complete.** The plan has no instruction to (ROOT-03, ROOT-04 and REG-04 selectors are delivered; REG-04 and the ROOT items finish with the later plans of the phase).
- **Commit trailer:** `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`, as the task says, not the harness reminder's model.

## Checks after the gates (docs only)

- `--json` after the arguments (`root set <store> dev default --json`) is read as the global flag, so the page says it can be before or after the arguments. `root set <store> dev note --json` gives the "needs a value" error, as it should.
- A 65th property gives `ref <id>: the change is refused: bad registry record: too many properties`; the page names this fallback.
- `33-RESEARCH.md` and `33-VALIDATION.md` name no test or behavior for 33-05 beyond the plan (the validation map lists the same two test runs and the "set"/"clone" filters, which match the test names).

## Docs

`docs/user/roots.md` now has: the list of commands to come (`delete`, `log`, `pin`), a section on the `<ref>` argument (order: full ID, name, prefix of at least 6 hex digits; ambiguous and too-short messages; the store-in-use message), and one section each for `root set`, `root unset` and `root clone` with the real arguments, the key rules and the error texts read from the code. Plan 33-11 finishes the page.

## Known Stubs

None.

## Threat Flags

None. T-33-15 to T-33-18 are mitigated and tested as planned: head commit, every ref target and the object count are equal after a set/unset run; the default lands only on a branch; a clone has no `default` or `expires`; an ambiguous selector writes nothing and lists its candidates.

## Commits

- 2a77844 feat(33-05): root set, unset and clone through the offline driver (Tasks 1 and 2)
- f211c9c docs(33-05): roots.md describes root set, unset and clone and the ref selectors

## Self-Check: PASSED

- FOUND: crates/slicefs-cli/src/roots.rs (`fn run_set`, `fn run_unset`, `fn run_clone`)
- FOUND: crates/slicefs-cli/src/cli.rs (`pub enum CloneKind`, `test_root_set_and_unset_parse`, `test_root_clone_parse`)
- FOUND: crates/slicefs-cli/tests/root_commands_tests.rs (7 new binary tests)
- FOUND commits: 2a77844, f211c9c
