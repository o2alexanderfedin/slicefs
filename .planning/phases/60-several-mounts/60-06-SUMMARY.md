---
phase: 60-several-mounts
plan: 06
subsystem: storage engine / App
tags: [several-mounts, MULTI-01, dedup, sibling lookup, D4c]
status: complete
requires:
  - phase: 60-05
    provides: store process with several roots, GC guard
provides:
  - storage_engine::Siblings (in-memory set of the writers of one store location in one process)
  - Store::siblings (Option<Arc<Siblings>>, default None)
  - the sibling lookup in Writer::locate (after the map, the bases and the store index)
  - AppBuilder::share_dedup(bool) (default on); App keeps one set per store location
  - multi-mount.sh step 2d (stored once, Linux FUSE)
affects: [60-07, 60-08, 61]
actuals:
  tokens: 5556
  tasks: 2
  commits: 3
plan_head_before: e363be43dd48330bd24f9a2f02ff4da5975dde64
plan_head_after: d3667eba
tech-stack:
  added: []
  patterns:
    - "Advisory in-process lookup by weak handle: no copied entries; the answer is proved by load_pack (table read from the store)"
key-files:
  created:
    - crates/storage-engine/tests/siblings.rs
  modified:
    - crates/storage-engine/src/store.rs
    - crates/storage-engine/src/writer.rs
    - crates/storage-engine/src/lib.rs
    - crates/storage-engine/src/conformance/model.rs
    - crates/slicefs/src/app.rs
    - crates/slicefs/src/opener.rs
    - crates/slicefs/src/store_host.rs
    - scripts/docker-linux-test/multi-mount.sh
key-decisions:
  - "Siblings lives in store.rs and holds Weak<Core> (Core is pub(crate)); a Member guard in Writer leaves the set at the start of close() and at drop"
  - "Core::durable_pack answers only from State.index (entries of written packs or of read tables), never for an id in fresh; it also skips a pack that the sibling excluded and did not note"
  - "App keys the sets by the backend home key of the location (the same key as the journal folder), so two opens of one store share one set"
  - "The Linux step reads physical_bytes from slicefs stats --json; stats runs while the mounts run (checked by one call first), so slicefs report was not needed"
requirements-completed: []
duration: 70min
completed: 2026-12-21
---

# Phase 60 Plan 06: Stored once across two roots Summary

The writers of one store in one process now find the durable packs of each other: after root A wrote a file and its data is durable, the same bytes written in root B are dedup hits. The commit of B names the pack of A, so the collector keeps it (A21).

## Lock rule

- The lock of `Siblings` is a leaf. It is held only to copy out the live handles of the other writers; no state lock of a writer is taken under it.
- `Writer::locate` runs with no lock of its own writer held. The lookup takes the state lock of one other writer at a time (`Core::durable_pack`), drops it, and only then runs `load_pack` (which takes the own state lock).
- `State` is the last lock in the writer order, and its holder takes no other lock, so a lookup cannot close a cycle.
- Memory: one weak handle per writer, no copied index entries. For a single root the set has only the writer itself: no allocation per put.

Code points: `Siblings` crates/storage-engine/src/store.rs:579; `Writer::locate` writer.rs:1366; `Core::durable_pack` writer.rs:2992; `AppBuilder::share_dedup` crates/slicefs/src/app.rs:329; `open_store` sets the set at crates/slicefs/src/opener.rs:66.

## Byte counts

| Test | After A | Growth at B with the lookup | Growth at B with it off |
|---|---|---|---|
| `store_host::tests::stored_once` (4 MiB, macOS, in process) | 4228198 | 594 | 4226867 |
| `run.sh multi-mount` step 2d (16 MiB, Linux FUSE, first run) | 33810413 | 1007 | - |
| `run.sh multi-mount` step 2d (16 MiB, Linux FUSE, second run) | 33810442 | 1004 | - |

## Tests

- crates/storage-engine/tests/siblings.rs (manual clock, memory backend): `durable_pack_of_a_sibling_gives_a_hit`, `ram_pack_gives_no_hit`, `no_siblings_no_hit`, `b_commit_names_the_pack_of_a` (A21), `a_closed_writer_leaves_the_set` (close and drop).
- crates/slicefs/src/opener.rs: `one_sibling_set_for_each_location` (same set for one location, two sets for two, none with `share_dedup(false)`).
- crates/slicefs/src/store_host.rs: `stored_once` (both settings).
- scripts/docker-linux-test/multi-mount.sh step 2d: `stats-while-mounted`, `same-a`, `same-a-commit`, `same-b`, `same-b-commit`, `stored-once`, `same-b-sha`.

## Checks run

- `cargo test -p storage-engine --features conformance --test siblings`: 5 passed.
- `cargo test -p storage-engine`: exit 0 (43 test binaries ok).
- `cargo test -p slicefs --lib -- store_host:: opener:: app::`: 35 passed; whole `cargo test -p slicefs --lib`: 641 passed (sharing on by default).
- `cargo +1.100.0 clippy --locked --workspace --all-targets -- -D warnings -D clippy::allow_attributes_without_reason`: exit 0.
- `scripts/storage-inventory.sh --gate`, `scripts/time-inventory.sh --gate`: exit 0; unsafe count ok.
- `run.sh multi-mount`: first run FAIL at `gc-runs-one-root` only (see below); second run on the same tree: `RESULT multi-mount: PASS`.

## Deviations from Plan

**1. [Rule 1 - test shape] The A21 test closes B before the collector rounds.** With B live, a round on the manual clock waits for B to answer, and nothing moves the clock. The test now shows "the commit of B names the pack of A, and the collector keeps it after A ended with no publish". It does not show the window between the hit of B and its commit while A dies; the engine conformance tests of A21 and A22 cover the protocol there.

**2. [Flake seen once] `gc-runs-one-root` failed one time** in the first `run.sh multi-mount` run, with all other steps ok. The step sent the output of `slicefs gc` to /dev/null, so the cause is not known (a refusal, or a round longer than 60 s). The next run passed. The step now keeps the output and prints it on a failure. Issue #741 filed the same day.

## Cost

Each put that the own index of a writer does not find now asks the other writers of the store in the process: one index lookup under the state lock of each sibling. With one root there is no sibling and no extra lock.

## Known Stubs

None.

## Threat Flags

None new: T-60-17 (only written packs answer; `load_pack` reads the table from the store and applies the condemned/doomed rules; the hit is noted), T-60-18 (leaf set lock, one sibling state at a time, never with the own state) and T-60-19 (weak handles only) are mitigated as planned.

## Self-Check: PASSED

- Files and commits of this plan: FOUND (checked with git merge-base --is-ancestor).
