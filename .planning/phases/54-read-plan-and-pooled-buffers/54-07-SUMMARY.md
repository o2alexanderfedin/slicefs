---
phase: 54-read-plan-and-pooled-buffers
plan: 07
subsystem: research
tags: [READ-01, READ-03, strace, cold-read, run.sh]
status: complete
requires:
  - phase: 54-04
    provides: READ COUNTERS lines of crates/chunk-store/tests/read_plan.rs
  - phase: 54-06
    provides: the FUSE READ reply as data_iov of pooled slices
provides:
  - scripts/docker-linux-test/run.sh mode cold-read (the one privileged mode; SLICEFS_SRC, SLICEFS_TARGET_VOL, OUT)
  - research_notes/SliceFS IO performance/strace-read.sh
  - research_notes/SliceFS IO performance/read-plan-strace-raw.txt
  - docs/research/io-performance.md 8.2 table "Syscalls and copies per MiB of a cold read"
affects: [55-04]
actuals:
  tokens: 5700
  tasks: 3
  commits: 6
plan_head_before: ded8ced39912ec0aa7e8a4e4f8f7ceee99aca31a
plan_head_after: 09b4dc20
tech-stack:
  added: []
  patterns: [strace -f -c attached to all threads of a new daemon over a cold dd read; before tree built from a detached worktree through SLICEFS_SRC with its own target volume]
key-files:
  created:
    - research_notes/SliceFS IO performance/strace-read.sh
    - research_notes/SliceFS IO performance/read-plan-strace-raw.txt
  modified:
    - scripts/docker-linux-test/run.sh
    - docs/research/io-performance.md
key-decisions:
  - "Copies per MiB = 3 kernel copies (pread, reply writev, copy to the reader) + the user-space bytes of READ COUNTERS (decoded + slot + copied) / bytes read; a decode pass counts as one copy, the pread counts as one copy also for text (where it moves only 0.51 MiB of stored bytes per MiB)"
  - "The miss of the syscall target is recorded as measured; nothing was tuned"
metrics:
  duration: about 70 min
  completed: 2026-12-15
---

# Phase 54 Plan 07: Cold-read strace and the syscall and copy rows Summary

A new privileged bench mode `run.sh cold-read` runs `strace-read.sh`, which attaches `strace -f -c` to a new daemon over a 256 MiB cold read. The read plan cut the daemon syscalls per MiB from 202.7 (random) and 192.3 (text) to 73.8 and 72.9. That misses the target of 24-32. The copies per MiB went from 5 to 3.14 (random, target met) and 4.14 (text, 0.14 above the target).

## Measured numbers (256 MiB, Linux in Docker, one run per row)

| Code | Data | Syscalls/MiB | pread64 | writev | read | futex | other | Copies/MiB |
|---|---|---|---|---|---|---|---|---|
| before d695abdf | random | 202.7 | 118.3 | 8.0 | 14.2 | 29.8 | 32.4 | 5 |
| before d695abdf | text | 192.3 | 114.6 | 8.0 | 14.3 | 30.7 | 24.7 | 5 |
| after e76593ed | random | 73.8 | 16.4 | 8.0 | 13.4 | 27.3 | 8.7 | 3.14 |
| after e76593ed | text | 72.9 | 16.9 | 8.0 | 13.5 | 27.2 | 7.3 | 4.14 |

- Syscall target (about 24-32 per MiB): **not met** for random (73.8) and text (72.9). pread64 + read + writev alone is 37.8 (random) and 38.4 (text).
- Copy target (3-4 per MiB): **met** for random (3.14), **not met** for text (4.14; the decode pass is one copy).
- pread64 is about 2 per READ of 128 KiB (4188 / 2056 for random). The MemShared test of 54-04 shows 1. The plan allows 1-2 extents per pack. The cause of the second pread64 was not measured.
- The rest: futex about 27/MiB and poll about 5.4/MiB (thread waits and wake-ups), and about 5.4 failed `read` calls per MiB beside the 8 that get a request. The read plan does not touch these.
- The "before" rows (192-203) are above the estimate of about 160 in doc 8.3.
- Content check: the sha256 of each traced read equals the source in all 4 runs.
- READ COUNTERS re-run at HEAD (`cargo test -p chunk-store --test read_plan -- --nocapture`, 10 passed): the same lines as in 54-04 (noise: decoded 0, slot 103059, copied 41381; text: decoded 1048576, slot 90857, copied 58116 bytes per MiB).
- The host was busy (Phase 53 builds in other worktrees). The pread64, read and writev counts do not depend on load; futex and poll can vary, and each row is one run. No time number is claimed.

## Commits

| Task | Commit | Message |
|---|---|---|
| 1 | e76593ed | feat(54-07): run.sh cold-read, the one privileged bench mode |
| 2 (tracer) | d32244f1 | feat(54-07): strace of a 256 MiB cold read, after the read plan |
| 3 | 5eb6b750 | docs(54-07): measured syscalls and copies per MiB of a cold read in 8.2 |
| - | 8e5a96a2 | docs(54-07): complete the cold-read strace plan (first SUMMARY) |
| 3 fix | 06fe2e8b | docs(54-07): state what the cold-read rows measure and what they do not |
| 3 fix | 09b4dc20 | docs(54-07): keep the table title that the plan checks; explain syscall in the text |

## Verification

- `bash -n` of run.sh and strace-read.sh: exit 0.
- `run.sh cold-read x` without OUT prints `cold-read needs OUT=<result dir>`, a missing script prints `cold-read: no script`, a bad SLICEFS_SRC prints its line; each exits 2 in under 1 s, before any docker command.
- Acceptance greps of run.sh (outside comments): `--privileged` 1, `cold-read)` 1, `timeout 900 docker build -q -t slicefs-fusetest` 1, `SLICEFS_SRC` 4, `/bench:ro` 1, `--device /dev/fuse --cap-add SYS_ADMIN` 1.
- Tracer gate (Task 2): a 16 MiB smoke and the 256 MiB "after" run, both `run exit=0`, 2 SYSCALLS lines, 0 FAIL=. The "before" run: `run exit=0`, 0 FAIL=.
- Raw file: 4 SYSCALLS lines, both headings, 0 host paths.
- `python3 -I scripts/docs-check.py pages docs/research/io-performance.md`: ok. `same-facts` draft vs page text: ok.
- `git worktree list` has no slicefs-54-base; `docker volume ls -q` has no slicefs-target-54base.
- At the final tree: `scripts/time-inventory.sh --gate`, `scripts/storage-inventory.sh --gate`, `scripts/fault-ledger.sh --strict`: exit 0 (unclassified=0, unmarked=0; LEDGER ok rows=22 pending=0).

## af:plain

| file | kind | af:plain | same-facts |
|---|---|---|---|
| docs/research/io-performance.md | edit | yes | ok |

## Deviations from Plan

1. **Target volume and COMMIT on the runs.** The Task 2 verify command builds into the default `slicefs-target` volume. The "after" run added `SLICEFS_TARGET_VOL=slicefs-target-54` (the phase volume) and `COMMIT=<sha>` (printed in the output). The "before" run used `slicefs-target-54base` as the plan says.
2. **A 16 MiB smoke run** before the 256 MiB run, to check attach, stop and parse. Not in the plan; its output is not in the raw file.
3. **"Before" is d695abdf as the plan says, but that commit holds plans 54-01 and 54-02** (byte pool, check_into). Its read path does not use them yet (reader.rs and writer.rs call `pack::check`, the FUSE callback calls `reply.data`), so the 5 copies of doc 8.3 still apply. The doc and the raw file say so.
4. **Line wrap of the new doc text** after the af:plain rewrite, to the page width; `same-facts` was run on the draft against the wrapped page text.
5. **Second doc pass after review** (06fe2e8b, 09b4dc20): the before copies are marked "counted from the code, not measured"; the cause of the second pread64 per READ is marked as not measured; the sum pread64 + read + writev (37.8 and 38.4 per MiB, already above 24-32) is on the page; only these three counts are called independent of load (futex and poll vary, one run per row). The section went through the af:plain skill again (draft vs page: `same-facts` ok).

No code change of the read path; no fallback of the script was needed (pread64 was above 0 in every attached run).

## Known Stubs

None.

## Threat Flags

None. The privileged container is the one of T-54-16 (accepted); the raw file has container paths only (T-54-15).

## Self-Check: PASSED

- FOUND: scripts/docker-linux-test/run.sh, research_notes/SliceFS IO performance/strace-read.sh, research_notes/SliceFS IO performance/read-plan-strace-raw.txt, docs/research/io-performance.md
- FOUND commits: e76593ed, d32244f1, 5eb6b750, 8e5a96a2, 06fe2e8b, 09b4dc20 (ancestors of HEAD)
