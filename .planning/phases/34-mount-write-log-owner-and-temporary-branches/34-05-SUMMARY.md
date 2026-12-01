---
phase: 34-mount-write-log-owner-and-temporary-branches
plan: 05
subsystem: cli
tags: [mount, tag, pin, read-only, refs, ro-compat, rust]

requires:
  - phase: 34-mount-write-log-owner-and-temporary-branches
    provides: "34-01: resolve_target, switch record; 34-03: recover_pending_log; 34-04: EROFS guards"
provides:
  - "A tag or a pin mounts read-only on a store that this release can write: no switch, no write log, no thread, read-only chunk store, EROFS, `RO` option"
  - "`--root <ref>` on a store with an unknown ro_compat flag: that ref's commit, read-only; without `--root` the default branch"
  - "Target::is_writable, Target::line(writable), load_read_only_at, load_store_read_only_at"
affects: [34-06, 34-07, 34-08]

actuals:
  tokens: 21000
  tasks: 3
  commits: 2

plan_head_before: e535567fecc6f439c036d9252201552335f17609
plan_head_after: 164ffd0fae978a29000ad7f92e93d0297fe3796e

tech-stack:
  added: []
  patterns:
    - "The mode of the mount (`mount_writable`) is separate from the mode of the store (the header access): a store that can be written may mount a tag read-only under the exclusive locks of a writable mount"
    - "One read-only loader (`load_read_only_at`) for the tag mount and the ro_compat mount; the tree comes from the target commit, and the head root is used when the target is the head commit (keeps the order of the old head load: tree first, so M19 comes before `check_head`)"

key-files:
  created: []
  modified:
    - crates/slicefs-cli/src/mount.rs
    - crates/slicefs-cli/src/mount_target.rs
    - crates/slicefs-cli/src/cli.rs
    - crates/slicefs-cli/src/header.rs
    - crates/slicefs-cli/tests/mount_roots_tests.rs
    - docs/user/roots.md
    - docs/user/limits.md
    - docs/design/limits.md
    - docs/design/store-format.md
    - docs/design/write-log.md
    - README.md

key-decisions:
  - "A tag or pin mount keeps `mount.lock` and the exclusive store lock for its whole life (planner decision in the plan): both are taken before the target is known, and the recovery may write"
  - "No `store_writable` variable: the store mode is the match arm of the header access, so a variable would have no reader"
  - "A ro_compat mount without `--root` opens the default branch (resolve_target), not the head; with a head that another branch owns these differ"
  - "`--hash` on a tag or pin mount is recorded as on a writable mount (`select_hash`); the recovery records it first when it runs"

requirements-completed: []

status: complete
---

# Phase 34 Plan 05: Tag and pin mounts read-only, `--root` on ro_compat stores Summary

`mount --root <tag>` and `mount --root <pin>` mount the commit of the ref read-only. The head stays with its owner, no write log or switch record is made, no thread starts, and every change gives `EROFS`. A crash log is replayed onto its own ref and committed first. A store with an unknown ro_compat flag now takes `--root` too.

## What was built

- **`mount_target.rs`:** `resolve_target` accepts every kind (a temp ref keeps its promote hint). `Target::is_writable()` is false for a tag and a pin. `Target::line(writable)` prints `Ref: <id> (<name>), <kind>, writable.` or `read-only.`.
- **`mount.rs` `start`:** the writable-store arm runs the locks, the scan, `check_default`, the recovery and `resolve_target` for every target. For a branch it is the old path (rescue, node store, switch, `open_at_head`). For a tag or a pin it records `--hash`, then calls `load_read_only_at`: a read-only chunk store, `check_head`, the tree of the target commit, `attach_refs` with the tag as owner, no write log. `mount_writable` drives the ref lock kind (`try_acquire_existing(.., true)` when false), the `RO` option, `set_read_only`, the chunk store line, the expiry pass, the flusher, the online GC and the commit timer.
- **ro_compat arm:** `load_store_read_only_at` (the refusals for `mount.lock` and a pending log, `check_default`, `resolve_target`, `load_read_only_at`). `load_store_read_only` and `load_store_read_only_with` stay for their callers and share `scan_read_only` and `load_read_only_at` (head target).
- **Removed:** `header::msg_ro_root` (message M21) and its row in `store-format.md`. The check in `start` is gone.
- **`cli.rs`:** the `--root` doc names the three kinds. No `--read-only` flag.

## Tests

- `mount_roots_tests`: 26 (was 22 after 34-03/34-04 plus the new ones): `a_tag_mounts_read_only`, `a_pin_mounts_read_only`, `a_tag_mount_replays_a_crash_log_first`, `a_tag_mount_takes_an_existing_ref_lock_shared`. `root_selector_errors_write_nothing` now uses `nosuch` and a hex prefix that no ref has, not a tag.
- `mount::tests`: `a_tag_mount_starts_no_thread` (also compares the store tree around the mount, with a `gc-tmp/bait` file that a writable chunk store would remove), `ro_compat_mount_of_a_named_ref` (tag tree, default branch, temp refusal, `mount.lock` refusal text), `plant_ref` helper. `ro_compat_refuses_root` is replaced by `ro_compat_mount_of_a_named_ref`.

### RED (recorded)

At the unchanged code the three integration tests failed at `start --root v1`: `cannot mount v1: ref ... is a tag; this command does not take that kind`. The two unit tests and `a_tag_mount_replays_a_crash_log_first` passed at once or after Task 1 and are checked with mutations.

### Mutations (each restored; the file equals a snapshot after each)

| Mutation | Result (assertion that fired) |
|---|---|
| Flusher started for every mount | `a_tag_mount_starts_no_thread`: `no flusher` |
| Online GC started for every mount | `a_tag_mount_starts_no_thread`: `no online GC` |
| Commit timer started for every mount | `a_tag_mount_starts_no_thread`: `no commit timer` |
| Switch record written also for a tag (the node store and `switch_head` added to the tag path) | `a_tag_mounts_read_only`: `nothing was written` and `no switch: the head owner stays main`; `a_pin_mounts_read_only` fails too |
| `mount_writable` forced true after resolve | `a_tag_mounts_read_only` and `a_pin_mounts_read_only` fail |
| Ref lock exclusive for a tag | `a_tag_mounts_read_only`: `no lock file, so no lock`; `a_tag_mount_takes_an_existing_ref_lock_shared`: `the mount holds the lock of the tag shared` |
| `RO` option decided by the store access | `a_tag_mounts_read_only`: `a tag mount has the RO option` |
| Chunk store opened for write (`store_io`) in `load_read_only_at` | first run PASSED (the fixture planting had removed `gc-tmp/bait` before the tree was taken); after the fix `a_tag_mount_starts_no_thread` fails: `the tag mount changed the store tree: - gc-tmp/ - gc-tmp/bait` |
| Recovery skipped when `--root` is `v1` | `a_tag_mount_replays_a_crash_log_first`: the start is refused with the old foreign-log guard text |
| ro_compat arm passes `None` for `--root` | `ro_compat_mount_of_a_named_ref`: `the tag has no extra` |

## Gates

Run on the final code tree (the docs were final too), before the two commits:

- `scripts/safety/clippy.sh`: `target/34-05-gate-clippy.log`, EXIT=0.
- Host `cargo test --workspace`: `target/34-05-gate-workspace.log`, EXIT=0, 104 `test result: ok`, 0 `FAILED`.
- `scripts/docker-linux-test/run.sh test`: `target/34-05-gate-docker.log`, EXIT=0, 105 `test result: ok`, 0 `FAILED`.

Two earlier gate runs were stopped or failed and are not the final result:

- The first run found `store_header_tests::an_interim_flat_map_store_is_refused_with_m19`: my first `load_read_only_at` ran `check_head` before the tree load, so an interim store got the owner/head message and not M19. Fixed (tree first, as the old head load did) and the whole gate ran again.
- That first run's Docker step failed once in `chunk-store` `lock_tail_tests::put_and_read_pass_a_held_keep_cap_wait` (a timing test in a crate this plan does not change). The second Docker run passed with no change to that crate.

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 1 - Test replaced] `ro_compat_refuses_root` and message M21 are removed.** The plan says 34-05 changes the 34-01 refusal. The test asserted the refusal that this plan removes. `ro_compat_mount_of_a_named_ref` asserts the new behavior and more (tag tree, default branch, temp refusal, the `mount.lock` text unchanged). `header::msg_ro_root` had no caller left, so it and the M21 row are gone.

**2. [Behavior] A ro_compat mount with no `--root` opens the default branch, not the head.** The plan says to resolve `--root` with `resolve_target`; `resolve_target(None)` gives the default branch, which is the rule of every other mount. The two differ only when another branch owns the head. `load_store_read_only` and `load_store_read_only_with` (head) are unchanged for their callers.

**3. [Decision] `--hash` on a tag or pin mount is recorded** (`select_hash`), as for a writable mount. The plan did not decide this. A silent ignore was the alternative I rejected. No test covers it.

**4. [Plan artifact] There is no `store_writable` variable.** The plan names it; the store mode is the match arm, and an unread variable would break the no-unread-field rule.

**5. [Rule 2 - Docs beyond the file list]** `docs/design/limits.md` said that no command mounts a tag and `docs/design/write-log.md` lists the steps of a mount start; both were false after this plan. Also `docs/user/roots.md` said a read-only mount "writes nothing" in three places (a tag mount can replay a log at its start), and the heading `Mount a branch` became `Mount a ref`.

**6. [Test expectation made stronger]** `a_tag_mounts_read_only` also checks the segment listing and the head before and after the refused changes, and the absence of `roots/<id>.lock`. `a_tag_mount_starts_no_thread` also compares the store tree (the plan only lists the threads and the locks). `a_tag_mount_takes_an_existing_ref_lock_shared` is an addition; it takes a second shared lock to tell shared from exclusive. `root_selector_errors_write_nothing` uses a 12-digit hex prefix as its second case.

**7. [Name resolution] A name that a branch and a tag share is now ambiguous for `--root`** (the old filter let the branch win). This is the rule of every other command; the user uses the ID.

**8. Commits.** Two commits, not one for each task: Tasks 1 and 2 change the same function in `mount.rs`, and the plan gate runs once on the final tree. Commit 1 holds code and tests, commit 2 the docs. The user's rule is to commit when the gates pass, and they did.

**9. Trailer.** Both commits carry `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>` (owner rule, memory file `commit-trailer-opus.md`), checked with `git log -1 --format=%B`.

**10. Requirements.** MNT-01 is not marked complete: 34-08 lists it and runs the live Docker check of a write into a mounted tag.

## Doc changes

- `docs/user/roots.md`: section `Mount a ref` (all three kinds, no `--read-only` flag, the two `Ref:` lines, the ro_compat paragraph with `--root`), new section `A tag or a pin mount` (tree, `RO` and `EROFS`, no log or thread, locks, the crash-log replay first, `--hash`), the `root list` and expiry paragraphs.
- `README.md`: the sentence on tag mounts. `docs/user/limits.md`, `docs/design/limits.md`: one ref per mount, branch writable, tag and pin read-only.
- `docs/design/store-format.md`: the "never replays" bullet limited to an unknown ro_compat flag; the read-only mode section gets the `Ref:` line, `--root`, and the paragraph `A mount of a tag or a pin on a store that this release can write`; the row M21 is removed.
- `docs/design/write-log.md`: the order of a mount start has the tag step and the two tag tests.

## Notes

- **Memory:** no whole file or map in RAM; the read-only load is the same prolly-tree load as before. The registry is cloned once for `attach_refs` (it is already whole in RAM by design).
- **Store format:** no change, no migration.
- **Known limit:** a tag or pin mount of a writable store holds the exclusive store lock, so `root list` shows `mounted` for it only when `roots/<id>.lock` exists (T-34-14, accepted).

## Auth gates

None.

## Known Stubs

None.

## Threat Flags

None. T-34-12 (a write on a tag or pin mount changes the state it names) and T-34-13 (a tag mount after a crash loses the log) are mitigated and tested.

## Self-Check: PASSED

The eleven changed files exist, the commits `f74c710` and `164ffd0` are ancestors of HEAD, each carries one Opus trailer, and the tree was clean before this file.
