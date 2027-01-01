---
phase: 73-close-170-and-docs
plan: 02
subsystem: docs
tags: [docs, limits, waits, errno, stall-limit, criterion-4]

requires:
  - phase: 72-pessimistic-step-fallback
    provides: the busy rows of slicefs stats and the step fallback text in config.md
provides:
  - 73-WAITS.md, the list of the 22 waits of the write path (criterion 4)
  - the section "Waits under load" in docs/user/limits.md (anchor waits-under-load)
  - shorter Known issues bullets #170 and #734 that link to the section
affects: [73-04 (docs-check commands on the final head), 73-05 (S7 runs; What S7 covers), 73-06]

actuals:
  tokens: 9268
  tasks: 3
  commits: 4
plan_head_before: 4e734c1170f294733e5654928ac6e33cfa7d2dd7
plan_head_after: 64a7d4e9c527a794abedfd72032e9ba0c85ab8f3

tech-stack:
  added: []
  patterns: ["fact table with tokens that occur once in the source file, read by a check"]

key-files:
  created:
    - .planning/phases/73-close-170-and-docs/73-WAITS.md
    - .planning/phases/73-close-170-and-docs/73-02-facts.md
    - .planning/phases/73-close-170-and-docs/73-02-docs.log
  modified:
    - docs/user/limits.md

key-decisions:
  - "A full disk gives EIO, not ENOSPC: the page says what the code does (no production path returns ENOSPC, EAGAIN, EBUSY or ETIMEDOUT)"
  - "Busy rows link to README.md#look-at-a-store-slicefs-stats, because commands.md has no busy rows"
  - "SLOT_YIELD and THROTTLE_WAIT are named exceptions in 73-WAITS.md, not findings"

requirements-completed: [DOC-02]

duration: 90min
completed: 2027-01-01
status: complete
---

# Phase 73 Plan 02: The waits of the write path and the section "Waits under load" Summary

**22 waits of the write path listed with what ends each and the tests that cover it (no finding), and a user section in limits.md with the errno table, the slow-link floor and seven ways out of a stuck store, through af:plain, every number a token of its source.**

## Accomplishments

- `73-WAITS.md`: rows W1 to W22, each with file and function (line numbers read again on 2027-01-01), what ends it, the error at the end, the fixed-time class, and 63 covering test names (each checked as `fn <name>` in `crates`). The 15 `clock` prod hits of `scripts/time-inventory.sh` each have a line in the cross-reference. Sections: Findings, What S7 covers.
- `docs/user/limits.md`: section `### Waits under load` at the end of `## Limits`. It says what a wait is and what progress is, gives the errno table (EIO, EROFS, EBADF, EFBIG; ENOTCONN and ECONNABORTED from the kernel), says that no errno means busy, moves the #734 floor numbers (32 MiB in 60 s, about 550 KiB/s; 64 MiB about 1.1 MiB/s) into the section, and lists the ways out: wait, first stop signal, second signal, `slicefs unmount`, `umount -f`, the fusectl abort, the pool watchdog.
- Known issues #170 and #734 keep a short statement and link to the section. No heading changed; the anchors `files-and-names`, `what-a-crash-can-lose`, `memory-mount-options` still resolve (`inbound` ok).
- `73-02-facts.md`: 23 rows; the token check finds each token exactly once in its source file.

## Task Commits

1. Task 1: `3f8b128d` the waits of the write path
2. Task 2: `d4e172b7` the section Waits under load, fact table, log
3. Task 3: `cc833723` Known issues bullets point to the section
4. Follow-up: `64a7d4e9` Known issues bullets through af:plain (final text), waits list fixes

## Findings of 73-WAITS.md (criterion 4)

**No finding.** No wait of the write path ends in `EIO` or `Busy` by a fixed time while the store makes progress, apart from the two ruled exceptions:

- W12 `SLOT_YIELD` (10 s): a fixed-time hand-back inside the engine slot wait. It gives an internal `Busy`, counts `slot_wait`, and the park tries again under `Stall`. The caller sees no errno. Covered end to end by `e2e_eng03_a_write_on_a_mount_hands_back_at_the_park_hand_back_and_reads_back` (the first try hands back at 10 s, the request parks, the write then replies `Ok` with all bytes read back).
- W2 `THROTTLE_WAIT` (200 ms): ends with the writer paying, no error (`a_throttled_writer_writes_after_the_limit`).

Fixed bounds of real errors, explained in the file: W20 (`CALL_LIMIT` 120 s, the tries of the backend: looser than the stall floor, so the stall floor governs) and W21 (`STEP_TRIES`, a count, only with `write.step_fallback = off`). W1 and W18 abort only after 200 s with no progress of the pool. `SyncWait::wait_on` has no production caller (the only caller of `wait_timeout` is the `#[cfg(test)]` function `wal::wait_for`); it is not a wait of a write.

## Open owner question

SC4 says "no wait ends in EIO or Busy by a fixed time". Under a literal reading, W12 (`SLOT_YIELD`, 10 s) is a fixed-time exit with a `Busy` inside the engine. It is an owner decision of 2026-12-23 (mount only) and gives the application no errno, so this plan treats it as a named exception. Does the owner accept that wording of SC4, or must the criterion text say "reaches the caller"?

## af:plain

| file | kind | af:plain | same-facts |
|---|---|---|---|
| docs/user/limits.md | new section + changed Known issues | yes | ok |

The section (draft against final) and the two bullets (draft against final) both passed `same-facts`. Details and the list of facts that moved on purpose are in `73-02-docs.log`.

## Results

- `docs-check.py`: `selftest` ok, `pages docs/user/*.md README.md` ok, `index` ok, `inbound docs/user/limits.md` ok. `commands` needs a build and runs in 73-04.
- Token check of `73-02-facts.md`: rows=23, bad=0.
- WAITS checks: tests=63 missing=0; inventory 15 of 15 listed; rows=22 with no empty cell.
- Errno search (prefix-free, all crates): no production path returns `ENOSPC`, `EAGAIN`, `EBUSY`, `EWOULDBLOCK` or `ETIMEDOUT`.
- No cargo was run. No Linux Docker run was needed.

## Deviations from Plan

- The plan said the bullet rewrite goes through af:plain in Task 3. The first Task 3 commit (`cc833723`) held the draft text. The af:plain run and its final text came in the follow-up commit `64a7d4e9`, which also made three small fixes to `73-WAITS.md` after review: the W2 row got a test that shows the 200 ms end, the `SyncWait::wait_on` mapping was corrected (no production caller), and the W20 wording was made exact.
- The plan file ledger of protocol 0c was not created before the first commit. `plan_head_before` (4e734c11, the head of plan 73-01) is from the log of the branch; `commits: 4` is measured by `git rev-list --count 4e734c11..HEAD`.
- F19 of the fact table had 0 hits on the first run (the quote is split over two lines in `write-log.md`); the token was shortened to one line. Recorded in `73-02-docs.log`.

No Rule 1-4 deviations in code (this plan changes no code).

## New public names (owner OK wanted)

None. The section uses names that exist (`mount.stall_limit`, `mount.unmount_limit`, `write.step_fallback`, `slicefs unmount`, `slicefs stats`). It adds a docs anchor `#waits-under-load` on `docs/user/limits.md`, which two Known issues bullets use; it promises no API.

## Flakes and bugs

None seen. No possible bug found in the waits list.

## Known Stubs

None.

## Threat Flags

None. T-73-03 is mitigated (token check and `same-facts`); T-73-04: `pages` finds no home path, and the log, the facts file and `73-WAITS.md` hold no home path or e-mail address (`grep -c` = 0).

## Self-Check: PASSED

- .planning/phases/73-close-170-and-docs/73-WAITS.md, 73-02-facts.md, 73-02-docs.log: found
- docs/user/limits.md has `### Waits under load`
- commits 3f8b128d, d4e172b7, cc833723, 64a7d4e9: found in HEAD history
