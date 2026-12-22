---
phase: 60-several-mounts
plan: 01
subsystem: ctl request spool
tags: [ctl, spool, several-mounts, protocol]
status: complete
requires:
  - phase: 58
    provides: mount records ctl/mount-<id>.json
provides:
  - Op::Mount / Reply::Mounted under ctl schema 1
  - Responder (deferred answer) in serve_once
  - ctl/mount-<id>.lock and ctl/mount-<id>.end, ctl::join
  - prepare keeps a live mount lock and its record (B1)
affects: [60-02, 60-03, 60-05]
actuals:
  tokens: 13000
  tasks: 2
  commits: 2
plan_head_before: 81ac80fb40fde57ef3f284f0d873c65020618149
plan_head_after: 30a0e7033b4e0408f9b80eff31948d1b1b7c0153
tech-stack:
  added: []
  patterns:
    - "Deferred spool answer: the handler gets a Responder; a drop with no answer writes an error reply"
key-files:
  created: []
  modified:
    - crates/slicefs/src/ctl.rs
    - crates/slicefs/src/roots.rs
    - docs/user/troubleshooting.facts
    - scripts/time-inventory.sh
key-decisions:
  - "serve_once takes FnMut(Op, Responder); at_once() adapts an answer-now handler, so the old spool tests keep their assertions"
  - "A panic of a handler on the serve_once thread keeps the old panic text: the Responder stays silent during that unwind, and a shared flag makes sure only one reply is written"
  - "ctl::join takes an on_mounted hook (start lines, signal setup in 60-02) so there is one poll loop and one time-inventory rule"
  - "The flock retry of take_lock moved into retry_lock, shared with take_mount_lock"
requirements-completed: []
duration: 35min
completed: 2026-12-21
---

# Phase 60 Plan 01: ctl protocol for several mounts Summary

The `ctl/` spool now carries a mount request (`Op::Mount`) and a later answer (`Reply::Mounted`) under schema 1. It also has the per-mount lock and end files, the client wait `ctl::join`, and a `prepare` that keeps the lock of a live mount. No process mounts a second root yet: the server of one mount refuses the request.

## New types and functions (crates/slicefs/src/ctl.rs at 30a0e703)

| Item | Line |
|---|---|
| `Op::Mount { mountpoint, root, client_pid }` | 143 |
| `MountRoot` (root, commit, temp, tar, read_only, follow_interval_secs, force_takeover, branch, hash, chunk_profile; `#[serde(default)]`) | 152 |
| `Stream`, `Line` | 178, 186 |
| `Reply::Mounted { mount_id, lines }` | 209 |
| `prepare` (keeps live `mount-<id>.lock` and its `.json`) | 263 |
| `retry_lock` (the flock retry, shared) | 369 |
| `no_more_mounts` (the refusal of `start()`'s server) | 460 |
| `Responder` (`id`, `answer`, `Drop`) | 571 |
| `dropped_text`, `write_reply`, `at_once` | 618, 625, 636 |
| `serve_once(dir, is_shut_down, FnMut(Op, Responder))` | 654 |
| `mount_file_id`, `is_mount_id` | 1028, 1034 |
| `MountLock` (`release`) | 1122 |
| `take_mount_lock` | 1146 |
| `MountEnd`, `write_mount_end` | 1189, 1209 |
| `Joined`, `join` | 1219, 1238 |

The refusal text of the server of one mount: `this mount of <store> does not add mounts`. The text of a dropped Responder: `the store process failed before it answered request <id>; the request may or may not have run; root list shows the refs now`. The error of `join` when the store process ends first: `the store process of <store> ended before this mount ended; the next mount of this root replays its write log`.

## Tests added (ctl.rs test module)

- `the_mount_op_and_its_reply_have_snake_case_names`: serde names, a 2.7 commit request still parses, a mount request with fewer root fields takes the defaults.
- `a_deferred_answer_keeps_the_request_running_until_it_comes`: `.running` stays with no `.res` until another thread answers; `send` gets the later answer.
- `a_dropped_responder_writes_an_error_reply`: drop on another thread gives the error reply.
- `a_handler_that_does_not_answer_gets_an_error_reply`.
- `the_server_of_one_mount_refuses_a_mount_request`: a real `mount::start`; `send(Op::Mount)` gets the refusal; `ctl/` and the record count do not change.
- `the_lock_of_a_mount_is_private_and_holds_the_mount_point`: mode 0600, content, symlink refused, bad ID refused, release removes the file.
- `prepare_keeps_the_lock_and_the_record_of_a_live_mount`: B1 / T-60-25.
- `join_returns_the_end_of_its_mount`, `join_ends_when_the_store_process_ends_first`.

The old spool tests changed only in the closure shape (`at_once(...)`), not in their assertions.

## Moved fact rows

docs/user/troubleshooting.facts: F11 ctl.rs:295 -> 389, F32 80 -> 100, F33 84 -> 104, F35 238 -> 313. reporting-bugs.facts has no ctl.rs row.

## Checks run

- `cargo test -p slicefs --lib -- ctl::`: 27 passed.
- `cargo test -p slicefs-cli --test ctl_spool_tests --test report_tests`: 12 + 8 passed, no assertion changed.
- `cargo clippy -p slicefs --all-targets -- -D warnings -D clippy::allow_attributes_without_reason`: exit 0.
- Both facts checks: ok. `storage-inventory.sh --gate` and `time-inventory.sh --gate`: exit 0; `time-inventory.sh --self-test`: ok.
- `SCHEMA: u32 = 1` unchanged; `FORMAT_NUMBER: u32 = 11` unchanged.

## Deviations from Plan

**1. [Rule 3 - Blocking] roots.rs: the commit client destructured `Reply` with an irrefutable `let`.**
- Found during: Task 1. A second `Reply` variant made it refutable.
- Fix: `let ... else` with the error "the mount answered the commit request with a reply of another kind".
- Files: crates/slicefs/src/roots.rs. Commit 8269cc38.

**2. [Rule 3] Time inventory: the rule `ctl.rs@take_lock` now names `retry_lock`,** because the retry loop moved into that helper; the new `join` poll got its own `other-process` rule. Storage inventory: no change (its `ctl.rs@*@*` host-local rule covers the new files).

**3. Process note:** the tests of each task were written in the same pass as the code, not run red first. Each test checks a behavior that did not exist before (new types and functions), so a red run would only have been a compile error.

The items that only 60-02 calls (`Responder::id`, `MountLock::release`, `take_mount_lock`, `MountEnd::new`, `write_mount_end`, `join`) carry `#[cfg_attr(not(test), expect(dead_code, reason = ...))]`; 60-02 removes these marks.

## Later fix

18c91f1e (made during 60-02): `ctl::join` gave "the store process ended" for a clean end when the store process wrote `.end`, freed the mount lock and ended between the two probes of the wait. A free server lock now ends the wait; only a missing `.end` gives that error. Test `join_reads_the_end_when_the_store_process_ends_after_it`.

## Known Stubs

None.

## Self-Check: PASSED

- crates/slicefs/src/ctl.rs: FOUND
- 8269cc38: FOUND; 30a0e703: FOUND
