---
phase: 38-lab-mocks-and-conformance-suite
plan: 04
subsystem: storage-lab
tags: [lab, bench, crash-loop, latency]
status: complete
requires: [38-01]
provides: [lab-bench]
affects: [38-05]
tech-stack:
  added: [clap 4, libc]
  patterns: [one process is one run, a script that comes only from a seed]
key-files:
  created:
    - labs/storage-lab/crates/bench/
  modified: []
decisions:
  - "A latency holds only in the measured part"
  - "A sync is not a request, so it does not wait"
  - "N1 also gives one call count per operation, because the score needs it"
actuals:
  tokens: 35300
  tasks: 3
  commits: 4
plan_head_before: 1fccccd1dcad278cdc5ca1aae84825c298214cf3
plan_head_after: d4885115e1a840b0f4b7c6c567541d454054222d
completed: 2026-12-03
---

# Phase 38 Plan 04: The bench driver Summary

`lab-bench` runs every workload on any candidate and any world through the
facade. The report shows counts, then CPU time, then wall time.
`tolerance.py` reads its CSV. No measurement was made and no number was kept.

## Commits

| Task | Commit | What |
|---|---|---|
| 1 | `adc200a` | W1, W2, the report, the CSV, the command line |
| 2 | `7021cc8` | W3, W4, N1, D3, `LatencyWorld` |
| 3 | `c4ace25` | W5 and `LONG-TESTS.md` |
| text | `d488511` | two comments about the order of the W1 files |

## What plan 05 needs

- `lab_bench::cli::run_main(candidates: Vec<Box<dyn Candidate>>, worlds: Vec<Backend>)`.
- `Backend { name, make }`. `make` gets `WorldArgs`: model, seed,
  `payload_on_disk`, and `opts` with the values of `--backend-opt key=value`.
- `make` must give the same store for the same arguments: W5 calls it again
  after each kill. The store must be empty at the start of a run.
- The driver adds the latency, so `S3World` must not wait itself.
  `LatencyWorld::location` puts the latency into the S3 target for a candidate
  that uses the target directly. That part cannot be switched off.
- W5 on a world with no crash switch starts the same program again with the
  hidden option `--child-round`.

## What each workload checks

- W1, W2, W4: the bytes of the files. W1 and W4 also read the list of files.
- W3: each write is in a commit or in the log, once.
- W4: the dead files are gone, the live ones can be read. W4 online loses no
  W3 write. The counted GC copy bytes are not below those of the GC report.
- W5: head, log, epoch, and the bytes of every listed object.
- The run stops when the store is not empty.

## Deviations from Plan

1. **More options.** `--backend-opt`, `--attempt` (a fixed CSV column),
   `--after-setup`, `--payload-on-disk`, one option per size, and the hidden
   `--child-round`. `--after-setup` runs a shell command between the set-up and
   the measured part. W2 cold needs it: one process does the set-up and the
   reads, so a cache drop must come between them.
2. **The latency is off in the set-up and in the checks.** Else one run at
   80 ms takes some hours more. `sync` and `limits` never wait, because the
   meter does not count them as requests.
3. **N1 has more columns.** `n1_<op>_calls_count`, `n1_<op>_items_info` and
   `max_batch_items_info`. The plan has only totals, and the score needs one
   count per operation.
4. **A CSV file takes only one candidate, crash model and set of sizes.** The
   job and the place do not show these, so a mix would not be seen. It is an
   error with exit code 2.
5. **An early end has no metrics.** Its row has empty metric cells, and it does
   not start a new CSV file.
6. **N1 and D3 are in `counts.rs`**, not in `workloads.rs`.
7. **Test first, as seen.** Task 1: four tests failed first. Task 2: the only
   failing run was a compile error. Task 3: no failing run was seen. So four
   faults were put into the W3 and W4 code by hand. The first try found three.
   The fourth (the list of files was not in the live set) passed, so
   `check_list` was added. Then all four were found. W5 has tests with a broken
   stub, a lying child, a lost record and a child that ends by itself.
8. **Whole lab workspace in the gate.** The plan says only `-p lab-bench`; the
   coordinator asked for the workspace.

No facade change was needed.

## Gates as observed

| Gate | Task 1 | Task 2 | Task 3 | Text |
|---|---|---|---|---|
| `cargo +1.100.0 test` (lab workspace) | rc 0 | rc 0 | rc 0 | 90 passed, 0 failed, 2 ignored |
| `cargo +1.100.0 clippy --all-targets -- -D warnings` | clean after one fix | clean | clean | clean |
| `cargo +1.85 fmt --check --all` | clean | clean | clean | clean |

The two ignored tests are the emulator tests of `s3-lane`.
`tolerance.py compare` on two sets of 15 W1 smoke rows: no "bad", no
"missing", last line `verdict pass`. The numbers have no meaning.
`tolerance.read_rows` reads the rows of all eight workloads.
`check-isolation.sh`: 5 PASS, rc 0. `LONG-TESTS.md`: 34 times `NOT RUN`.

## Dependencies

All 15 new external packages of the lab lock are in the product lock by name. The lab
has newer versions of: clap and clap_builder 4.6.10 and clap_derive 4.6.9 (the
product has 4.6.0), clap_lex 1.1.2 (1.1.0), anstream and anstyle-parse 1.0.1
(1.0.0), anstyle 1.0.15 (1.0.14), anstyle-query 1.1.6 (1.1.5), anstyle-wincon
3.0.12 (3.0.11), colorchoice 1.0.6 (1.0.5). clap_derive uses `syn` 3.0.10,
which the lab lock had before; the product has only 2.0.117.
`labs/storage-lab/Cargo.lock` is changed in the worktree and not committed.

## Not run

- All 32 full-size runs of `LONG-TESTS.md`: NOT RUN.
- All S3 runs: NOT RUN. The program `lab-bench-s3` and its options are in plan
  05, so the exact end of the command is not known yet. The fixed part is
  `cargo +1.100.0 run --release --manifest-path labs/storage-lab/Cargo.toml -p lab-s3-world --bin lab-bench-s3 -- run --candidate stub --backend s3 --backend-opt KEY=VALUE --model ack --scale full --workload W --latency-ms 20`
  (and `80`).
- The real child of W5 on a store that stays after a kill: NOT RUN. The mem
  world cannot do it. The tests use a fake child, and the real program with a
  store of its own.
- rustfmt of 1.100.0: NOT RUN, it is not installed.

## What the first world does not have

- **`payload_on_disk`.** It stops with a panic. A full-size run on mem then
  holds the whole store in RAM, and `maxrss_bytes` shows the world.
- **Parts of a write after a crash.** W5 does not see torn writes yet.
- **A `local` backend.** PREREG scores the local backend. No plan of this phase
  gives the bench a world on a directory.

## Open points for the coordinator

1. `maxrss_bytes` and `max_call_bytes` are of the whole process, the set-up
   too. In W2 and W4 the set-up can decide them.
2. N1 "compact 100 packs": the facade has no compact call, so the driver counts
   `gc_finish` alone. A pack is 4 MiB (an option).
3. N1 "verify a store": the `scan` calls that give the ids are not counted.
4. The order of the W1 files is `big`, `random`, then the tree.
5. W5 on real storage: a kill of a process does not lose what the system holds.
   Only the fault world tests that a sync was made. The W5 counts are then
   those of the checks.
6. A W5 run with a failed round has rc 1, so `tolerance.py` drops its row. The
   round count is still in the row.

## Threat Flags

| Flag | File | Description |
|------|------|-------------|
| threat_flag: command run | cli.rs | `--after-setup` runs a shell command of the caller, with the rights of the caller |

## Known Stubs

None.

## Self-Check: PASSED

The created files exist. The commits `adc200a`, `7021cc8`, `c4ace25` and
`d488511` are on the branch.
