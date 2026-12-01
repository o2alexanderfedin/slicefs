---
phase: 33-offline-root-and-pin-commands
plan: 08
subsystem: cli
tags: [pins, registry, ttl, gc, protocol-c, root-lock, clap, rust]

requires:
  - phase: 33-offline-root-and-pin-commands
    provides: "33-02: with_offline_store driver, RootLock, read_registry, print_refs; 33-04: Registry::resolve, parse_ttl, ObjectKey::from_hex; 33-06: delete order and is_held in decide; 33-07: roots.md sections"
provides:
  - "slicefs pin add <store> <commit-hash> | --ref <ref> [--name N] [--ttl T]: a pin on a commit, ID printed; --ttl stored as the absolute end time in the expires property"
  - "slicefs pin list <store>: pins only, same text and JSON (schema 1) as root list"
  - "slicefs pin rm <store> <pin>: pins only; root lock tried first; one synced RefDel; lock file removed"
  - "crates/slicefs-cli/tests/pin_expiry_tests.rs: 10 binary tests (33-09 and 33-10 add expiry and mount-lock tests)"
  - "docs/user/roots.md: the Pins sections"
affects: [33-09, 33-10, 33-11]

actuals:
  tokens: 13500
  tasks: 2
  commits: 6

plan_head_before: 47cd09212523cb46f7e22b8982ea927880c3ce6b
plan_head_after: 2eb57f05f8837163bf72e50b9688e741e5494ca2

tech-stack:
  added: []
  patterns:
    - "Every argument refusal (hash text, name, TTL, ref selector, wrong kind, held lock) is in decide, before the store is opened, so the segment files stay as they were; a target refusal comes from put_ref, which writes no record"
    - "A hash is given to put_ref as it is: no shortcut of the command; put_ref reads it as a commit and verifies the closure when no ref or head names it"

key-files:
  created:
    - crates/slicefs-cli/src/pins.rs
    - crates/slicefs-cli/tests/pin_expiry_tests.rs
  modified:
    - crates/slicefs-cli/src/cli.rs
    - crates/slicefs-cli/src/main.rs
    - crates/slicefs-cli/src/lib.rs
    - docs/user/roots.md

key-decisions:
  - "pin rm resolves with the filter k == Pin, so a branch, tag or temp ref gives the WrongKind text; root delete stays the command for any kind"
  - "pin list uses print_refs of root list, so the ID prefix is unique among all refs, not only the pins"
  - "pins.rs needed no change in roots.rs: every item it uses was already pub or pub(crate)"

requirements-completed: []

status: complete
---

# Phase 33 Plan 08: pin add, pin list, pin rm Summary

`slicefs pin add|list|rm` work on an unmounted store. A pin keeps its commit, so its tree and its file bytes, through GC until `pin rm`. A raw hash goes through the protocol C check of `put_ref`. `--ttl` is stored as an absolute end time.

## What was built

- **`cli.rs`:** `Cmd::Pin { cmd: PinCmd }` and `PinCmd::{Add, List, Rm}`. `Add` has `hash` (`required_unless_present = "from_ref"`, `conflicts_with = "from_ref"`), `--ref`, `--name` and `--ttl`; `--ref`, `--name` and `Rm`'s target take hyphen values so the name rules give the error text. Parse test `test_pin_subcommands_parse` (hash form, ref form with all options, hyphen values, `--json pin rm`, and the three clap errors: no pin, neither hash nor `--ref`, both).
- **`pins.rs` (new):** `run_pin`.
  - `add`: `decide` resolves the target (`ObjectKey::from_hex`, or `registry.resolve(sel, |_| true)`), checks the name (`validate_name`), and turns `--ttl` into `now.secs + parse_ttl(..)` (checked add). `act` makes the ID (`RefId::new_v7`) and calls `put_ref` with kind `Pin`, no parent, and the props `name` and `expires` (decimal text). Output: the ID, or `{"id","target","expires_at"}`.
  - `list`: `read_registry`, then `print_refs` with the filter `kind == Pin` (no lock).
  - `rm`: `decide` resolves with `|k| k == Pin` and refuses a held lock (`RootLock::is_held`, no write); `act` takes `RootLock::try_acquire`, `del_ref`, then `lock.remove()`. Output `removed pin <id>; commit <66 hex>` or `{"removed","commit"}`.
- **`main.rs`, `lib.rs`:** the `Cmd::Pin` arm ("slicefs pin error: ...", JSON error object with `--json`) and `pub mod pins;`.
- **`roots.rs`:** no change.

## Tests

- `cargo test -p slicefs-cli --test pin_expiry_tests`: 10 passed. `cargo test -p slicefs-cli --lib cli`: 35 passed (1 new).
  - Task 1: `a_pin_keeps_its_commit_through_gc`, `pin_list_shows_pins_only`, `pin_rm_then_gc_frees_the_pinned_data`, `pin_rm_takes_pins_only`, `a_pin_is_a_clone_source`.
  - Task 2: `pin_add_takes_a_full_commit_hash`, `pin_add_refuses_bad_targets_and_writes_nothing`, `pin_ttl_is_an_absolute_expiry`, `pin_names_follow_reg04`.
  - Extra: `pin_rm_refuses_a_held_pin` (a held root lock: exit 1, text `ref <id> is mounted; unmount it first`, segment listing and registry unchanged, lock file stays; after the holder is dropped the rm works).
- `scripts/safety/clippy.sh`: clean, unsafe gate ok.
- `cargo test --workspace` (host): 2053 passed before the extra test, and 2054 passed, 0 failed, 16 ignored on the final tree (33-07: 2043; +11 = 10 binary + 1 parse).
- `scripts/docker-linux-test/run.sh test`: exit 0, 2162 passed (before the extra test) and 2163 passed (on the final tree), 0 failed, 16 ignored (33-07: 2152).

### TDD

The `cli.rs` parse test and the five Task 1 binary tests were written first. The binary needed an arm for `Cmd::Pin` to build, so `pins.rs` was first a stub that returns "not implemented": all five tests failed with that text (RED). Then the code; all five passed. The Task 2 tests passed at once on the Task 1 code (it holds the hash and TTL paths, as the plan lays it out), so mutations are the RED check.

### Mutation checks (each restored; the tree holds none)

| Mutation | Result |
|----------|--------|
| `pin rm` resolves with `\|_\| true` | `pin_rm_takes_pins_only` fails (on `dev`, a non-default branch) |
| `pin list` filter `\|_\| true` | `pin_list_shows_pins_only` fails |
| keep the lock file (`drop(lock)` for `lock.remove()`) | `pin_rm_then_gc_frees_the_pinned_data` fails |
| make the pin of kind tag | 3 tests fail (kind, list, rm) |
| store the TTL as a duration (`Some(secs)`) | `pin_ttl_is_an_absolute_expiry` fails |
| drop the name check | `pin_names_follow_reg04` fails |
| ignore `--ttl` | `pin_ttl_is_an_absolute_expiry` fails |
| drop the `is_held` check in `decide` of `pin rm` | `pin_rm_refuses_a_held_pin` fails (the empty segment that the open makes changes the listing) |
| drop `conflicts_with` of the hash; drop `required_unless_present` | `test_pin_subcommands_parse` fails for each |
| a lenient hash parse (a no-op edit that I wrote by mistake) | not caught, and not a real change; the hash rules are tested in `slicefs-traits` (`key` unit tests of 33-04) and in the "65 digits", "non-hex" and "64 digits" cases of the binary test |

## Deviations from Plan

### Auto-fixed Issues

None for product code.

### Plan expectations corrected

- **"the segment listing is unchanged after each" does not hold for the two `put_ref` refusals** (the key of a tree, and an absent key). `open_offline` makes a new write-log segment before `act` runs, and the refusal leaves it: measured with the binary, a refused `pin add` of an absent key adds a 16 byte `segment-000002.seg` (header only). The refusal has to stay in `put_ref`: only it has the pin ID and name that the plan's truth requires in the message, and the 33-06 summary found the same for `root delete`. The test now splits the assertion:
  - The four `decide` refusals (65, 64 and 0 digits, a non-hex char; plus the TTL and name refusals in the other tests) keep "the segment listing is unchanged".
  - The two `put_ref` refusals assert the stronger true facts: the registry checkpoint bytes, the head commit, the number of `RefPut`/`RefDel` records in all segments and the object count are unchanged; any new segment holds no record; the text holds "not a commit", the pin name `(name)` and the full key.
  - `docs/user/roots.md` says this (a target refusal can leave one new segment with no record; the next commit removes it).
- **`pin_rm_takes_pins_only` uses a non-default branch, a tag and `main`.** The plan used `main` only. `main` is the owner and the default, so `del_ref` refuses it even when the kind filter is missing: that test would not catch a wrong filter. The new `dev` case fails on the mutation above.
- **`--ttl -5s` is refused by the option parser (exit 2), not by `parse_ttl`.** The plan's arg shape has no `allow_hyphen_values` on `--ttl`, and the plan's list of bad TTLs (`0s`, `5x`, `3651d`) is a subset. The test checks the exit code 2 and no change for `-5s`, and uses `+5s` for the "digits only" reason. Eight bad TTL texts are tested, and each reason text is read from the real output into the doc.
- **The raw-hash test keeps the order the plan needs.** The old commit is taken, the owner branch moves on, no GC runs; then the first `pin add <hash>` is the only add on the closure verify path (no ref names the commit). The upper-case add is "named" by the first pin and walks nothing. A GC then proves the pin holds `a.bin` whole.
- **`pin add --json` and `pin rm` output, the lock file, `pin list` text/JSON equal to `root list --kind pin`** are asserted (the plan lists less).

### Not tested

- The `GcRunning` and `GcChangedDuringVerify` messages. No binary state reaches them (the command holds the offline store lock, which a GC needs). `put_ref` is tested with them in `metadata` (`ref_race_tests`, Phase 32). The texts in `roots.md` are copied from `RefChangeError` in `crates/metadata/src/store.rs` and the page says that they come from the code.
- The `RootLock::try_acquire` in `act` of `pin rm` (as for `root delete`, 33-06): a test cannot start a holder between `decide` and `act`, so removing it is not caught. The `is_held` refusal in `decide` is tested (`pin_rm_refuses_a_held_pin`, added after the plan's list).

## Docs

`docs/user/roots.md`:
- The opening line now says the page has the `root` and the `pin` commands, and that the removal of an ended pin comes later (33-09).
- The `<ref>` section lists `pin add --ref` (any kind), says `pin rm` takes pins only, and names `pin add` and `pin rm` with the commands that need an unmounted store.
- The `root log` JSON line no longer says "a later release can use the full hash"; it points to `pin add`.
- New sections: Pins; `pin add` (arguments, `--ttl` units `s m h d w`, lower case, digits only, more than zero, at most 3650 days, the absolute end time and the `expires` property, how the target is checked, a table of errors with exact texts including `GcRunning` and `GcChangedDuringVerify` with the retry hints, a table of the six TTL reasons, what a refused command leaves); `pin list` (a real sample line); `pin rm` (output, JSON, the wrong-kind text, the lock).
- The first row of the `pin add` error table is a double-backtick span, so the inner backticks show. Every text was read from the code and from the output of the binary on a seeded store; the two GC messages are from `store.rs` and are marked as such. The new text has no "-ing" verb form outside the quoted program messages ("is running", "during").

## Known Stubs

None.

## Threat Flags

None. T-33-25 to T-33-27 are mitigated and tested as planned (`put_ref` reads the target as a commit and verifies a raw hash; the end time is absolute; `pin rm` takes pins only). T-33-28 (the raw-hash verify is O(state)) is accepted: the doc says it takes more time on a large store; the measure is plan 33-11.

## Commits

- 9a6c5f8 feat(33-08): pin add, list and rm: a pin keeps its commit through GC (Task 1: cli, main, lib, pins.rs, five tests)
- 7913396 test(33-08): pin add by hash and --ttl: bad targets, absolute expiry, REG-04 names write nothing (Task 2)
- 54794ba docs(33-08): roots.md describes pin add, pin list and pin rm
- 86481e8 test(33-08): pin rm refuses a pin whose root lock is held and writes nothing
- 6cb39c1 docs(33-08): complete pin add, list and rm plan (first metadata commit: SUMMARY, STATE, ROADMAP)
- 2eb57f0 docs(33-08): roots.md pin add: fix a code span and two idioms (the first row of the error table had a broken code span; two idioms replaced)

The gates (clippy, host workspace, Docker) ran once on the tree of the first three commits, as in 33-07, and the commits were then made in this order. The fourth commit adds one test only; clippy, the test file and Docker ran before it, and the host workspace ran on the final tree. The measured `commits: 6` counts the first metadata commit (6cb39c1) and the docs fix; this SUMMARY, committed again after the count, is the seventh. All commits end with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`, as the task says, not the harness reminder's model. No requirement is marked complete: the plan does not say to, and PIN-01 and MNT-02 finish with 33-09 to 33-11.

## Self-Check: PASSED

- FOUND: `crates/slicefs-cli/src/pins.rs` (`pub fn run_pin` 1), `crates/slicefs-cli/tests/pin_expiry_tests.rs` (`fn a_pin_keeps_its_commit_through_gc` 1, `fn pin_add_refuses_bad_targets_and_writes_nothing` 1); `lib.rs` has `pub mod pins;`; `main.rs` has `Cmd::Pin`; `cli.rs` has `pub enum PinCmd`.
- FOUND commits: 9a6c5f8, 7913396, 54794ba, 86481e8, 6cb39c1, 2eb57f0 on `feat/phase-33-root-commands`.
