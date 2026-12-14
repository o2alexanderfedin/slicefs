---
phase: 38-lab-mocks-and-conformance-suite
plan: 02
part: "Tasks 1 and 2 (crates/world). Task 3 is not here."
subsystem: storage-lab
tags: [lab, fault-world, crash, s3-faults]
status: complete
requires: [38-01]
provides: [lab-world]
affects: [38-03, 38-04]
tech-stack:
  added: ["libc 0.2", "tempfile 3"]
  patterns: [one map entry with a current and a durable value, bytes as a list of pieces]
key-files:
  created:
    - labs/storage-lab/crates/world/src/
    - labs/storage-lab/crates/world/tests/
    - labs/storage-lab/crates/world/LONG-TESTS.md
  modified: []
decisions:
  - "A torn write returns Ok under DirtyWindow; under AckDurable a torn put returns Transient"
  - "The world stands in front of the device and the key-value store"
  - "No facade change"
actuals:
  tokens: 36700
  tasks: 2
  commits: 3
plan_head_before: 1fccccd
plan_head_after: d750c951ec55f27415ebef04940bcf9951d8271f
completed: 2026-12-03
---

# Phase 38 Plan 02, Tasks 1 and 2: The whole fault world

`lab-world` now has blobs with uploads, refs, a log and local files. It has
every fault of the facade, holds, damage, a space limit and a payload store on
disk. `FaultWorld::new` and the facade did not change.

## Commits

| Task | Commit | What |
|---|---|---|
| 1 | `030165d` | two crash models, every S3 fault, switches for the device and the key-value store |
| 2 | `73f3d67` | local files, holds, damage, space limit, payload on disk |
| test | `d750c95` | device tests, for the gaps that the devices agent reported |

## One conflict with the facade

The facade says that after a sync returns Ok, every earlier change survives a
crash. The plan says that the bytes of a failed sync stay lost, also after a
later good sync. Both cannot hold after a SyncFails fault. The world follows
the plan. With no SyncFails fault, the facade rule holds.

## What plan 03 needs to know

**Torn writes**
- They work on blob `put`, log `append` and local `write_at`.
- Under DirtyWindow the call returns Ok and reads show all bytes. A crash
  before the next good sync shows a prefix. A sync that works saves all bytes.
  So a test must crash before the next sync.
- Under AckDurable a torn `put` returns Transient and changes nothing. A torn
  `append` acts as under DirtyWindow.
- A torn blob put loses the older value of that name.
- A crash after a torn append shows all earlier records, the prefix, and
  nothing after it. There is no gap.

**A failed sync**
- It returns Io. Reads still show the changes. Only a new write of the same
  thing can save it.
- In the log the only new write is a new append. The lost record leaves a gap
  in the positions after a crash.

**Rules**
- `inject` returns Unsupported when the fault has no meaning for that call,
  for example TornWrite on `head`. A test that loops over `ops_seen` must skip
  these.
- A rule counts only the calls that it can change. 412 and 409 need a
  condition. 404 needs `IfMatch`. LostResponse needs a call that worked.
  CorruptRead needs at least one byte. ListRepeats needs a limit of 2 or more.
- An armed crash comes before any rule. A call that a fault stops is one step.
- `clear` ends the rules, but `fired` still gives the old counts.
- LostResponse exists for blobs, refs and the key-value store only. A ref is
  never torn.

**Uploads**
- They follow the crash model of the blobs.
- A complete that loses the race returns CasConflict for `IfMatch`, and
  AlreadyExists for `IfAbsent` or an injected 412 on it. The upload stays.
- A limit that is broken (small part, wrong order, part number) returns
  Unsupported. A part with a wrong version, or an unknown upload, returns
  NotFound.

**Holds**
- Only a known call can be held; another name returns Unsupported.
- A caller that was parked during a crash gets Crashed when it goes on. It
  changes nothing.

**Device and key-value store**
- `world.device()` and `world.kv()` return the world itself, which passes the
  calls on. So these calls are in `ops_seen`, the changing ones are steps,
  they return Crashed after a crash, and rules and holds work.
- `poll` is in `ops_seen` but is no step. After a crash it returns `None`.
  It gives no error, so a loop of polls needs an end of its own.
- A test that keeps its own `Arc` of the mock goes around all of this.
- SyncFails does not exist for the two `flush` calls: the world cannot drop
  changes inside the mock.
- Device bytes are not in write_bytes and read_bytes, only in max_call_bytes.

**Other**
- After `remove` returns Ok, that name is gone for good. This is also so when
  a rename that is not durable put the file there: a crash brings
  back neither the older file of that name nor the renamed one.
- `damage` on a log record takes the name from `names(Space::Log)`.
- The log op `read` counts once per call now. It was once per record.
- `set_space_left` counts whole blob, part, ref and log writes, and the growth
  of local files. A removal gives nothing back.
- The payload file only grows. It is removed with the world.
- `lab_world::rss::peak_rss_bytes()` is the peak RSS reader.

## Gates as observed

The whole lab workspace, with 1.100.0 for test and clippy, and the rustfmt of
1.85.

| Gate | `030165d` | `73f3d67` | `d750c95` |
|---|---|---|---|
| `cargo test` | rc 0 | rc 0 | rc 0, 99 passed, 0 failed, 3 ignored |
| `cargo clippy --all-targets -- -D warnings` | clean | clean | clean |
| `cargo fmt --check` | clean | clean | clean |

- Of the 3 ignored tests, 1 is of `lab-world` and 2 are of `s3-lane`.
- `check-isolation.sh`: 5 PASS, rc 0.
- The tests of `lab-devices` ran in a scratch copy with the branch
  `worktree-agent-a50574118e869e4a7` and this world: 75 passed, 0 failed.

Tests first: 25 new tests of Task 1 and 20 new tests of Task 2 were seen to
fail before the code. The `payload_rss` test did not compile before the code.
With the payload kept in RAM on purpose, it failed as it must.

## Deviations from Plan

1. **[Rule 2] The world stands in front of the device and the key-value
   store.** The plan asks for list faults on KV scans and for holds on any
   space. That needs this layer.
2. **A complete with `IfAbsent` that loses the race returns AlreadyExists.**
   The plan says CasConflict; the closed facade says AlreadyExists.
3. **The gate ran the whole lab workspace.** The plan says one crate at a
   time; the coordinator asked for the workspace.
4. **The device tests came after the code.** They passed at the first run.
5. The test `payload_on_disk_is_refused` is removed: the mode exists now.

## Not run

- `payload_on_disk_1gib`: NOT RUN. It is in `LONG-TESTS.md`.
- The emulator tests of `s3-lane`: NOT RUN (ignored).
- Linux: NOT RUN. All gates ran on macOS.

## For the coordinator

- `labs/storage-lab/Cargo.lock` changed and is not committed. Its new packages
  (tempfile, rustix, errno, linux-raw-sys, r-efi, getrandom) all have
  a name that is in the root `Cargo.lock`.
  Three have a newer version in the lab: errno 0.3.15 (root 0.3.14),
  getrandom 0.4.3 (root 0.4.2), rustix 1.1.6 (root 1.1.4).

## Known Stubs

None.

## Self-Check: PASSED

The created files exist. The three commits are on the branch.
