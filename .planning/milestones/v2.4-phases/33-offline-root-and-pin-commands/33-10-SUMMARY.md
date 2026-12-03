---
phase: 33-offline-root-and-pin-commands
plan: 10
subsystem: cli
tags: [mount, root-lock, flock, expiry, gc, rust]

requires:
  - phase: 33-offline-root-and-pin-commands
    provides: "33-02: RootLock, open_offline, Offline::finish; 33-03: DictMetadataStore::owner; 33-09: expiry::run_pass"
provides:
  - "RootLock::try_acquire_existing(store, &RefId, shared): a lock that makes no file and no roots/ folder"
  - "Started.root_lock: a writable mount holds roots/<owner>.lock exclusive for its life; a read-only mount holds it shared only when the file exists"
  - "The expiry pass at mount start (writable only, after the replay) and in offline gc_report (before the roots, only when a ref can be removed)"
  - "docs/user/roots.md, docs/user/limits.md, docs/design/store-format.md match the code"
affects: [33-11]

actuals:
  tokens: 8250
  tasks: 2
  commits: 3

plan_head_before: c58a82210922e9e8c9ca91d4c96cb3582bdd6740
plan_head_after: 4b30b2152e4c5d029f94ae0cdadca246c1a6c29a

tech-stack:
  added: []
  patterns:
    - "The root lock is taken after the store load (the owner is known then) and before SliceFsFilesystem::new; on an error it drops before mount.lock and the store lock"
    - "Offline gc reuses open_offline under its own held store lock, runs the pass, then scans again for the roots"

key-files:
  created: []
  modified:
    - crates/slicefs-cli/src/roots.rs
    - crates/slicefs-cli/src/mount.rs
    - crates/slicefs-cli/src/gc.rs
    - crates/slicefs-cli/src/expiry.rs
    - crates/slicefs-cli/tests/pin_expiry_tests.rs
    - docs/user/roots.md
    - docs/user/limits.md
    - docs/design/store-format.md

key-decisions:
  - "Offline gc does not run the pass while the store has a write log that no mount replayed: it prints a note on stderr and runs the GC with the refs it has. The mount start runs the pass after the replay"
  - "gc opens the store for the pass only when a ref that is neither the owner nor the default branch has ended"

requirements-completed: []

status: complete
---

# Phase 33 Plan 10: The mount root lock and the last two expiry hooks Summary

A writable mount now holds `roots/<owner>.lock` for its whole life, so `root list` shows it `mounted` and delete and expiry skip it. Mount start and offline `gc` run the expiry pass, and a read-only mount takes the lock only when the file exists (pinned by a test).

## What was built

- **`roots.rs`:** `RootLock::try_acquire_existing(store, id, shared)`. It opens the lock file read-only and never makes it or `roots/`. An absent or unopenable file gives a lock with no file (`_file: None`, as `Unsupported` does). A holder gives `Ok(None)` after the 250 ms retry.
- **`mount.rs`:** in `start`, after the load arm and before `SliceFsFilesystem::new`, the lock of `meta.owner()` (none for `RefId::NIL`): writable `try_acquire(.., false)`, read-only `try_acquire_existing(.., true)`. A holder refuses the mount with `ref {id} is mounted by another process; unmount it first`. `Started.root_lock`; `stop` drops it right after `drop(fs)`, before `mount.lock` and the store lock. After the replay block (writable only): `expiry::run_pass(fs.meta(), store, Now::read().secs)`.
- **`gc.rs`:** `gc_report` keeps its store lock (`store_lock`), scans, and when `ended_ref_exists` (an ended ref that is not the owner and not the default) and the write log is empty: `open_offline`, `run_pass`, `finish` (`abort` on an error), then a new scan, so the roots see the removals. No open and no write otherwise.
- **`expiry.rs`:** the doc of `run_pass` names the two new callers (comment only).

## Tests

- `cargo test -p slicefs-cli --test pin_expiry_tests`: 24 passed (18 of 33-09, plus 6).
  - Mount: `a_mount_holds_the_root_lock_of_its_ref`, `a_held_root_lock_refuses_the_mount`, `mount_start_removes_ended_refs`.
  - Gc: `offline_gc_runs_the_expiry_pass_first`, `offline_gc_with_nothing_ended_writes_no_segment`, `offline_gc_skips_the_pass_while_a_write_log_is_pending` (added).
- Library: `roots::tests::try_acquire_existing_creates_nothing`, `mount::tests::a_read_only_mount_shows_mounted_only_with_a_lock_file` (the known limit); `ro_compat_mount_writes_nothing` stays green.
- `scripts/safety/clippy.sh`: clean, unsafe gate ok.
- `cargo test --workspace` (host): 2071 passed, 0 failed, 16 ignored (33-09: 2063; +8).
- `scripts/docker-linux-test/run.sh test`: exit 0, 2180 passed, 0 failed, 16 ignored (33-09: 2172; +8).
- The gates ran once on the final tree, before the three commits. Task 1 was committed with the Task 1 half of the test file, checked green (`--test pin_expiry_tests mount`, `cargo check --workspace --all-targets`) at that tree.

### TDD

Task 1: the unit test failed to compile before `try_acquire_existing` (RED); the three binary tests and the read-only test failed on the lock and pass assertions before the code. Task 2: the two behavior tests failed before the hook. `offline_gc_with_nothing_ended_writes_no_segment` passed at once and was checked by mutation.

### Mutation checks (each restored; the tree holds none)

| Mutation | Result |
|----------|--------|
| read-only mount uses `try_acquire` (makes the file) | `a_read_only_mount_shows_mounted_only_with_a_lock_file` fails ("made roots/") |
| `try_acquire_existing` makes `roots/` | `try_acquire_existing_creates_nothing` fails |
| gc: pass also when the write log is pending (`if true`) | `offline_gc_skips_the_pass_while_a_write_log_is_pending` fails |
| gc: always open and finish (`|| true`) | `offline_gc_with_nothing_ended_writes_no_segment` fails |
| gc: no second scan | `offline_gc_runs_the_expiry_pass_first` fails |
| no root lock in the mount; no pass in the mount | the three mount tests fail (RED run) |

## Deviations from Plan

### Auto-fixed Issues

None for product code.

### Plan expectations corrected or added

- **[Rule 2 - data safety] gc skips the pass while a write log is pending.** The plan hooks the pass into `gc_report` whenever a ref has ended. An offline command does not commit while the scan shows an un-replayed log, so the pass would leave records beside the log. The task instruction says offline `gc` must not run the pass on such a store. `gc` now prints `note: expiry skipped: the store has a write log that no mount has replayed; mount the store once, then run the GC again` and runs the GC as before (the GC itself is unchanged: it roots the committed state). The third gc test covers it, and ends with a mount that replays the log and removes the pin.
- **`ended_ref_exists` leaves out the owner and the default branch.** The plan says "any entry has `expires_at() <= now`". The pass never removes those two, so such a store would be opened and committed on each `gc` for no change. The mutation `|| true` shows the test sees the difference.
- **`RootLock { file: None }` in the plan is `RootLock { _file: None, path }` in the code** (the real field names).
- **The first draft of `a_mount_holds_the_root_lock_of_its_ref` also ran `root delete main` while the mount ran.** I removed it: the store lock refuses that command first, so it did not test the root lock.
- **The read-only limit is in the user docs now.** The plan gave that to 33-11; the task instruction asks for it here (`roots.md`, plus a bullet in `limits.md` and the read-only section of `store-format.md`).

### Not tested

- A read-only mount runs no expiry pass (no test reads the registry of a read-only mount with an ended ref).
- The drop order in `Started::stop` (root lock before `mount.lock` and the store lock): no test can see the order.
- `try_acquire_existing` on a read-only medium (an `open` error other than not-found).

## Docs

- `docs/user/roots.md`: the intro, the `mounted` paragraph (a mount takes the lock of its ref for its whole life; the read-only limit exactly as the code does: shared, only when the file exists, `mounted: false` otherwise, the shared store lock still stops all writers), `root delete` and `pin rm` (the text "a mount does not take the lock" is gone; the store lock is checked first, the ref lock is a second check), Expiry (mount start and `gc` run the pass; the write-log note; the clock-behind note is shown by `gc` only when a ref can be removed; the held-ref bullet). No "-ing" verb forms in the new text (grep: only "anything" and "nothing"); the first-time "In this release" lines about the mount are gone.
- `docs/user/limits.md`: one bullet in "Mounts and refs" (new text).
- `docs/design/store-format.md`: a read-only mount makes no `roots/` and holds the ref lock only when the file exists; a writable mount takes the root lock after the store lock (new text).
- `docs/design/write-log.md` and `README.md`: checked; no text became false (they name no mount root lock and no gc pass).

## Known Stubs

None.

## Threat Flags

None. T-33-30, T-33-32 and T-33-33 are mitigated and tested; T-33-36 is accepted and pinned by `a_read_only_mount_shows_mounted_only_with_a_lock_file` and the docs.

## Commits

- d2902a3 feat(33-10): a mount holds the root lock of its ref and runs the expiry pass at start (Task 1: roots.rs, mount.rs, expiry.rs doc, five tests)
- 7840c67 feat(33-10): offline gc runs the expiry pass before it takes its roots (Task 2: gc.rs, three tests)
- 4b30b21 docs(33-10): roots.md, limits.md and store-format.md describe the mount root lock and the two new expiry hooks

All commits end with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`, as the task says, not the harness reminder's model. No requirement is marked complete: the plan does not say to; MNT-02 and PIN-02 finish with 33-11.

## Self-Check: PASSED

- FOUND: `try_acquire_existing` in `roots.rs`; `root_lock` in `mount.rs` (5 code lines); `expiry::run_pass` in `mount.rs` (1) and `gc.rs` (1); the five test names in `pin_expiry_tests.rs` (1 each) and `mount.rs` (1).
- FOUND commits: d2902a3, 7840c67, 4b30b21 on `feat/phase-33-root-commands` (`git merge-base --is-ancestor` ok).
