# Requirements: SliceFS milestone v2.7

**Defined:** 2026-12-15
**Core Value:** High-ratio data deduplication that works transparently as a real, daily-driver filesystem.
**Milestone:** v2.7 Stable format, seed CLI and faster reads

## v2.7 Requirements

### Format stability (#156)

- [x] **FMT-01**: A format-11 fixture store (made by `v2.6.0`: files, a tag, a branch, a pack) is checked in. CI mounts it read-only on each PR, and its file bytes and hashes match a stored manifest.
- [x] **FMT-02**: A release that cannot read format 11 fails CI. Each format change after 11 comes with a read path or a conversion and a test against the fixture.
- [x] **FMT-03**: `docs/design/store-format.md` has a "Stability" section (frozen format number 11, release `v2.6.0`, the promise). The README "preview" note is replaced with the promise.

### Seed CLI (#623, #622)

- [x] **CLI-01**: `seed` always makes a tag, and `--name` is required. Without `--name`, `seed` fails with a clear message. Only `root create` makes a branch.
- [x] **CLI-02**: A repeated `seed` follows the table of #623: same name and same tree gives exit 0 and makes nothing; same name and another tree gives exit 1; another name and the same tree makes a new tag and prints a note on stderr.
- [x] **CLI-03**: `seed` into a path with no store fails with `no store; run slicefs store create`. The transition warnings of `v2.6.1` are removed. The docs and the operator guide show the new commands.
- [x] **CLI-04**: Idempotent seed. After `seed STORE SRC --name N` made tag N, each repeat of the same command changes nothing in the store (no new objects, refs or packs), exits 0, and prints the same text (no timestamps, run ids or timings in stdout or stderr). A test runs the command 3 times and compares runs 2 and 3 byte for byte, with the store file list.

### Read performance (#648)

- [ ] **READ-01**: Each FUSE READ is served from one batched plan: chunks are joined into 1-2 extents per pack, limited to the request plus one chunk. Target: about 24-32 syscalls and 3-4 copies per MiB.
- [ ] **READ-02**: Reply and extent buffers come from a `Buffers` pool injected through `App`, with a cap on idle bytes. A test shows that a reused buffer never returns bytes of another read.
- [ ] **READ-03**: The hash check runs in place (no `to_vec`), decompression writes into the reply buffer, and the reply is sent as an iovec.
- [ ] **READ-04**: A chunk larger than the request is decoded and checked once across READs, through a decoded-chunk slot.
- [x] **READ-05**: The cold-read rows of `docs/research/io-performance.md` are measured again (3 rounds, 256 MiB, random and text, `pools` on and off) and recorded with ms/MiB and peak RSS.

### Virtual time (carried from v2.6)

- [ ] **VT-02**: `storage-s3` tests use `tokio::time::pause()` and `advance()` in place of real sleeps (#632).
- [ ] **VT-03**: The tests in the #390 table run on the manual clock in process through `App`. A test stays on real time only when real processes, signals or a FUSE mount are its point, and then it waits for an event, not for a fixed time (#451, #466).

## Future Requirements

- `FOPEN_KEEP_CACHE` on writable Linux mounts with a coherence suite (R2, IO doc 8.5 step 3).
- Pool slices 3-6: request buffers in vendored fuser, `PackFiles` without the global mutex, `PackMaps`, `MemoryGovernor`.
- Write path W0-W4.
- #634 `--compression none` and a typed `Compression` API, #635.
- Operator CLI items #624, #625, #626; bugs #607, #608.

## Out of Scope

| Feature | Reason |
|---------|--------|
| A change to the hash check on read | Owner decision on the trust policy (IO doc 8.3 item 9) |
| A new store format or log record | Format 11 is frozen; W4 is a one-way door for the owner |
| Migration script (#155) | Deferred until users need it |

## Traceability

| Requirement | Phase | Status |
|-------------|-------|--------|
| FMT-01 | Phase 52 | Complete |
| FMT-02 | Phase 52 | Complete |
| FMT-03 | Phase 52 | Complete |
| CLI-01 | Phase 53 | Complete |
| CLI-02 | Phase 53 | Complete |
| CLI-03 | Phase 53 | Complete |
| CLI-04 | Phase 53 | Complete |
| READ-01 | Phase 54 | Pending |
| READ-02 | Phase 54 | Pending |
| READ-03 | Phase 54 | Pending |
| READ-04 | Phase 55 | Pending |
| READ-05 | Phase 55 | Complete |
| VT-02 | Phase 56 | Pending |
| VT-03 | Phase 56 | Pending |

**Coverage:**
- v2.7 requirements: 14 total
- Mapped to phases: 14
- Unmapped: 0

---
*Requirements defined: 2026-12-15*
