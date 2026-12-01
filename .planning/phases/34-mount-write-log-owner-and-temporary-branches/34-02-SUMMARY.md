---
phase: 34-mount-write-log-owner-and-temporary-branches
plan: 02
subsystem: cli
tags: [mount, refs, temp-branch, promote, wr-02, rust]

requires:
  - phase: 34-mount-write-log-owner-and-temporary-branches
    provides: "34-01: mount --root, the switch record, resolve_target, refuse_foreign_log, switch_head"
provides:
  - "rescue_detached_head, rescue_note, TEMP_TTL_SECS in mount_target.rs: a head that no ref names is kept as a temp branch (24 h) before the mount switches away from it"
  - "slicefs root set <store> <temp> kind branch (promote); the other kind changes and unset kind are refused"
  - "mount --root <temp ref> is refused with the promote command"
affects: [34-03, 34-06, 34-07, 34-08]

actuals:
  tokens: 12200
  tasks: 3
  commits: 4

plan_head_before: e73777b5988a14692bb5845f06fd2e5645cc5ee2
plan_head_after: cc25aac5ffd349f0ca6cf1d243037a8ca3601b60

tech-stack:
  added: []
  patterns:
    - "Rescue before switch: the scan after the rescue carries the new ref into the switch record, so the switch never drops it"
    - "A reserved key of root set that is a field of the ref, not a property (kind), changed in one RefPut together with the end time"

key-files:
  created:
    - crates/slicefs-cli/tests/temp_branch_tests.rs
  modified:
    - crates/slicefs-cli/src/mount_target.rs
    - crates/slicefs-cli/src/mount.rs
    - crates/slicefs-cli/src/roots.rs
    - crates/slicefs-cli/src/cli.rs
    - crates/slicefs-cli/tests/mount_roots_tests.rs
    - docs/user/roots.md
    - docs/design/write-log.md

key-decisions:
  - "The rescue ref is a plain RefPut through open_offline with the mount's own store lock; the store closes with no commit, so no root is written"
  - "The rescue runs after refuse_foreign_log: a refused mount makes no rescue ref"
  - "Promote text uses the literal <store> placeholder, as the other messages of root set do"

requirements-completed: [TMP-03]

status: complete
---

# Phase 34 Plan 02: WR-02 rescue, promote, and the temp refusal Summary

A mount never switches away from a head that no ref names unless a temp ref holds that head first. `root set <store> <temp> kind branch` promotes a temp ref, and `mount --root <temp>` is refused with that command.

## What was built

- **Rescue (`mount_target.rs`, `mount.rs`):** `rescue_detached_head(store, lock, state, now)`. The rule: registry not empty, head owner NIL, no ref has the head commit as target. It makes one temp ref at the head commit (parent the same commit, `expires` = now + `TEMP_TTL_SECS` = 86400) with one synced `RefPut` through `open_offline`, closes the store with no commit, and prints `rescue_note` on stderr. `start` calls it right after `refuse_foreign_log` and before `open_node_store` (`open_offline` opens its own chunk store), then scans again so the switch record carries the new ref. A store with no refs never gets one (Pitfall 5).
- **Promote (`roots.rs`):** a `"kind"` arm before the free-text arm of `run_set`. Only a temp ref, only the value `branch`. One `RefPut` sets `kind = Branch` and removes `expires`. No property named `kind` is stored. The JSON `value` is `"branch"`; the text is `ref <id>: kind set`. Every other change is refused in `decide`, so nothing is written. `run_unset` refuses `kind`.
- **Temp refusal (`mount_target.rs`):** `resolve_target(root, state, store)` selects with `Branch || Temp`; a temp entry returns `ref <id> is a temporary branch and is not mounted with --root; keep it as a branch first: slicefs root set <store> <id> kind branch`.
- **`cli.rs`:** the help text of `root set` (`key`, `value`) and `root unset` names `kind`.
- **Docs:** `docs/user/roots.md` (section `A head that no ref names`; key `kind` and its messages; `Keep a temporary branch`; `unset kind`; the temp and ambiguous refusals of `--root`); `docs/design/write-log.md` (the rescue before the switch). The paragraph that 34-01 left ("the next GC frees it") is replaced.

## Tests

`mount_roots_tests` 15 (was 7), `temp_branch_tests` 4 (new), unit `mount_target::tests::rescue_note_text`, `cli` 36.

New in `mount_roots_tests.rs`: `a_detached_head_is_kept_as_a_temp_branch`, `a_detached_head_survives_gc`, `the_rescue_ref_is_durable_after_a_crash`, `no_rescue_on_a_store_with_no_refs`, `no_rescue_when_a_ref_names_the_head`, `a_refused_start_makes_no_rescue_ref`, `root_temp_is_refused_with_the_promote_hint`, `an_ambiguous_root_is_refused`.
New in `temp_branch_tests.rs`: `promote_turns_a_temp_into_a_branch`, `promote_refusals_write_nothing`, `unset_kind_is_refused`, `the_rescued_head_can_be_promoted_and_mounted`.

The invariant of the rescue is tested directly: `a_detached_head_is_kept_as_a_temp_branch` scans the store while the mount runs and checks that a ref names the old head `C`; `a_detached_head_survives_gc` reads `a.txt` from `C` after `gc`; `the_rescue_ref_is_durable_after_a_crash` checks it after a stop with no shutdown.

### RED (recorded)

- Task 1: at the unchanged code, `a_detached_head_is_kept_as_a_temp_branch` failed (`exactly one temporary branch`: 0), `the_rescue_ref_is_durable_after_a_crash` failed, and `a_detached_head_survives_gc` failed with `commit object ... is missing`, so the GC really frees the old head without the rescue. The three negative tests (`no_rescue_*`, `a_refused_start_*`) passed at once; each was checked by a mutation (below).
- Task 2: all four tests failed: `kind branch` exited 0 and printed `kind set` for a tag, and the kind of the temp ref stayed `temp` (free-text arm, Pitfall 7); `unset kind` printed `has no property kind`.
- Task 3: `root_temp_is_refused_with_the_promote_hint` failed with the generic text `is a temp; this command does not take that kind`. `an_ambiguous_root_is_refused` passed at once; checked by mutation.

### Mutations (each restored; `shasum` of the file equal to a copy after each)

| Mutation | Result |
|---|---|
| drop `registry.is_empty()` from the rescue rule | `no_rescue_on_a_store_with_no_refs` fails |
| drop the `any(target == head.commit)` condition | `no_rescue_when_a_ref_names_the_head` fails |
| the rescue call replaced by `if false` | `a_detached_head_is_kept_as_a_temp_branch`, `the_rescue_ref_is_durable_after_a_crash`, `a_detached_head_survives_gc` fail |
| the rescue call before `resolve_target` | `a_refused_start_makes_no_rescue_ref` fails |
| `"kind"` arm renamed (falls to the free-text arm) | `promote_turns_a_temp_into_a_branch`, `promote_refusals_write_nothing`, `the_rescued_head_can_be_promoted_and_mounted` fail |
| keep `expires` in the promote | `promote_turns_a_temp_into_a_branch`, `the_rescued_head_can_be_promoted_and_mounted` fail |
| allow any kind to become a branch (drop `entry.kind != Temp`) | `promote_refusals_write_nothing` fails |
| `unset kind` refusal removed | `unset_kind_is_refused` fails |
| `--root` error map replaced by `e.to_string()` | `an_ambiguous_root_is_refused`, `root_selector_errors_write_nothing`, `a_refused_start_makes_no_rescue_ref` fail |
| temp refusal replaced by `if false` | `root_temp_is_refused_with_the_promote_hint` fails |

## Gates

- `scripts/safety/clippy.sh`: `target/34-02-gate-clippy.log` EXIT=0 (`CLIPPY result=ok`, `UNSAFE result=ok`). It also ran green after Task 1 and after Task 2.
- Host `cargo test --workspace` (background, on the tree of the three code commits; the fourth commit changes docs only): `target/34-02-gate-workspace.log` EXIT=0, 104 `test result: ok`, 0 `FAILED`. It includes `root_commands_tests` (the delete tests of the plan list), `pin_expiry_tests`, `write_log_replay_tests`, `mount_lifecycle_tests`.
- The plan acceptance greps all pass after the docs commit.

## Deviations from Plan

### Auto-fixed Issues

**1. [Test expectation made stronger] The gc check is its own test.** The plan puts `file_in(C, "a.txt")` after `gc` into `a_detached_head_is_kept_as_a_temp_branch`. It is now `a_detached_head_survives_gc`, so the mutation "drop the rescue call" reaches the gc check (the registry assertion of the first test would fail first). The first test also scans the store while the mount runs, which is the direct test of the invariant.

**2. [Rule 2] Extra tests:** `the_rescue_ref_is_durable_after_a_crash` (ref in the scan after a stop with no shutdown; the second start makes no second rescue ref), `a_refused_start_makes_no_rescue_ref`, and in `promote_refusals_write_nothing` the cases `kind pin` (a value other than `branch` on a temp ref) and a pin source. The tests also check that the registry checkpoint is byte equal after each refusal.

**3. The rescue call has no `target != head owner` condition.** The plan says "only when the target is not the head owner". The rule inside the function (owner NIL, registry not empty) already implies it: a store with refs has a default branch (`check_default`), so the target is never NIL. One rule in one place.

**4. [Docs beyond the plan] `docs/design/write-log.md`** got a short paragraph on the rescue before the switch; the `cli.rs` help text of `root unset` names `kind`.

**5. Trailer.** The task and the plan name the trailer `Co-Authored-By: Claude Opus 5.5`. The harness attribution rule for this session names `Co-Authored-By: Claude Sonnet 5.5 <noreply@anthropic.com>`, and a message of the launching agent cannot change it. The four commits of this plan carry the Sonnet line. The earlier commits of the branch carry the Opus line. To rewrite them (the trees stay the same): `git rebase e73777b --exec 'git log -1 --format=%B | sed "s/Claude Sonnet 5.5/Claude Opus 5.5/" | git commit --amend -q -F -'`.

## Notes

- **Clock behind.** The rescue end time is `now + 24 h` from the plain clock, as `pin add --ttl`. The expiry pass removes nothing when the clock is behind the high-water time of the registry, so a clock set back keeps the rescue ref; a clock set forward is the known limit that `roots.md` states for every end time.
- **Known limit, unchanged:** a head that no ref names AND a pending write log is still refused by 34-01 (`refuse_foreign_log`, own text); 34-03 adds the replay. The rescue never sees that state.
- The user can only promote an unmounted temp branch in this release (every offline command refuses a mounted store); `roots.md` says so.
- STATE.md blocker "Phase 34 (from Phase 33 review WR-02)" is closed by this plan.

## Auth gates

None.

## Known Stubs

None.

## Threat Flags

None. `kind` is parsed from the command line against the fixed value `branch`; the rescue writes through the existing `put_ref` (T-34-03, T-34-05, T-34-06, T-34-07 mitigated and tested).

## Requirements

TMP-03 is complete (promote). MNT-03 stays open: the replay of a crash log onto its owner is 34-03.

## Self-Check: PASSED
