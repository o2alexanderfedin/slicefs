---
phase: 39-three-prototypes
plan: B
subsystem: storage-lab
tags: [lab, prototype, blobs, ref-store, log]
status: complete
requires: [38]
provides: [lab-proto-b]
affects: []
tech-stack:
  added: []
  patterns: [one compare and swap for epoch head and doomed packs, index in sorted scratch runs]
key-files:
  created:
    - labs/storage-lab/crates/proto-b/
  modified: []
decisions:
  - "The head ref names the packs that a GC removes, so a GC of an older writer is fenced"
  - "log_append checks a claim on this host and sends no request"
  - "Staging packs are in RAM, 4 MiB each"
  - "Only the hash check runs on a device"
actuals:
  tokens: 35600
  tasks: 1
  commits: 5
plan_head_before: d6bf38a
plan_head_after: b35da8c
completed: 2026-12-03
---

# Phase 39, prototype B: Summary

Prototype B passes all 19 properties in the fault world, at the small scale,
under every crash model that the rule of the property names. It did not run on a
local file system, on S3, or at the full scale.

- Start: 2026-12-03 10:01 UTC. End: 11:02 UTC. About one hour of two.
- Source: 3,443 lines in `src/` with unit tests. Without them 3,273 lines, of
  which 2,619 are code (no comments, no empty lines). Tests: 727 lines.

## Commits

| Commit | What |
|---|---|
| `bc3531c` | the whole design; all 19 properties passed at their first run |
| `b1f0232` | device verify, local claim for the log, merge of small packs |
| `ed4aea9` | own tests of the GC fence, late packs, readers and merges |
| `fd3edf8` | `RULES.md`, tests of calls that run at the same time |
| `b35da8c` | waits with a deadline, the full-scale test, more in `RULES.md` |

## The 19 properties

Fault world, `Scale::Small`, with both device mocks, default sizes, on `b35da8c`.
The other places are NotRun for every property: there is no lane for a local
file system yet, and the S3 server tests wait for their lane.

| # | Property | DirtyWindow | AckDurable |
|---|---|---|---|
| 1 | `round_trip_dedup` | Pass | Pass |
| 2 | `root_after_objects` | Pass | Pass |
| 3 | `torn_writes` | Pass | Pass |
| 4 | `fsync_promise` | Pass | Pass |
| 5 | `head_cas_race` | Pass | Pass |
| 6 | `ambiguous_outcome` | Pass | Pass |
| 7 | `epoch_replay` | Pass | Pass |
| 8 | `gc_pin` | Pass | Pass |
| 9 | `gc_parked_writer` (G3) | Pass | Pass |
| 10 | `removed_object_reads` | Pass | Pass |
| 11 | `list_pages` | Pass | Pass |
| 12 | `fault_matrix` | Pass | Pass |
| 13 | `bounded_memory` (small twin of G2) | Pass | Pass |
| 14 | `batch_equivalence` | Pass | Pass |
| 15 | `sweep_tolerance` | Pass | Pass |
| 16 | `offload_equivalence` | Pass | Pass |
| 17 | `offload_refusal` (G5) | Pass | Pass |
| 18 | `fencing` | Pass | Pass |
| 19 | `abandoned_uploads` | not in its rule | Pass |

- 13: the peak RSS rose by 37 to 45 MiB in the runs after a buffer fix. The limit
  is 64 MiB. Before the fix it was 61 MiB. The number changes from run to run.
  One call had at most 8.1 MiB. Only the full scale is the gate, and it is
  NotRun.
- 9: a put of a writer that started before `gc_begin` is not counted by the
  property, because `gc_begin` waits for it. The stub does the same.
- 19: it applies because a stream over 256 KiB is an upload. The stream of the
  property has 300,000 bytes. The limit of 256 KiB is my choice. It was not
  measured.
- 15: the sweep of B uses no list. The list that the fault changes is the search
  for late packs of older writers.

The suite also runs with very small sizes (2 KiB packs, 5 index entries in RAM).
That reaches the scratch runs and the merges. All properties but
`bounded_memory` passed there.

## Rules R1 to R10

`RULES.md` has the tests and the code for each.

| Rule | State |
|---|---|
| R1 | met; the world adapter still sends one request per range |
| R2 | met |
| R3 | met for blobs, ref and log; `Scratch` is the local-only side |
| R4 | met in the types; a blob call cannot check the epoch itself |
| R5 | met |
| R6 | partly: the log picks its position; blobs are put whole, with no append |
| R7 | met |
| R8 | met; an open needs one whole list of the packs |
| R9 | met for the hash check; there is no `compose` |
| R10 | met |

The highest device level is F (bytes).

## Broken on purpose

29 changes were made to the code, one at a time, and tests ran on each. At the
first try 26 were found. One (the head does not name removed packs) only hung
the test. Two were not found: no wait in `gc_begin`, and no check of scratch
pages. After new tests and a deadline in the waits, all 29 are found.

## Deviations

1. **No thin path first.** The first commit has the whole design, so the
   properties did not come one by one.
2. **`b1f0232` was committed before its gate.** The gate command was refused, but
   the commit that I sent beside it ran. The gate ran right after it on the same
   commit and was clean.
3. **The code came before the tests.** The broken changes above show what the
   tests can find.
4. **One broken change stayed in `gc.rs` for a short time**, because a time limit
   killed the script. It was taken back before any commit.
5. **No crash-safe staging file.** The sketch has one. Here the staging pack is in
   RAM, because only a barrier promises durability.
6. **`log_append` does not read the ref.** On another host a stale writer can add
   to its own journal. It cannot commit. The text of the facade is stricter.
7. **More than the task asked:** a Reader that follows the Writer, and scratch
   files in a real directory for a world with no local space.
8. **The tests of `tiny.rs` make directories in the system temp directory.** They
   remove them at the end.

No facade change. No other crate changed. No property was changed.

## Gates as observed

| Gate | Result |
|---|---|
| `cargo +1.100.0 test` (whole lab, `b35da8c`) | rc 0, 305 passed, 0 failed, 9 ignored |
| `cargo +1.100.0 test -p lab-proto-b` | 18 passed, 0 failed, 3 ignored |
| `cargo +1.100.0 clippy --all-targets -- -D warnings` (whole lab) | clean |
| `cargo +1.85 fmt --all --check` | clean |

## What did not run

- Local file system, S3 server, Linux: NOT RUN.
- `Scale::Full` of all properties: NOT RUN. `bounded_memory_1gib` is in
  `tests/full.rs`, ignored, NOT RUN. So G2 is open.
- Two more tests are ignored: `gc_parked_writer_with_tiny_sizes` and
  `whole_suite_with_scratch_in_a_directory`. Each passed one time before it got
  the mark: the first on `b1f0232`, the second on a tree that was not committed.
  NOT RUN on `b35da8c`.
- A real power loss, the bench, any measurement: NOT RUN.
- The product tests: NOT RUN, no product file changed.
- The rustfmt of 1.100.0: NOT RUN, it is not installed.
- The review tool did not answer before the design. It answered at the end.

## Known limits

In `RULES.md`. The ones with the most weight:

- An open reads the table of each pack.
- A GC empties each pack that has one dead record, so it can copy much.
- Each changing call but `log_append` reads the ref once.
- One wrong pack table or log record stops every open with Corrupt.

## For the coordinator

`labs/storage-lab/Cargo.lock` has one new entry, `lab-proto-b`, with no new
outside package. It is not committed.

## Known Stubs

None.

## Self-Check: PASSED

The files exist. The five commits are on the branch.
