---
phase: 38-lab-mocks-and-conformance-suite
plan: 05
subsystem: storage-lab
tags: [lab, s3, emulator, ci]
status: complete
requires: [38-01, 38-04]
provides: [lab-s3-world, lab-bench-s3, LONG-TESTS.md, storage-lab.yml]
affects: []
tech-stack:
  added: ["crc32c 0.6"]
  patterns: [one S3 client for every design, a tiny S3 server in the test process]
key-files:
  created:
    - labs/storage-lab/crates/s3-world/
    - labs/storage-lab/LONG-TESTS.md
    - .github/workflows/storage-lab.yml
  modified:
    - labs/storage-lab/crates/s3-lane/src/lib.rs
decisions:
  - "s3-lane gives its client, its runtime and its bucket (coordinator, option A)"
  - "One put or part is at most 64 MiB, because its body is copied"
  - "A stored ref starts with 24 bytes that no other write has"
  - "The log is one file; drop_before writes a new file and renames it"
actuals:
  tokens: 26900
  tasks: 2
  commits: 5
plan_head_before: 59689c15ba604eab7d239814633cdc501fa9fad2
plan_head_after: 97060aecf2b16450f36526f9a886458812eb13fc
completed: 2026-12-03
---

# Phase 38 Plan 05: The bench on S3 and the LAB-06 record Summary

The bench can now run a candidate on an S3 server, with a fixed extra latency.
The long tests are in one list. The CI workflow exists.

**The race has not run. LAB-06 and criterion 4 of Phase 38 stay open.**

## Commits

| Task | Commit | What |
|---|---|---|
| before 1 | `65c445d` | s3-lane: `client()`, `block_on()`, `bucket()` and nothing else |
| 1 | `d5a5595` | `lab-s3-world` and the program `lab-bench-s3` |
| 2 | `48ef23c` | `LONG-TESTS.md` and `storage-lab.yml` |
| 2 | `97060ae` | the two world rows say NOT RUN |

## The LAB-06 record

| Part | What |
|---|---|
| Client | `labs/storage-lab/crates/s3-lane` (`cb6ad9e`, `bef7d41`, `65c445d`) |
| Script | `labs/storage-lab/scripts/emulator.sh`: start, stop, smoke, race |
| Main server | VersityGW 1.11.0, `versity/versitygw@sha256:8319a530d08d537426e2f855bae5280709795dc73a3f0c347973ef915d6343c5`, container `slicefs-lab-versitygw` |
| Second server | RustFS 1.0.7, `rustfs/rustfs@sha256:69bd3c4d8d79b74723bfd68c9fbd9085155d4d4b44a5a136d87502f3075cc68c`, container `slicefs-lab-rustfs` |
| Race test | `create_race` in `s3-lane/tests/emulator.rs` (1000 rounds with 16 threads, then 20 rounds with 8 threads and 40 MiB) |
| Smoke test | `smoke` in the same file |
| World tests | `s3_world_smoke` and `stub_root_after_objects_on_s3` in `s3-world/tests/emulator.rs` |
| What the LAB-06 agent wrote | "The race test is ignored by default and was not run yet. Offline tests prove that the race rejects servers with no winner or many winners." |

## What was seen on the servers

One short smoke of the S3 world, as the coordinator allowed. Each server was
started one time and stopped by its name.

| Server | `s3_world_smoke` | `stub_root_after_objects_on_s3` | Total time |
|---|---|---|---|
| VersityGW | ok | ok | 16 s |
| RustFS | ok | ok | 24 s |

- This shows that the calls work for one caller. It says nothing about the race.
- Date 2026-12-03, macOS, OrbStack. The host load was not written down.
- The code was that of `d5a5595`. After the smoke only a type name in a test
  helper changed, and clippy asked for that.

## How S3World works

**Errors**
- One function maps every failed request, with a table test.
- A changing request with a lost reply, a timeout or a server error (500, 502)
  gives Ambiguous. It is never reported as "nothing changed".
- 503 and 429 give Transient, as the plan says. The server then refused the
  request.
- A delete of several names where one fails gives Ambiguous.

**What the Meter counts**
- Each request counts once, just before it goes out. A request with a lost
  reply counts too.
- The client does not retry. The setting in s3-lane did not change. A test
  counts the requests that arrive: one for each call, also after 500, 503 and a
  lost reply.
- The HTTP layer below may open a new connection when an old idle one is closed
  before anything was sent. Nothing reached the server then, so it is one
  request.
- Not counted: the creation of the bucket, and calls that send nothing.
- A sync counts in `syncs` and sends nothing.

**Uploads and memory**
- A part is 5 MiB to 64 MiB; the last one can be smaller. A put is at most
  64 MiB. Each call copies its payload one time, so this is the memory bound.
- A left upload can be listed and dropped by the next process: `uploads()` and
  `upload_abort()`. A test does that in a new world, on the tiny server and on
  both real servers.
- S3World does not drop uploads itself. It cannot know if another process still
  uses one. The candidate must do it when it opens.
- A ref is at most 32 MiB and a log record at most 16 MiB.

**Refs**
- An ETag comes from the bytes. With no change, the value A, then B, then A
  would have the same version two times. The facade does not allow that. So
  each stored value starts with 24 new bytes. They are not in the byte counts.

**Log**
- A crash in the middle of the last record: the next open cuts it off.
- A wrong record with more bytes after it gives Corrupt. After a power loss
  that can also be a record with no sync.
- One process at a time has the log. Another gets an error.

## Deviations from Plan

1. **s3-lane changed.** The plan forbids it. The coordinator allowed three
   methods after I stopped and reported the gap. The race code and `LaneError`
   did not change.
2. **Limit of 64 MiB for one put**, not 5 GiB. A larger blob is an upload. This
   keeps the memory bound with no second stream body.
3. **[Rule 2] New bytes in each ref** (see above).
4. **[Rule 2] A time limit for the body of a read** (120 s). The client has none
   for that part. This is why `tokio` is a dependency.
5. **Keys with empty parts, `.` or `..` are refused**, and the prefix is one
   plain name. VersityGW keeps objects as files.
6. **The smoke checks every area in one run**, so one start of a server shows
   all failures.
7. **The gate ran the whole lab workspace.** The coordinator asked for that.
8. **Not test first.** The code and the tests were written together. Then eight
   parts were switched off by hand, one at a time. Six were found at once. Two
   in the log were not, so tests were added, and then all eight were found.
9. **A wrong commit, replaced.** I made the first commit of Task 1 (`3fed486`)
   before I read the gate, and clippy failed (one type in a test helper). It
   was local and not pushed. I fixed it, ran the whole gate and amended it to
   `d5a5595`.

No facade change and no bench change were needed.

The first summary commit is `cae82a3`, between `48ef23c` and `97060ae`.

## Gates as observed (whole lab workspace)

| Gate | `65c445d` | `d5a5595` | `48ef23c` and `97060ae` |
|---|---|---|---|
| `cargo +1.100.0 test` | 236 passed, 0 failed, 3 ignored | 259 passed, 0 failed, 5 ignored | 259 passed, 0 failed, 5 ignored |
| `cargo +1.100.0 clippy --all-targets -- -D warnings` | clean | clean (after one fix) | clean |
| `cargo +1.85 fmt --all --check` | clean | clean | clean |
| `check-isolation.sh` | 5 PASS, rc 0 | 5 PASS, rc 0 | 5 PASS, rc 0 |

- Task 2 checks: `NOT RUN` is on 12 lines (the plan needs 7 or more);
  `jobs ['emulator', 'lab'] dispatch True`. A YAML reader reads the workflow.
- The gate also runs `lab-bench-s3` on the tiny server with w1, w3, d3 (with a
  latency) and w5 at smoke scale. Its numbers were not kept.

## Not run

| What | Command |
|---|---|
| The race on VersityGW | `labs/storage-lab/scripts/emulator.sh race versitygw` |
| The race on RustFS | `labs/storage-lab/scripts/emulator.sh race rustfs` |
| The smoke of s3-lane on each server | `labs/storage-lab/scripts/emulator.sh smoke versitygw`, then `smoke rustfs` |
| The S3 world as a kept run | in `labs/storage-lab/LONG-TESTS.md` (only the short smoke above ran) |
| Bench on S3, 20 ms and 80 ms | in `labs/storage-lab/LONG-TESTS.md` |
| Bench on mem, 32 rows | in `labs/storage-lab/crates/bench/LONG-TESTS.md` |
| `payload_on_disk_1gib`, `bounded_memory_1gib` | in `labs/storage-lab/LONG-TESTS.md` |

Also NOT RUN: the two CI jobs, Linux, the rustfmt of 1.100.0 (not installed),
the product tests (no product file changed), a real power loss, and the
workloads w2, w4-full, w4-online and n1 on S3. No measurement was made.

## For the coordinator

1. `labs/storage-lab/Cargo.lock` is changed and not committed. New: `lab-s3-world`
   and `crc32c` 0.6.9, the same version as in the product lock. Until it is
   committed, `emulator.sh race` and `smoke` stop, because they use `--locked`.
2. `bounded_memory_1gib` is in the list by the name of plan 03. It is not in
   this tree.
3. The text in `crates/bench/LONG-TESTS.md` that `--payload-on-disk` panics is
   old: plan 02 added that mode. I did not edit it.
4. `--payload-on-disk` and `--model dirty` are refused on S3.
5. **Question, yes or no:** must S3World drop left uploads itself when it opens?
   Now it does not. The candidate must do it, and the stub does not.
6. CI reads pull requests to main and develop. The trigger on a push to main
   waits for the first race, as decided.

## Threat Flags

| Flag | File | Description |
|------|------|-------------|
| threat_flag: file lock and rename | s3-world/src/log.rs | the log writes `log`, `log.new` and `log.lock` in the directory of `--backend-opt local` |

## Known Stubs

None.

## Self-Check: PASSED

The created files exist. The commits `65c445d`, `d5a5595`, `48ef23c`, `cae82a3` and
`97060ae` are on the branch.
