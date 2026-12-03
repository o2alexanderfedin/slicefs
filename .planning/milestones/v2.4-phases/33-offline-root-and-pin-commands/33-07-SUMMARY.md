---
phase: 33-offline-root-and-pin-commands
plan: 07
subsystem: cli
tags: [roots, registry, log, commit-chain, pruned-parent, streaming, rust]

requires:
  - phase: 33-offline-root-and-pin-commands
    provides: "33-02: read_registry (no lock), utc, printable; 33-04: Registry::resolve; 33-05/06: root set, unset, clone, delete and the binary test helpers"
provides:
  - "slicefs root log <store> <ref>: the first-parent chain, newest first, ending with (pruned) at the first parent that is not in the store"
  - "walk_log / LogItem / run_log in roots.rs: contains before read_commit, so a damaged parent is an error and never (pruned)"
  - "--json: one streamed object with full 66 hex digit hashes (schema, ref, commits, pruned)"
affects: [33-08, 33-09, 33-10, 33-11]

actuals:
  tokens: 9000
  tasks: 2
  commits: 3

plan_head_before: 5400f8cf04be1610c6f38530e926fcee983495d3
plan_head_after: 11a6108d8cbbc7b5258248101ab5760e74079e13

tech-stack:
  added: []
  patterns:
    - "A walk over a content-addressed chain keeps only the next key: no visited set, no list of commits; output is written as each commit is read"
    - "Ask the store if an object is there before the read, because read_commit maps every chunk store error to Missing"

key-files:
  created: []
  modified:
    - crates/slicefs-cli/src/roots.rs
    - crates/slicefs-cli/src/cli.rs
    - crates/slicefs-cli/tests/root_commands_tests.rs
    - docs/user/roots.md

key-decisions:
  - "Text line: hex digits 2..14 of the hash, UTC time, first 8 hex digits of the node, message or -, separated by two spaces; stop line is (pruned) and the short hash"
  - "--json writes the object head with the first commit, so an error before any commit (bad selector, absent target) leaves stdout empty"

requirements-completed: []

status: complete
---

# Phase 33 Plan 07: root log Summary

`slicefs root log <store> <ref>` prints the first-parent chain of a ref in constant memory. It ends at the first parent that a GC freed, with a `(pruned)` line, and it treats a parent that is in the store but does not read as an error.

## What was built

- **`cli.rs`:** `RootCmd::Log { store, target }` (`target` takes hyphen values). Parse test `test_root_log_parse` (text form, `--json` form, missing ref is an error).
- **`roots.rs`:**
  - `LogItem { Commit, Pruned }` and `walk_log(start, contains, read, emit)`. For each key it asks `contains` first. Absent at the start: error "the target commit {hex} is not in the store; run slicefs scrub". Absent later: emit `Pruned` and end. Present but `read` fails: error "commit {hex} is in the store but does not read: {e}". It follows `parents.first()` only. It keeps one key; no visited set, no list.
  - `run_log`: `read_registry` (no lock), `Registry::resolve` over all kinds, `content::open_read_only`, `contains` through `ChunkStore::contains`, `read_commit` through one `NodeReader`. Text and JSON are written to a locked stdout as each commit is read.
  - Wired into `run_root`.
- **`docs/user/roots.md`:** new section `root log` (arguments, text columns, a sample line, `(pruned)`, the two store errors, JSON shape from real output, no lock, bounded memory). The line about later commands now names only `pin`. The `<ref>` section lists `root log` and says that `root log` changes nothing. The `TARGET` and `PARENT` columns of `root list` said "first 12 hex digits"; the code prints digits 3 to 14 (the first 2 digits are the tag), so the text now says that.

## Tests

- `cargo test -p slicefs-cli --lib roots`: 4 passed (new: `walk_log_tells_pruned_from_unreadable`); `--lib cli`: parse test passes.
- `cargo test -p slicefs-cli --test root_commands_tests`: 33 passed (5 new): `log_lists_the_chain_newest_first`, `log_stops_at_a_pruned_parent`, `log_of_a_new_branch_has_one_commit`, `log_runs_while_the_store_is_in_use`, `log_errors_print_nothing_on_stdout`.
- `scripts/safety/clippy.sh`: clean, unsafe gate ok.
- `cargo test --workspace` (host, before the commits): 2043 passed, 0 failed, 16 ignored (33-06: 2031).
- `scripts/docker-linux-test/run.sh test`: exit 0, 2152 passed, 0 failed, 16 ignored.

### Mutation checks (each restored; the tree holds no mutation)

| Mutation | Result |
|----------|--------|
| a read error becomes `Pruned` in `walk_log` | `walk_log_tells_pruned_from_unreadable` fails |
| follow `parents.last()` | the same unit test fails |
| an absent start becomes `Pruned` | the same unit test fails |
| `contains` always true in `run_log` | `log_stops_at_a_pruned_parent` fails |
| `pruned` always `null` in JSON | `log_stops_at_a_pruned_parent` fails |
| drop the `(pruned)` line | `log_stops_at_a_pruned_parent` fails |
| short hash digits 0..12 instead of 2..14 | 4 binary tests fail |

## Deviations from Plan

### Auto-fixed Issues

None for product code.

### Plan interpretation and stronger checks

- **TDD order.** The unit test and the parse test were written first and failed to compile (no `LogItem`, `walk_log`, `RootCmd::Log`). The binary tests of Task 2 passed at once because Task 1 already holds `run_log`, as the plan lays it out; the mutation table above is the RED check for them.
- **JSON head is lazy (not in the plan).** The plan prints `{"schema":1,"ref":...,"commits":[` first. A bad selector or an absent target would then leave a partial object on stdout. The head is now written with the first commit; the start check runs before any output, so those errors leave stdout empty (test `log_errors_print_nothing_on_stdout`). An error in the middle of a chain still leaves a partial object and exit 1. This is written in the doc.
- **Two plan expectations made stronger.** `log_lists_the_chain_newest_first` also checks the four text columns (short hash, 20 char UTC time, 8 hex node, non-empty message) and `ref`, `node`, `time`, `message` in JSON. `log_stops_at_a_pruned_parent` checks with `ChunkStore::contains` that commit 1 is in the store before the GC and gone after it, so the test cannot pass for a wrong reason.
- **Not tested through the binary:** an absent target and a damaged parent. The store cannot be built with a ref target that is gone (`put_ref` refuses it and the GC keeps every target), and a damaged parent needs a corrupt pack. The unit test holds both with fake `contains` and `read` closures.
- **Doc fix outside the plan:** the `TARGET` and `PARENT` column text of `root list` (see above), so that the page matches the code.
- **Commits.** Three commits, not two: code and unit tests, binary tests, docs. The gates ran once on the whole result.
- **No requirement marked complete.** The plan does not say to.
- **Commit trailer:** `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`, as the task says.

## Known Stubs

None.

## Threat Flags

None. `root log` reads the registry and commit objects only and opens no new input path.

## Self-Check: PASSED

- `crates/slicefs-cli/src/roots.rs` holds `fn walk_log` (1) and `fn walk_log_tells_pruned_from_unreadable` (1); `cli.rs` holds `fn test_root_log_parse` (1); the test file holds `fn log_stops_at_a_pruned_parent` (1) and `fn log_lists_the_chain_newest_first` (1).
- Commits 5d6ead3, f1311db and 11a6108 are on `feat/phase-33-root-commands`.
