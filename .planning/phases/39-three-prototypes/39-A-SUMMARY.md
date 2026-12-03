---
phase: 39-three-prototypes
plan: A
subsystem: storage-lab
tags: [lab, prototype, files, packio]
status: complete
requires: [38-01, 38-02, 38-03, 38-05]
provides: [lab-proto-a]
affects: [40]
key-files:
  created:
    - labs/storage-lab/crates/proto-a/
  modified: []
decisions:
  - "Local files under DirtyWindow, blobs plus a host disk under AckDurable"
  - "The root log is the head, the epoch and the compare and swap in one"
  - "No device operation: a file layer has no place for one"
actuals:
  commits: 6
plan_head_before: d6bf38a
plan_head_after: 4d4b495
completed: 2026-12-03
---

# Phase 39 Prototype A: files (PackIo made wider) Summary

Prototype A works. In the fault world it gives Pass in 35 of its 37 runs, and
NotRun in 2. It gives no Fail in the setup that it uses by default.

## Time and size

| What | Value |
|---|---|
| Start | 2026-12-03 10:01 UTC |
| End | 2026-12-03 10:43 UTC, 42 minutes of the 2 hours |
| Source, with comments | 4030 lines |
| Source, code only | 3277 lines |
| Tests, code only | 681 lines |

## Commits

Branch `worktree-agent-a5bffbdc831ac1723`, base `d6bf38a`. The commit of this
file comes after these.

| Commit | What |
|---|---|
| `bd3ebf5` | the file layer, the store over it and the local backend |
| `33b8ac1` | the S3 backend that emulates files |
| `6a7da8b` | buffers are used again, so memory is bounded |
| `b0c818f` | local files on a real directory |
| `f8cb8ee` | a Reader loads the index again; tests of the store |
| `4d4b495` | R1 to R10, long tests, a test of a failed GC |

## How it works

- `FileStore` is the contract: named files in 8 namespaces.
- It has two backends. One is for local files. The other is for S3 and
  imitates files with blobs.
- The store (packs, index, root log, write log, GC) sits on the contract. It
  has no code for one backend.
- `ProtoA::default()` picks the backend by the crash model. If blobs are
  durable at once, as on S3, it uses blobs. Otherwise it uses local files.

## The 19 properties in the fault world

Small scale, one run per crash model, with the default backend.

| # | Property | DirtyWindow (local files) | AckDurable (S3 backend) |
|---|---|---|---|
| 1 | `round_trip_dedup` | Pass | Pass |
| 2 | `root_after_objects` | Pass | Pass |
| 3 | `torn_writes` | Pass | Pass |
| 4 | `fsync_promise` | Pass | Pass |
| 5 | `head_cas_race` | Pass | Pass |
| 6 | `ambiguous_outcome` | **NotRun**: a local call cannot lose its answer | Pass |
| 7 | `epoch_replay` | Pass | Pass |
| 8 | `gc_pin` | Pass | Pass |
| 9 | `gc_parked_writer` | Pass | Pass |
| 10 | `removed_object_reads` | Pass | Pass |
| 11 | `list_pages` | Pass | Pass |
| 12 | `fault_matrix` | Pass | Pass |
| 13 | `bounded_memory` | Pass (small twin only) | Pass (small twin only) |
| 14 | `batch_equivalence` | Pass | Pass |
| 15 | `sweep_tolerance` | **NotRun**: a local list cannot skip names | Pass |
| 16 | `offload_equivalence` | Pass (no device op, host paths) | Pass (no device op, host paths) |
| 17 | `offload_refusal` | Pass (no device op, host paths) | Pass (no device op, host paths) |
| 18 | `fencing` | Pass | Pass |
| 19 | `abandoned_uploads` | not in its rule | Pass |

### The other pairs

These are not the default. They show what each backend does under the crash
model that it was not made for.

| Backend | Crash model | Result |
|---|---|---|
| Local files | AckDurable | 15 Pass. NotRun: 6, 15, 19. 13 was not run |
| S3 backend | DirtyWindow | 16 Pass. **Fail: 3**. 13 was not run |

The Fail is real and not handled. Blobs that are not durable at once can show
a cut put after a crash. Then the newest root is wrong and the store does not
open. A length at the start of the root and Idx blobs could tell a cut put
from damaged bytes. I did not add it: S3 does not cut a put, and the default
setup never uses this pair.

### On real storage

| Where | Result |
|---|---|
| Local file system (macOS, a real directory) | 11 of 12 properties Pass. 13 NOT RUN. A crash here is only the end of the session: no power loss |
| S3 server | NOT RUN |

## Rules R1 to R10

Details are in `RULES.md` of the crate.

| State | Rules |
|---|---|
| Met | R3, R5, R6, R7, R9 (with no device path) |
| Part | R1, R2, R4, R8, R10 |

- R1: an index lookup is one id at a time.
- R2: an open pack has a state in the backend (its length, its upload).
- R4: the session checks the epoch. The file calls do not carry it.
- R8: an open needs complete lists.
- R10: the batch and pack limits are constants of the store.

## Bugs that the tests found

| Bug | Found by | Fix |
|---|---|---|
| A wrong read of the staging file went into the store | `fault_matrix`, AckDurable | Each staged MiB has a hash |
| Peak memory was 84 to 139 MiB | `bounded_memory` | Buffers and the compressor are used again |
| A Reader failed when a GC took index files away | own test | The Reader loads the index again |

## Weak points to know

1. **On S3 a barrier seals a pack.** Each commit with new data makes one pack
   and one Idx file, so there are many small packs. Nothing joins small packs
   that have no dead objects.
2. **A pack above 256 KiB starts an upload.** A pack between 256 KiB and 8 MiB
   then needs three requests, not one. With a limit of 8 MiB, property 19
   would be NotRun at the small scale. So this limit also makes the test
   possible. Please judge it.
3. **The check of the epoch is not one step with the change** (R4). Only the
   publish of a root is.
4. **The end of the write log after a crash.** A wrong byte in the middle of a
   log segment looks like a torn end. The records after it are then not
   replayed.
5. **Index lookups read the disk.** There is no page cache and no filter, so a
   lookup of a new object reads each run. There are about 8 runs.
6. **The real directory cannot punch holes**, because the standard library has
   no call for it. Dead bytes of a mostly live pack stay there.
7. **GC copies use the same lock as a put**, so a put can wait for one batch
   of a copy.

## Deviations

1. **Two backends.** The brief does not name the backend per crash model. The
   choice decides which properties can run, so it is stated here.
2. **Tests were not written first.** The conformance suite came before.
3. **The epoch is not on the file calls**, as R4 wants. See above.
4. **A backend for a real directory** is here already, because `S3World` has
   no local space. `S3World` itself was not tried.
5. **The design A sketch had `AppendFile`, `sync_handle`, `open_map` and
   `set_len`.** They are out, as R2, R3 and R6 ask.
6. **No STATE, ROADMAP or REQUIREMENTS change**, as ordered.

## Gates

| Gate | Result |
|---|---|
| `cargo +1.100.0 test -p lab-proto-a` | 79 passed, 0 failed, 1 ignored; five runs in a row |
| `cargo +1.100.0 clippy -p lab-proto-a --all-targets -- -D warnings` | clean |
| `cargo +1.85 fmt -p lab-proto-a --check` | clean |
| `cargo +1.100.0 test --workspace` (whole lab) | rc 0: 366 passed, 0 failed, 7 ignored |
| `cargo +1.100.0 clippy --workspace --all-targets -- -D warnings` | clean |
| `check-isolation.sh` | 5 PASS |

Two tests assert an outcome that is not Pass, so a green test run does not
mean 19 times Pass. The table above is the result.

## Not run

- `bounded_memory` at 1 GiB (gate G2): NOT RUN, it is `#[ignore]`.
- `bounded_memory` on a real directory: NOT RUN.
- Every property on an S3 server, and `S3World`: NOT RUN.
- `Scale::Full` of every property: NOT RUN.
- Linux: NOT RUN.
- A power loss on a real disk: NOT RUN.
- Measurements, bench driver, crash loop: NOT RUN, PREREG is not frozen.
- Product tests: NOT RUN, no product file changed.

## Self-Check: PASSED

The created files exist. The six commits are on the branch. The crate and this
file have no home path.
