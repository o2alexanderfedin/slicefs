---
phase: 34-mount-write-log-owner-and-temporary-branches
plan: 06
subsystem: cli
tags: [mount, temp-branch, refs, protocol-c, rust]

requires:
  - phase: 34-mount-write-log-owner-and-temporary-branches
    provides: "34-01: resolve_target, switch_head; 34-02: rescue_detached_head; 34-03: recover_pending_log; 34-05: Target::is_writable, Target::line"
provides:
  - "`slicefs mount <mp> --store S --commit <hash> --temp`: a new ref of kind `temp` at the commit (parent = the commit, no `expires`, not the default), made with `put_ref` under the mount's store lock, then switched to as the owner before the first request"
  - "`make_temp_ref` (mount_target.rs); `StartArgs.commit`, `StartArgs.temp`; clap `--commit` (requires --temp, conflicts with --root) and `--temp` (requires --commit)"
  - "Refusals with no ref record: a bad hash text, a key that is not a commit, a key of no object, a store with no refs, a store with no default branch, a ro_compat store, and every bad flag mix"
affects: [34-07, 34-08]

actuals:
  tokens: 9700
  tasks: 2
  commits: 1

plan_head_before: ad9ac8faad8b497d495128660d30ef4c570c36ad
plan_head_after: dd564f488b8980d6c0b25a956a852c066d948360

tech-stack:
  added: []
  patterns:
    - "A temp target starts as a `Target` with `RefId::NIL` and kind `Temp`; `make_temp_ref` fills in the ID after the rescue, then the start scans again, so the switch record carries the registry with the new ref"

key-files:
  created: []
  modified:
    - crates/slicefs-cli/src/cli.rs
    - crates/slicefs-cli/src/main.rs
    - crates/slicefs-cli/src/mount.rs
    - crates/slicefs-cli/src/mount_target.rs
    - crates/slicefs-cli/tests/temp_branch_tests.rs
    - docs/user/roots.md
    - docs/user/limits.md
    - docs/design/write-log.md
    - docs/design/store-format.md

key-decisions:
  - "The library also refuses `temp` without `commit` (`--temp needs --commit`), not only the two mixes that the plan lists: a silent ignore would mount the default branch writable"
  - "The `--temp` help text does not say what a clean unmount does: that is not true until 34-07; 34-07 adds it"
  - "A temp mount whose commit check refuses can leave the WR-02 rescue ref of a detached head (the rescue runs first, by plan order); the doc says so"

requirements-completed: []

status: complete
---

# Phase 34 Plan 06: `mount --commit <hash> --temp` Summary

`slicefs mount <mp> --store S --commit <hash> --temp` mounts a past commit writable. The mount makes a new ref of kind `temp` at the commit with `put_ref` (protocol C) under its own store lock. Then the switch record makes that ref the owner before the first request, so writes move only the temp ref. Bad hashes, bad flag mixes and stores that have no default branch to return to are refused, and no ref record is written. The clean-unmount removal and the final hash come in 34-07. The TTL of a temp ref that a crash left comes in 34-08.

## What was built

- **`cli.rs`:** `--commit HASH` (`requires = "temp"`, `conflicts_with = "root"`) and `--temp` (`requires = "commit"`), with `test_mount_commit_temp_parse`.
- **`main.rs`, `run_mount`:** pass `commit` and `temp` to `StartArgs { commit, temp }`.
- **`mount.rs` `start`:**
  - Before any lock: `--temp needs --commit`, `--commit needs --temp`, and `--commit and --root cannot be used together`. The hash parse (`ObjectKey::from_hex`) gives `{h} is not a commit hash: a commit hash is 66 hex digits; slicefs root log --json shows full hashes`. After the header check: `a temporary branch needs a store that this release can write`.
  - Under the lock, after `check_default` and before the recovery: a store with no refs is refused (`the store at {store} has no refs, so a temporary branch has no default branch to return to; make a branch first with: slicefs root create {store} --name <name>, then: slicefs root set {store} <name> default`).
  - After the recovery, the target is a `Target { id: NIL, kind: Temp, commit }`. `resolve_target` is not called. The writable path runs the rescue (on the scan without the temp ref), then `make_temp_ref`, then a new scan, then the switch and `open_at_head` as for a branch. `Ref: <id> (-), temp, writable.` is printed.
- **`mount_target.rs`:** `make_temp_ref(store, lock, state, commit, now)` calls `open_offline`, then `put_ref(RefEntry { kind: Temp, target: commit, parent: Some(commit), props: {} })`, then `abort()` in both cases. It returns the error of `put_ref` as it is. Its doc covers protocol C, Pitfall 9 (no GC: exclusive lock, the online GC starts last), Pitfall 4 (a crash between the put and the switch) and the safety of a commit that is not the head.
- `Started` gets no `temp` field (34-07 adds it with its reader).

## Tests

`temp_branch_tests.rs` (10 tests, was 4): `temp_mount_writes_to_a_new_temp_branch`, `a_temp_mount_writes_its_switch_first`, `a_temp_mount_of_a_detached_head_keeps_the_rescue_ref` (added), `temp_refusals_write_nothing`, `a_temp_mount_on_a_store_with_no_refs_is_refused`, `a_temp_mount_needs_a_default_branch`. `mount::tests::ro_compat_refuses_a_temp_mount`. `cli::tests::test_mount_commit_temp_parse`.

### RED (recorded)

- Compile RED: `error[E0560]: struct StartArgs has no field named commit` (and `temp`, and two `E0609`).
- Then, with the fields and the flags in place but no start logic: `temp_mount_writes_to_a_new_temp_branch` failed at `one temp ref`, and `a_temp_mount_writes_its_switch_first` failed at the temp-ref list. The other 4 tests passed.
- The Task 2 tests passed at once after Task 1, as the plan expected. Each one is checked with a mutation (below).

### Mutations (each restored from a scratchpad copy and checked with `cmp`)

| Mutation | Result |
|---|---|
| `parent: None` in `make_temp_ref` | `temp_mount_writes_to_a_new_temp_branch`: `target and parent are the commit` |
| No switch for a temp target | `a_temp_mount_writes_its_switch_first` (temp-ref list) and `temp_mount_writes_to_a_new_temp_branch`: `the temp ref owns the mount` |
| No new scan after `make_temp_ref` (stale registry in the switch record) | both tracer tests: `the owner ref <id> is not in the registry` |
| `make_temp_ref` before the rescue | `a_temp_mount_of_a_detached_head_keeps_the_rescue_ref`: `the rescue ref and the temp ref of the mount` |
| No `requires = "temp"` on `--commit` | `test_mount_commit_temp_parse` fails |
| No ro_compat check | `ro_compat_refuses_a_temp_mount`: the mount starts (`must be refused`) |
| No check for a store with no refs | `a_temp_mount_on_a_store_with_no_refs_is_refused`: the mount starts |
| `--commit` without `--temp` accepted | `temp_refusals_write_nothing`: the mount starts |
| `--commit` with `--root` accepted | `temp_refusals_write_nothing`: the mount starts |
| `put_ref` refusal ignored in `make_temp_ref` | `temp_refusals_write_nothing`: the text has no `not a commit` |
| `check_default` skipped for a temp mount | `a_temp_mount_needs_a_default_branch`: the mount starts |
| A bad hash text gives no temp mount (`None`) | `temp_refusals_write_nothing`: the mount starts |
| `--temp` without `--commit` accepted | `temp_refusals_write_nothing`: the mount starts |

## Gates

Run once on the final tree, before the commit:

- `scripts/safety/clippy.sh`: `target/34-06-gate-clippy.log`, `EXIT=0` (`CLIPPY ... result=ok`, `UNSAFE ... result=ok`).
- Host `cargo test --workspace`: `target/34-06-gate-workspace.log`, `EXIT=0`, 104 `test result: ok`, 0 `FAILED`.
- Quick checks: `--test temp_branch_tests` (10 passed), `--lib cli` (37 passed), `--lib mount::tests::ro_compat` (5 passed), `grep -q -- '--commit <hash> --temp' docs/user/roots.md`.
- Acceptance greps: `fn make_temp_ref` 1; `requires = "temp"` (not in comments) 1; `fn temp_mount_writes_to_a_new_temp_branch` 1; `fn test_mount_commit_temp_parse` 1; `fn temp_refusals_write_nothing` 1; `## Temporary branches` 1; `fn a_temp_mount_on_a_store_with_no_refs_is_refused` 1; `has no refs` in roots.md 4.
- Docker was not run for this plan (the plan gate is clippy and host tests; the PR runs Linux Docker and macOS CI). No mount on the host.

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 2 - Guard] The library refuses `temp` without `commit`** (`--temp needs --commit`). The plan lists two library guards. With only those two, `StartArgs { temp: true, commit: None }` would mount the default branch writable with no message. Clap refuses the same mix. `temp_refusals_write_nothing` covers it.

**2. [Test added] `a_temp_mount_of_a_detached_head_keeps_the_rescue_ref`.** The order "rescue, then temp ref" had no test. If `<hash>` is a detached head, a temp ref made first would hide the head from the rescue rule. The mutation that swaps the order fails this test.

**3. [Docs] The `--temp` help text leaves out the clean-unmount clause** of the plan ("a clean unmount removes it and prints its final commit"). That is not true until 34-07. The help now says "With --commit: make a temporary branch at the commit and mount it writable." **34-07 must add the unmount clause to the `--temp` doc in `cli.rs`.**

**4. [Docs] `roots.md` "At the unmount" tells what happens in this version.** An unmount keeps the temp ref as the head owner with no end time, and `root set ... kind branch` or `root delete` handles it. The plan said to point to the next part of the section. A pointer to text that does not exist yet would be false, so the subsection says what is true now. **34-07 replaces this subsection.**

**5. [Docs] A refused temp mount can leave the WR-02 rescue ref.** The plan order puts the rescue before `make_temp_ref`. So when the commit check refuses on a store with a detached head, the rescue ref stays (24 h end time). `roots.md` said "A mount that is refused makes no such branch". It now names this exception.

**6. [Rule 2 - Docs beyond the file list]** `docs/user/limits.md` (a mount opens a ref, the default branch, or a new temporary branch), `docs/design/write-log.md` (the `make_temp_ref` paragraph, step 6 in the order of a mount start, the steps renumbered, the temp tests named), and `docs/design/store-format.md` (the ro_compat refusal of `--commit --temp`). `README.md` is still true, so it did not change.

**7. Commits.** One commit for both tasks, not one for each task. Both tasks change the same function in `mount.rs` and the same test file, and the user rule is to commit only on a green gate, which runs once on the final tree. The docs are in the same commit as the code.

**8. Requirements.** TMP-01 is not marked complete: 34-07 and 34-08 list it too.

## Doc changes

- `docs/user/roots.md`: the mount section points to `--commit <hash> --temp` and gives the `Ref:` line of a temp mount. There is a new section `## Temporary branches` with the command, the hash rule, the check (a link to "How the target is checked"), the ref record, the switch, the rescue, the flag rules, a table of the refusal texts, the commands for a store with no refs, and "At the unmount" (for now). "A head that no ref names" names the exception for a refused temp mount. "Keep a temporary branch" says that the temp ref of a temp mount has no end time.
- `docs/user/limits.md`, `docs/design/write-log.md`, `docs/design/store-format.md`: see deviation 6.

## Notes

- **Memory:** no whole file or map in RAM. The closure check of protocol C is the existing `put_ref` path. The registry is cloned as before.
- **Store format:** no change, no migration.

## Auth gates

None.

## Known Stubs

None. The interim unmount behavior (the temp ref stays) is planned work of 34-07, not a stub.

## Threat Flags

None. T-34-15 (bad hash, a hash that is not a commit) and T-34-24 (a store with no refs) are mitigated and tested. T-34-16 (GC during the check) is mitigated by the order (exclusive lock, online GC last). T-34-17 is transferred to 34-08 as planned.

## Self-Check: PASSED

The nine changed files exist, the commit `dd564f4` is an ancestor of HEAD and carries one Opus trailer (checked with `git log -1 --format=%B`), and the acceptance greps give the expected counts.
