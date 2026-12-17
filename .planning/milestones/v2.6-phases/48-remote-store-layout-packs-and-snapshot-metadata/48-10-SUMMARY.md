---
phase: 48-remote-store-layout-packs-and-snapshot-metadata
plan: 10
subsystem: storage
status: complete
tags: [snapshot, s3, multipart, create-once, layout]
requires: [48-03, 48-04, 48-05, 48-08]
provides:
  - storage::SharedPacks::{snap_write, snap_read, snap_each, snap_remove} (required)
  - storage::SnapName, MAX_SNAP, check_snap, read_snap
  - S3 multipart upload of snapshot objects
  - storage::conformance::snap_objects
affects: [48-11, 48-12, 48-15]
tech-stack:
  added: []
  patterns: [create-once from a spool file, fixed copy buffer, part size that doubles every 1,000 parts, mark look after an unclear complete]
key-files:
  created:
    - crates/storage-engine/tests/snapshot_store.rs
  modified:
    - crates/storage/src/shared.rs
    - crates/storage/src/lib.rs
    - crates/storage/src/shared_dir.rs
    - crates/storage/src/mem_shared.rs
    - crates/storage/src/conformance.rs
    - crates/storage/tests/backends.rs
    - crates/storage/tests/mem_shared.rs
    - crates/storage-s3/src/shared.rs
    - crates/storage-s3/tests/stub.rs
    - crates/storage-s3/tests/common/stub.rs
    - crates/storage-s3/tests/emulator.rs
    - crates/storage-engine/src/conformance/sim.rs
    - crates/storage-engine/tests/seal.rs
    - crates/slicefs-cli/tests/crash_inproc/fault.rs
    - crates/metadata/tests/names_tests.rs
    - crates/metadata/tests/scrub_walk_tests.rs
    - crates/slicefs/src/backend/dir.rs
    - scripts/storage-inventory.sh
    - docs/design/storage-backends.md
    - docs/design/storage-many-writers.md
decisions:
  - "Snapshot object methods are required SharedPacks methods taking &std::fs::File; length check and positional reads live in storage (check_snap, read_snap)"
  - "S3 part size: 16 MiB for parts 1-1,000, doubling every 1,000 parts; an object of 5 TiB has no part above 4 GiB"
  - "S3 complete goes through settle (If-None-Match: *, mark look); create and part errors map as reads (no object can come from an unfinished upload)"
  - "Directory: temp/snap-<hex>.part, lock-snap only for exists check, mkdir, move and dir sync; a failed dir sync after the move is Ambiguous"
metrics:
  duration: "about 75 min"
  completed: 2026-12-11
actuals:
  tokens: 17585    # chars/4 of git diff plan_head_before..plan_head_after
  tasks: 3
  commits: 5
plan_head_before: 1357bcc27f7c84ae7ea2427f2c3ea2675dbfcd2b
plan_head_after: 01fe9da36011ac64b3e18935577d4df2478ba76b
---

# Phase 48 Plan 10: Snapshot objects in the backends Summary

The directory, memory and S3 backends store snapshot metadata objects at `snap/<h2>/<hex>`, written once from the builder's spool file with RAM that does not grow with the object; S3 uses a multipart upload with 16 MiB parts that double every 1,000 parts (reach above 5 TiB), `If-None-Match: *` on the complete and the mark rule after an unclear answer.

- PR: https://github.com/o2alexanderfedin/slicefs/pull/520 (head 01fe9da3, base develop, not merged; head contains origin/develop 1357bcc2)
- storage-s3.yml: run 48943333382 on 01fe9da3, **success** in all four jobs (S3 backend versitygw and rustfs, two machines versitygw and rustfs). `test snapshot_objects ... ok` (20 MiB multipart object, second write `AlreadyExists`) on both servers, so both honour `If-None-Match: *` on the complete.
- PR CI (run 48943328493): Linux, macOS and Release scripts pass; `gh pr checks 520` exit 0
- crash.yml (optional, not waited for): run 48943335806 on 01fe9da3
- Precondition: `decision pack-key = B` present on origin/develop store-format.md (1 line).

## Commits

| Hash | Message |
|------|---------|
| f4297eb9 | feat(48-10): snapshot objects in the backends at snap/<h2>/<hex> (#281) |
| ea04bd9f | test(48-10): failing stub tests of the S3 multipart upload (RED) |
| 6b21b846 | feat(48-10): S3 multipart upload of snapshot objects |
| fc520093 | test(48-10): one conformance contract for snapshot objects |
| 01fe9da3 | docs(48-10): snapshot objects in the backends, S3 multipart and the lifecycle rule |

## Final signatures

```rust
pub const MAX_SNAP: u64 = 5 << 40;
pub struct SnapName { pub key: PackKey, pub len: u64 }   // Display = key hex
trait SharedPacks {
    fn snap_write(&self, name: SnapName, from: &std::fs::File) -> Result<()>;
    fn snap_read(&self, name: SnapName, off: u64, buf: &mut [u8]) -> Result<usize>;
    fn snap_each(&self, f: &mut dyn FnMut(SnapName) -> Result<()>) -> Result<()>;
    fn snap_remove(&self, names: &[SnapName]) -> Result<()>;
}
pub fn check_snap(name: SnapName, from: &File) -> Result<()>;   // Unsupported: len 0, > MAX_SNAP, file len != name.len
pub fn read_snap(from: &File, off: u64, buf: &mut [u8]) -> Result<()>;
pub fn conformance::snap_objects(p: &dyn SharedPacks, dir: &Path, stray: &dyn Fn());
```

Rules: `snap_write` bytes `0..len` of the file; key there = `AlreadyExists`, nothing changes; unclear answer -> own mark Ok, other mark `AlreadyExists`, nothing `Ambiguous`. `snap_read` past the end gives 0; missing = `NotFound`. `snap_each` skips names of another form. `snap_remove` of a missing name is Ok.

Caller from 48-04: `SnapName { key: PackKey(spool.key.0), len: spool.len }`, `File::open(spool.path())`, and `SnapshotReader::open(|off, buf| { snap_read(...) == buf.len() }, len, hasher)`.

## Part size rule (S3)

`part_size(n) = 16 MiB << ((n - 1) / 1000)`: parts 1-1,000 16 MiB, 1,001-2,000 32 MiB, ... An object of 5 TiB ends before part 9,001, so its largest part is 4 GiB (S3 limit 5 GiB); 10,000 parts hold about 15.6 TiB. Objects of 16 MiB or less: one PUT. RAM: one part buffer (`Bytes`, cloned per retry with no copy). A 200 GB object reaches 128 MiB parts. Each part has the 120 s `CALL_LIMIT`, so 1 GiB parts need about 9 MB/s (documented).

## Forwarders

`FaultPacks` (slicefs-cli crash_inproc), `Counting` (metadata scrub_walk_tests), `HeldRemove` and `Timed` (metadata names_tests), `LoseFirstAnswer` (storage-engine seal.rs, not in the plan list). The simulator `Host` stores snapshot objects itself (map + `Work::SnapWrite` / `SnapRemove` through `change`, create-once in `apply`).

## Tests run (output lines)

- `cargo test -p storage-engine --test snapshot_store`: `test result: ok. 1 passed`; `directory: the reads got 213137 of 687358 bytes`, same for memory
- `cargo test -p slicefs --lib backend::dir`: `test result: ok. 7 passed`
- `cargo build --workspace --all-targets`: ok
- `cargo test -p storage-s3`: lib 5 passed (incl. `the_part_size_doubles_every_1000_parts`), stub 21 passed, emulator 4 ignored, tls 1, clock_adapter 2
- RED before Task 2: `a_big_snapshot_object_goes_up_in_parts`, `a_snapshot_key_is_created_once` FAILED with `Unsupported "no multipart upload yet"`
- `cargo test -p storage -p storage-s3 -p storage-engine`: exit 0, all result lines ok (incl. `snapshot_objects_in_a_directory`, `mem_shared_passes_the_snapshot_object_conformance`, `snapshot_object_conformance`)
- `cargo test -p storage-engine --lib conformance::sim`: 3 passed (new `snapshot_objects_in_the_sim`)
- `cargo test --workspace --no-fail-fast` on 01fe9da3 (covers metadata, slicefs, slicefs-cli, storage-cli): exit 0, 2478 passed, 0 failed, 29 ignored (161 result lines)
- `cargo clippy --workspace --all-targets`: no warning in changed files (pre-existing only: vendored fuser, prolly-bench whole.rs, slicefs-cli multi_handle_posix.rs)
- `RUST_STABLE=stable scripts/safety/clippy.sh`: `CLIPPY ... result=ok`, `UNSAFE files=35 tokens=144 result=ok`
- `scripts/storage-inventory.sh --self-test` and `--gate`: exit 0
- `python3 -I scripts/docs-check.py pages docs/design/storage-backends.md docs/design/storage-many-writers.md`: `pages: ok`

## Deviations from Plan

1. **[Rule 3] Ninth implementor `LoseFirstAnswer`** (`crates/storage-engine/tests/seal.rs`) not in the plan list; four forwarders added. Commit f4297eb9.
2. **[Rule 3] storage-inventory rule line** for `crates/storage-s3/src/shared.rs` and `crates/storage-engine/src/conformance/sim.rs` (fns `snap_write|upload_snap|send_parts`, text `std::fs::File`, host-local: the spool file). File reads are in `storage::read_snap`/`check_snap`, so only the type names hit.
3. **[Rule 3] `tests/common/stub.rs` accessors** (`open_uploads`, `parts`, `completes`, `object`) outside `files_modified`.
4. **[Rule 2] Extra tests:** `a_failed_part_aborts_the_upload` (also a 5 TiB + 1 sparse file refused with no request), `snapshot_objects_in_the_sim`, ignored emulator test `snapshot_objects` (20 MiB multipart) so `storage-s3.yml` covers multipart on real servers.
5. **Complete through `settle`** (as the old `finish`), not one send: after a lost answer with no object it can send the complete again; a lost answer that landed is found by the mark (the test asserts one complete).
6. **Create and part errors are read errors** (`Transient`/`TimedOut`/`Io`, not `Ambiguous`): no object can appear before the complete.
7. **Directory: failed dir sync after the move = `Ambiguous`** (the object is visible); no `.new` stage for snapshot objects. Part name `temp/snap-<hex>.part`; a dead part of the same key is cleaned and the create tried once more.
8. **Docs** (`storage-backends.md`, `storage-many-writers.md`; through af:plain): snapshot objects, part sizes, the 120 s per part limit, and the `AbortIncompleteMultipartUpload` note (it said the engine never makes multipart uploads).
9. **TDD:** the Task 1 tracer was written with the code and passed at the first run (no RED commit); Task 2 has a RED commit.
10. GSD state steps (STATE, ROADMAP, REQUIREMENTS, WINDOWS) skipped per the owner exec rules; this SUMMARY is not committed.

## Notes for 48-11 and 48-12

- Directory backend: a second live writer of the same snap key gets `AlreadyExists` from the `temp/snap-<hex>.part` name before the key exists (the pack path behaves the same way). `Transient` would be the exact answer. Keys include the origin, so this needs one writer that writes one key twice at the same time.
- `MemShared`: the snap methods ignore the fault switches, holds, space limit and crash. If 48-11 needs switches, each new `pub fn` must go into the inventory lists.
- `SharedDir::snap_read` opens the file on each call (no cache).

## Known Stubs

None. Nothing in the engine calls the methods yet (by plan: 48-11 writes, 48-12 collects).

## Threat Flags

None new. T-48-15 (one part buffer, abort on each error, lifecycle note) and T-48-16 (create-once on all backends, mark rule, strict listing) mitigated and tested.

## Issues filed

None. No flake seen.

## Self-Check: PASSED

Checked after the final edit:
- crates/storage-engine/tests/snapshot_store.rs present at 01fe9da3 (FOUND)
- `git merge-base --is-ancestor` FOUND for f4297eb9, ea04bd9f, 6b21b846, fc520093, 01fe9da3
- origin/feature/48-10-snapshot-object-store = 01fe9da3; PR #520 open into develop; `git merge-base --is-ancestor origin/develop HEAD` exit 0
