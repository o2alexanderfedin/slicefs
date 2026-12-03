---
phase: 38-lab-mocks-and-conformance-suite
plan: 02
part: "Task 3 only (crates/devices)"
subsystem: storage-lab
tags: [lab, nvme, kv, mock]
status: complete
requires: [38-01]
provides: [lab-devices]
affects: [38-03]
key-files:
  created:
    - labs/storage-lab/crates/devices/
  modified: []
plan_head_before: 1fccccd
plan_head_after: 15a8529
commits: 1
completed: 2026-12-03
---

# Phase 38 Plan 02, Task 3: The two device mocks

A new crate `lab-devices` with two mocks in memory: `DeviceMock` (an NVMe 2.0
device that runs six programs) and `KvLowerMock` (a stock key-value device).
The facade did not change. Commit: `15a8529`.

## What plan 03 needs to know

- `DeviceMock::new(DEVICE_INFO, seed)` and `KvLowerMock::new(KV_INFO, seed)`
  give the stock limits. Zones (16 of 16 MiB) and `max_keys` (1,048,576) are
  free choices; the plan does not name them.
- A command runs at `poll`, not at `submit`. With several commands in the
  queue, `poll` takes any of them (seeded).
- A lost command frees its range set. `poll` then goes on to the next one.
- CompactCopy needs an empty range set: `make_range_set(&[])`.
- `Wrong` gives a lie that fits together. GcFilter calls a live id dead,
  ExistsBatch finds an absent id, VerifyHash calls a bad object good. Chunk
  moves a cut by one byte, and the ids fit the moved cut. Decompress and
  CompactCopy change one byte. The count of Decompress, CompactCopy and Chunk
  can be the right one, so a check of the count alone finds nothing.
- Range 0 of Decompress is the frame and nothing more. One byte after the
  frame gives ProgramFailed.
- A command keeps the knob that was set when it was submitted.
- The parameters of a command count as host to device bytes.
- The table at the top of `nvme.rs` says which error comes when. In short: a
  limit of the host calls gives Err Unsupported, an address that does not
  exist gives Err Io, and a bad command gives its status in the completion.
- After a power loss a zone keeps all flushed bytes and a seeded first part of
  the rest. A reset with no flush can be lost. The KV mock loses all that was
  not flushed.

## Gate as observed (whole lab workspace)

| Gate | Result |
|---|---|
| `cargo +1.100.0 test` | rc 0, no failure; 2 emulator tests of another crate ignored |
| `cargo +1.100.0 clippy --all-targets -- -D warnings` | clean |
| `cargo +1.85 fmt --all --check` | no difference |

`lab-devices` alone: 75 tests pass, 36 of them are one per program and
behavior (normal and the five knobs).

## The tests fail when a part does nothing

Nineteen parts were switched off one at a time, for a moment. Each time at
least one test failed.

| Part switched off | Tests that failed |
|---|---|
| Refuse, Busy, Fail | 6 each, one per program |
| Wrong | 8, with all 6 programs |
| LostCompletion | 7, with all 6 programs |
| Other parts (14): order, power loss, flush, reset, counter, KV order and flush, GC bits | 1 to 8 each |

## Deviations

1. **One commit, not test first.** A commit with failing tests breaks the
   gate. The switch-off run above shows that the tests can fail.
2. **`Cargo.lock` is not in the commit** (order of the coordinator). Its new
   package names are all in the product lock, but the lab gets newer versions
   (zstd 0.13.6 with zstd 1.6.0; the product has 0.13.3 with 1.5.7).
3. **The test limit of the KV mock**: a full store gives NoSpace and an empty
   key gives Unsupported. The plan does not name these two.
4. **`Wrong` keeps the right count for three programs.** For Decompress,
   CompactCopy and Chunk the output bytes are wrong and the number in the
   completion is right. A caller finds this lie only when it checks the
   bytes. A strict reader of the plan can want a wrong number too.

## Not there yet

- After `crash_at_step` stops the world, its calls fail with Crashed until
  `crash()`. Calls on the device and on the KV mock still work, because the
  world gives the raw object. Device and KV calls are also not steps and are
  not in `ops_seen`. A fault rule on `Space::Device` or `Space::Kv` (for
  example ListSkips on a KV list) needs a wrapper in `lab-world`.
- The dword alignment of the device memory and a timing model are not there.
- The spec facts were not checked again (DEC-02).

## Not run

- Long tests: this part has none. The emulator tests of `s3-lane`: NOT RUN.
- Product test run: NOT RUN, no product file changed.
- `check-isolation.sh` and `check-phase37.sh`: NOT RUN.
- Measurements: none.
