---
phase: 61-several-mounts-2
plan: 07
subsystem: mount start, ctl spool, Linux check, docs
tags: [several-mounts, MULTI-07, E4, R1, "#740", af:plain]
status: complete
requires:
  - phase: 61-06
    provides: multi-mount.sh steps 1-8
provides:
  - the first commit of a new branch at the mount start (E4; the phase PR closes #740)
  - ctl/mount-<id>.ref (ctl::RefLink, MountLock::write_link, ctl::read_link, ctl::live_mounts, ctl::MountHere)
  - mount::link_ref (the first mount, a joined mount, a read-only mount alone)
  - multi-mount.sh step new-branch-is-a-ref
affects: [61-08, 61-09, 61-13]
actuals:
  tokens: 12025
  tasks: 3
  commits: 5
plan_head_before: 3a0cedca73dad1657f82dfc5fac1557d894f8d76
plan_head_after: d1c61d820fdd3fa3e74bddebc7d77521fbfbab36
tech-stack:
  added: []
  patterns:
    - "A local ctl/ file beside the mount lock (written new and renamed, mode 0600), removed by MountLock::release before the lock file"
key-files:
  created: []
  modified:
    - crates/slicefs/src/mount.rs
    - crates/slicefs/src/store_host.rs
    - crates/slicefs/src/ctl.rs
    - crates/slicefs-cli/tests/fuse_mount_tests.rs
    - crates/slicefs-cli/tests/follow_tests.rs
    - scripts/docker-linux-test/multi-mount.sh
    - scripts/docs-quick-start.py
    - docs/user/troubleshooting.md
    - docs/user/README.md
    - docs/user/roots.md
    - docs/user/quick-start.md
    - docs/design/store-format.md
decisions:
  - "The first commit runs right after `Arc::new(fs)` in start_in, through commit_timer::commit_now (the path of the timer), with no message and the note of a new branch"
  - "The ref ID of a .ref comes from the note of the head of the ref (one engine read); a note that does not read gives `ref_id: null`, and 61-08 joins such a link by the engine name"
  - "A failed .ref write is a note on stderr; the mount goes on"
metrics:
  duration: 75 min (wall time, the Docker and test runs included)
  completed: 2026-12-21
---

# Phase 61 Plan 07: The first commit of a new branch and the ref link of a mount Summary

A mount of a branch that has no commit now makes the first commit of the branch at its start (empty root directory, note of a new branch), so `root list` and `root commit` know the branch at once, also as a joined root (E4). Each mount that holds a `ctl/mount-<id>.lock` now writes a local `ctl/mount-<id>.ref` (ref ID, engine name, kind, access) for `root list` of 61-08 (R1). Nothing new goes into the shared store; the record that `report` reads names no ref.

The phase PR closes #740.

## Tasks

| Task | Name | Commit | Files |
|---|---|---|---|
| 1 | The first commit of a new branch at the mount start (E4) | 7d31c9d7 | mount.rs, store_host.rs, multi-mount.sh, fuse_mount_tests.rs |
| fix | The lost-hold follow test frees the first empty commit first | 663f76b6 | slicefs-cli/tests/follow_tests.rs |
| 2 | The docs of E4 (af:plain) | 5bf2a311 | troubleshooting.md, README.md, roots.md |
| fix | quick-start output with the first commit | 17e1c319 | quick-start.md, docs-quick-start.py |
| 3 | The local link from a mount to its ref (R1) | d1c61d82 | ctl.rs, mount.rs, store-format.md |

## Tests

| Test | Result |
|---|---|
| mount `a_mount_of_a_new_branch_commits_its_empty_root` | RED with the commit off (the branch was no ref), then pass: one commit, no parent, no message, the tree of the mount, an empty root directory; a branch with a commit gets none |
| store_host `a_new_branch_is_a_ref_at_once` | RED, then pass: no clock move, `fresh` resolves, `root commit fresh -m first-request` gives `new: true`, the log is `[first-request, none]` |
| ctl `the_ref_link_of_a_mount_reads_back` | pass: round trip, mode 0600, no `.tmp` left, `ref_id: null` reads as unknown, the release removes link and lock |
| ctl `a_bad_ref_link_reads_as_none_or_unknown` | pass: symlink, over 64 KiB, schema 2, no schema, no JSON, a JSON array give none; an unknown kind or access word or a number as `ref_id` read as unknown |
| ctl `a_ref_link_lives_with_its_lock` | pass: `prepare` keeps the link of a live lock and removes the links of a free lock and of no lock; `live_mounts` lists only live locks, with the mount point (a control character kept as is) and the link |
| mount `each_mount_has_its_ref_link_while_it_runs` | pass: the first mount (the lock and link as run_mount takes them), a joined mount (seen by the serve step) and a read-only mount alone each have their link; each link is gone after its end; no record names the ref |
| `cargo test -p slicefs --lib` (after Task 1) | 671 passed |
| `cargo test -p slicefs --lib -- ctl:: store_host:: mount::` (after Task 3) | 149 passed |
| slicefs-cli root_commands, mount_roots, root_commit, temp_branch, ctl_spool | 12, 11, 21, 27, 17 passed (no change of an assertion needed) |
| slicefs-cli ctl_spool_tests, report_tests (after Task 3) | pass |
| `cargo test -p slicefs-cli` (whole set, at 7d31c9d7) | stopped at follow_tests: `a_lost_hold_reads_as_io_not_corrupt` (see deviation 2); fixed in 663f76b6, follow_tests 20 passed |
| `cargo test -p slicefs-cli --no-fail-fast` (whole set, at d1c61d82) | rc 0: 88 test results, all ok, no failure (the `slicefs` binary of the build was made again with the 61-08 roots.rs change during the run; only the `root list` table gained a column) |

The tests whose assertions changed for E4: `follow_tests::a_lost_hold_reads_as_io_not_corrupt` (one collector round before the follower starts, with a comment that names E4). No other test asserted the old behavior.

`cargo clippy -p slicefs -p slicefs-cli --all-targets -- -D warnings`: ok (only the old warnings of vendor/fuser). `storage-inventory.sh --gate`, `time-inventory.sh --gate`: ok. `pub(crate) const SCHEMA: u32 = 1;` in ctl.rs: unchanged. No new `unsafe`.

## Linux FUSE

`run.sh smoke` (at 7d31c9d7, from a worktree): every part passed (mt-linux, dedup-probe, roots-smoke, `RESULT multi-mount: PASS`, tag-cache, raw-names, tar-view, fixture-v11) up to the quick-start compare, which failed on the mount output and the stats (deviation 1). The multi-mount part:

```text
  new-branch-is-a-ref: ok
  b9-write: ok
  new-branch-commit: ok
  new-branch-log: ok
  b9-unmount-store: ok
```

`run.sh quick-start` (at 17e1c319 content): `quick-start: 9 commands run and compared, ok`.

`SLICEFS_WORKERS=4 run.sh verify` (at d1c61d82, from a worktree): rc 0, `Workers: 4 (set)`, `RESULT panic-replay: PASS`, `RESULT verify-phases: PASS`.

`run.sh multi-mount` at the 61-08 working tree (which holds these commits) also printed the four new-branch lines ok and `RESULT multi-mount: PASS`.

## af:plain

| file | kind | af:plain | same-facts |
|---|---|---|---|
| docs/user/troubleshooting.md | changed (the #740 paragraph replaced) | yes | ok |
| docs/user/README.md | changed (the new-branch sentence of the mount) | yes | ok |
| docs/user/roots.md | changed (the `--root` bullet: first commit at the start) | yes | ok |
| docs/design/store-format.md | changed (the `.ref` bullet and the `prepare` exception list) | yes | ok |
| docs/user/quick-start.md | changed (console output only: a `...` line and the new stats numbers; real output, no prose) | yes | ok |

Only console output changed in this page; real output stays out of af:plain (61-07 Task 2), so no rewrite ran on it. `yes` marks that the af:plain rule holds for the page; `same-facts` ran on the before and after text.

`pages` on all five pages, both facts checks: ok. `grep -c '#740' docs/user/troubleshooting.md`: 0.

## Deviations from Plan

**1. [Rule 1] The quick-start mount output changed.** The first commit prints the log lines of a commit on stderr (`[t=..][pack] sync ...`, `[t=..][commit-cut] ...`, with times). The first mount holds the lines of its start until it knows that it is the store process, so these direct stderr lines come before `Compression of new data`, where the page had no `...`. The commit prints no new line through the line sink of the mount; the page now has a `...` line after the Allocator line. The stats output changed by one small pack: `68.80 KiB (70454 bytes) (4 packs)` and `16.72x` (before: 69872 bytes, 3 packs, 16.86x). The reason texts of the tolerant rows in docs-quick-start.py name the new values. The prose under the blocks still holds.

**2. [Rule 1] follow_tests `a_lost_hold_reads_as_io_not_corrupt`.** Its first collector round expected no freed pack; with E4 the empty first commit of the new branch is garbage after the next commit, so the round freed one pack of 564 bytes. The test now runs one round before the follower starts. The check of the hold (no expiry in the first sight) is unchanged.

**3. TDD order in Task 3.** The `.ref` tests were written together with the code, not before it; Task 1 had a RED run (both tests failed with the commit turned off).

**4. Docker runs from a worktree** at the task commits, so the edits of the next task could not enter those builds. The worktree was removed at the end of the phase work.

## Known Stubs

None.

## Threat Flags

None. T-61-13: `ctl/` stays 0700 and owned; a `.ref` counts only with a live lock; O_NOFOLLOW, O_NONBLOCK, the 64 KiB cap and the `schema` check (tests). T-61-14: the link is local; the record has no ref name (the mount test and report_tests). T-61-15: the first commit runs after the open took the lease of the branch.

## Self-Check: PASSED

- Files: the modified files exist.
- Commits: 7d31c9d7, 5bf2a311, 663f76b6, 17e1c319, d1c61d82 are ancestors of HEAD.
