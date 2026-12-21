---
phase: 60-several-mounts
plan: 04
subsystem: store process
tags: [several-mounts, MULTI-05, D4a, D4d, commit routing]
status: complete
requires:
  - phase: 60-03
    provides: the join contract, read-only joins, register(.., joined)
provides:
  - one writable mount per root in a store process (registry check before the branch open, PD-17)
  - root commit with no ref refused while two or more roots are mounted (PD-18); a ref goes to the writable root of that ref
  - Entry.mountpoint, Entry.writable, StoreHost::set_mountpoint, StoreHost::check_not_writable
affects: [60-05, 60-07, 60-08]
actuals:
  tokens: 9000
  tasks: 2
  commits: 2
plan_head_before: 8e1f465c
plan_head_after: bae504e4
tech-stack:
  added: []
  patterns:
    - "The registry words the MULTI-05 refusal; the lease and the journal flock stay the fence (other machines, two joins at once)"
key-files:
  created: []
  modified:
    - crates/slicefs/src/store_host.rs
    - crates/slicefs/src/mount.rs
    - scripts/docker-linux-test/multi-mount.sh
    - docs/user/reporting-bugs.facts
    - .planning/phases/60-several-mounts/deferred-items.md
key-decisions:
  - "The registry check runs inside start_in, after mount_target::resolve and before open_branch_io_with: a second resolve would make a second temp branch, and the branch open would touch the lease"
  - "Only writable entries match the check and the commit routing, so a --read-only root of branch a runs beside writable a, and a commit of a goes to the writable root"
  - "The first root gets its mount point through StoreHost::set_mountpoint in run_mount; a joined root through set_session. An entry with no mount point yet (a start that runs) is named 'a mount point that is starting now'"
requirements-completed: [MULTI-05]
duration: 45min
completed: 2026-12-21
---

# Phase 60 Plan 04: one writable mount per root, commit routing Summary

A second writable mount of a root that the store process already serves is refused with a message that names the mount point of that root, also with `--force-takeover`, before anything in the store changes. Tag, pin and `--read-only` roots run beside writable roots. `root commit` with no ref is refused while two or more roots are mounted.

## Message texts (at badef505)

| Text | Where |
|---|---|
| `root {} is already mounted writable at {at} by the store process of this store; a root has one writable mount. Unmount it first, or mount a tag of it, or mount it with --read-only` (PD-17; `{}` is `roots::printable` of the branch) | crates/slicefs/src/store_host.rs:185 |
| `several roots of {} are mounted; give the ref: slicefs root commit {} REF` (PD-18) | crates/slicefs/src/store_host.rs:193 |

The check is called at crates/slicefs/src/mount.rs:1246 (`check_not_writable`, in `start_in` before the branch open).

## Tests

- store_host.rs: `a_second_writable_mount_of_a_root_names_its_mount_point` (the text, also with `--force-takeover`; the lease and the head of a unchanged; a still writes), `read_only_roots_run_beside_two_writable_roots` (tag, pin, `--read-only` a beside writable a and b: five entries, each reads its commit), `a_commit_with_no_ref_is_refused_while_several_roots_are_mounted` (one root: as before; two roots: refused; with ref b: b committed, a not; a tag root beside one writable root also counts).
- mount.rs: `a_writable_mount_is_fenced_by_its_lease_and_holds_its_mounted_lock_until_stop`, rewritten in place (Pitfall 7): a second start of the same branch still gives `busy_text`; another branch joins the host and is accepted; a bare start of a third branch beside the store process gets the F11 text and leaves the spool alone; `mounted.lock` stays held until the stop of the last root; the seed-beside part and the lease checks are kept.

## run.sh multi-mount (Linux FUSE, Docker), on the tree of bae504e4

```
  clone-b2: ok
  second-writable-main-refused: ok
  c2-not-mounted: ok
  tag-reads-seed: ok
  tag-write-refused: ok
  tag-unmount-store: ok / tag-exit: ok / tag-status: ok
  commit-no-ref-refused: ok
  commit-b2: ok
  log-b2: ok
  (all steps of 60-02 and 60-03 ok)
RESULT multi-mount: PASS
```

## Checks run

- `cargo test -p slicefs --lib -- store_host:: ctl:: mount::`: 109 passed.
- `cargo +1.100.0 clippy --locked -p slicefs -p slicefs-cli --all-targets -- -D warnings -D clippy::allow_attributes_without_reason`: exit 0.
- Both facts checks: ok (R12 line moved, fixed). Both inventory gates: exit 0.
- `run.sh multi-mount`: first run FAIL at `commit-b2` (see Deviations), second run PASS.

## Deviations from Plan

**1. [Rule 3, test fix] multi-mount.sh clones b2 from base before the mount of B.** The first run failed at `commit-b2`: B mounted a new branch b2 with no commit yet, and a branch with no commit is not in the ref map, so `root commit <store> b2` said `no ref matches "b2"`. A probe showed the same for a single mount of a new branch (from before Phase 60, not the routing of this plan). The step now mounts a branch that is a ref; the issue is in deferred-items.md.

**2. The commit message of the Linux step is `commit-of-b2`, not `x`,** so `grep` of `root log` finds it and nothing else.

## Known Stubs

None.

## Threat Flags

None new: T-60-11, T-60-12 and T-60-13 are mitigated as the plan says.

## Self-Check: PASSED

- badef505, bae504e4: FOUND
- `already mounted writable at` in crates/slicefs/src/store_host.rs: FOUND
