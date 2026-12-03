---
phase: 38-lab-mocks-and-conformance-suite
plan: 01
subsystem: storage-lab
tags: [lab, facade, fault-world, conformance]
status: complete
requires: []
provides: [lab-facade, lab-world, lab-stub, lab-conformance, check-isolation.sh]
affects: [38-02, 38-03, 38-04, 38-05]
tech-stack:
  added: []
  patterns: [sync traits as dyn, crash at each step, a broken stub per property]
key-files:
  created:
    - labs/storage-lab/Cargo.toml
    - labs/storage-lab/.gitignore
    - labs/storage-lab/crates/facade/
    - labs/storage-lab/crates/world/
    - labs/storage-lab/crates/stub/
    - labs/storage-lab/crates/conformance/
    - labs/storage-lab/scripts/check-isolation.sh
  modified: []
decisions:
  - "Session has one more method than the sketch: stream_objects"
  - "The root Cargo.toml has no exclude line; the lab is its own workspace root and that is enough"
  - "The live set of a stub GC is in blobs, so no list of all objects is in RAM"
actuals:
  tokens: 38600
  tasks: 3
  commits: 5
plan_head_before: de3ec877cdb1fa75c8a6ee9244529c1a1cc1290e
plan_head_after: 12582ef961220d6f0aa60a774545e51ef3db6228
completed: 2026-12-03
---

# Phase 38 Plan 01: The thinnest lab from end to end Summary

Four crates: the facade, a fault world with a crash at each step, a stub with
every session method, and the property `root_after_objects`. The property
passes on the stub and fails on a stub that publishes the head too early.

## Commits

| Task | Commit | What |
|---|---|---|
| 1 | `e1adf1b` | facade, first fault world, stub core, the property |
| 2 | `aa4562a` | every method of the stub; the facade is closed from here |
| 3 | `fb3a6a1` | `check-isolation.sh` (no root `Cargo.toml` commit) |
| fix | `12582ef` | the script finds cargo; one GC test always runs a round |

The first summary commit `24590ef` is between the last two.

Plans 02 and 04 can start from `aa4562a`.

## What the next plans need to know

- `FaultWorld::new(spec: WorldSpec, device: Option<Arc<dyn Device>>, kv: Option<Arc<dyn KvSpace>>) -> Arc<FaultWorld>`.
- A step number starts at 0: `crash_at_step(Some(n))` stops the step that
  comes when `steps()` is `n`. `crash()` ends the order. Steps and versions
  never go back.
- The op name is the method name of the space trait: `("put", Blob)`,
  `("cas", Ref)`, `("append", Log)`, `("drop_before", Log)`.
- In the first world these give Unsupported: the upload calls, `inject`,
  `hold`, `set_space_left`, `set_list_page` and `damage`. `local()` is `None`.
  Plan 02 adds them.
- A crash of the first world drops every change with no sync. It never keeps
  a part of them. A real disk can keep some. Plan 02 can add that with the
  seed.
- The stub keeps the live set of a GC in blobs `g/<epoch>/<ticket>/<n>` and
  removes them at the end of the GC or at the next open as Writer.
- The stub counts each session call as `call.<method>`.
- The epoch check of the stub reads the ref before the change. A call that
  passed the check just before a new session opened is not stopped. Only
  `commit` is safe there.

## Added to the facade sketch

| Item | Why |
|---|---|
| `Session::stream_objects` | Only the candidate knows the layout of its streams. With no such call the bench (W4) cannot build the live set of a GC for streams. |
| `stream::stream_objects`, `verify_all` | The helper for the new method; plan 03 property 14 needs the split for `verify` too. |
| `Op::ALL`, `OpSet::with`, `has`, `iter` | One fixed bit per op. |
| `StoreError::new`, `with`, Display, Error; `ObjId` Display; derives on `Page`, `PutCond`, `UploadId`, `Meter`; `Ord` on `Space` | The users need them. |
| `S3Target` Debug does not print the keys | The keys stay out of logs. |

All 108 method signatures of the interface block were compared with the code
by a script. None differs.

## Rules that the sketch left open

They are in the doc comments of the facade.

- A commit covers the log up to one position, so it takes in older records of
  earlier sessions. A caller replays the log before its first commit.
- `LogSpace::drop_before(l)`: no later append gives a position below `l`.
  With no such rule, a new record after a crash could be hidden.
- A Reader gets Unsupported from a changing call.
- `gc_begin` drops an earlier GC that did not end. The pins are of one
  session. Objects of a `put`, `get` or `write_stream` that runs at
  `gc_begin` survive too. Objects that were put earlier and are not committed
  must be in the live set.
- `commit` of the stub returns Ok when only the log drop after the durable
  head fails.

## Deviations from Plan

1. **No exclude line in the root `Cargo.toml`** (coordinator order; the truth
   "the root workspace excludes it" of the plan is not met). Check (a) of
   `check-isolation.sh` tests that no root member reaches the lab and that the
   lab has its own `[workspace]`. It prints if the exclude line is there.
   The product test run of Task 3 was not needed: no product file changed.
2. **[Rule 2] The property puts objects after the barrier.** With the order
   put, barrier, commit the barrier hides the bug HeadBeforeObjects.
3. **Facade additions**: see above.
4. **Formatting**: rustfmt is not installed for 1.100.0 or for the default
   nightly. The check used the rustfmt of the installed 1.85 toolchain.
5. **Not test first.** In Tasks 1 and 2 the tests and the code were written
   together. For the property, the broken stub shows that the test can fail.
   For the stub tests of Task 2 no failing run was seen.
6. **Check (a) does not find a missing exclude line.** It only prints it.

## Gates as observed

| Gate | Task 1 | Task 2 | Fix `12582ef` |
|---|---|---|---|
| `cargo +1.100.0 test` (lab) | rc 0, 19 ok | rc 0, 37 ok | rc 0, 37 ok |
| `cargo +1.100.0 clippy --all-targets -- -D warnings` | clean | clean | clean |
| `cargo +1.85 fmt --check` | clean | clean | clean |

`check-phase37.sh order`: PASS. `check-isolation.sh`: 5 PASS, rc 0.
Self-test: ok, rc 0.
Dependencies: only the four `lab-*` names are not in the root `Cargo.lock`.
The lab uses blake3 1.8.9; the product lock has 1.8.3.
 `git diff de3ec87 -- Cargo.toml Cargo.lock`: empty.

## Not run

- Product test run (`cargo test --workspace` at the root): NOT RUN.
- rustfmt of 1.100.0: NOT RUN, it is not installed.
- The checks of `check-phase37.sh` other than `order`: NOT RUN.
- Measurements: none. This plan has no long test.

## Open points for the coordinator

- `check-phase37.sh order` part (c): when `PREREG.freeze` exists, it needs the
  freeze commit to be before the first commit under `labs/storage-lab`. That
  first commit now exists, so the check will fail after a later freeze. This
  comes from the owner decision to start the code first.
- `labs/storage-lab/Cargo.lock` is not committed and shows as untracked.

## Known Stubs

None that stops the goal of this plan. The parts of the first world that give
Unsupported are listed above; plan 02 adds them. The device path of the stub
gives Unsupported; plan 03 adds it.

## Self-Check: PASSED

The created files exist. The commits `e1adf1b`, `aa4562a`, `fb3a6a1`,
`24590ef` and `12582ef` are on the branch.
