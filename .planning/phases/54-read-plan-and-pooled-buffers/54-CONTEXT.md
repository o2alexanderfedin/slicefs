# Phase 54: Read plan and pooled buffers - Context

**Gathered:** 2026-12-15
**Status:** Ready for planning

<domain>
## Phase Boundary

Each FUSE READ is served from one batched plan, with pooled buffers, a hash check in place and an iovec reply (issue #648, slice 2 of docs/research/io-performance.md 9.7, step 2 of 8.5; requirements READ-01, READ-02, READ-03). The chunks of a request join into 1-2 extents for each pack, limited to the request plus one chunk. Reply and extent buffers come from a `Buffers` pool that `App` injects, with a cap on idle bytes. The bytes that reads return and the hash check stay the same. The format-11 fixture check of Phase 52 must pass on the new read path. The decoded-chunk slot and the new cold-read numbers are Phase 55.

</domain>

<decisions>
## Implementation Decisions

### Config switch
- One public key: the existing `pools` config key and `--pools true|false` flag switch `Codecs`, the new `Buffers` pool and (in Phase 55) the decoded-chunk slot together. No per-pool public keys. The help text and doc comment change to say it reuses memory between requests. — **Reversibility:** costly — public config and CLI names that operators and `ab.sh` use; the owner chose the least surprise for a sysadmin.

### iovec reply
- Add vendored fuser patch 6: `ReplyData::data_iov(&[IoSlice])`, modelled on `ResponseIoctl` (vendor/fuser/src/ll/reply.rs), and list it in vendor/fuser/PATCHES.md. Uncompressed (kind 0) chunks go out from the extent buffer with no copy; decompressed chunks go into the reply buffer. FUSE-T `StreamSocket::send` must keep working (macOS smoke). — **Reversibility:** costly — one more patch to carry in the vendored dependency until upstream has all of them.

### Decided autonomously
- [Buffers pool] Q: "Shape and cap unit of the pool?" → Selected: "a byte-capped pool of `Vec<u8>` (new type in the `pools` crate) with 2-3 size classes (about request + one max chunk, and extent size); a buffer that grew past its class limit is dropped on return; stats are `PoolStats` plus held bytes" — internal API, no format or public name.
- [Buffers pool] Q: "Default idle cap?" → Selected: "about (workers + 2) x (128 KiB + max chunk), so 1.5-2 MiB with the 4/8/32 KiB profile; an internal constant, not a config key" — a constant can change in one place.
- [Check in place] Q: "API of the check in place?" → Selected: "new `pack::check_into` and `Codecs::decompress_into` (zstd `decompress_to_buffer`), kind 0 hashed in place; old `pack::check` stays as a thin wrapper for collect.rs and `from_buffer`" — new functions beside the old one.
- [Read plan] Q: "How are chunks joined?" → Selected: "a leaf cursor walks the tree once per READ and keeps the path nodes; one batched `read_many` per READ through both `Writer::get_many` and `Reader::get_many`; keep 3 retries per extent, the `LOOKS`/`relocate` loop, Corrupt to `LeaseLost`, the zero-chunk shortcut, the length checks, the snapshot-node path and the `FileReader.chunk` slot" — internal read path, bytes unchanged.
- [Read plan] Q: "Second READ in flight on one inode?" → Selected: "it no longer opens a cold private reader (filesystem.rs read_root `try_lock` path); it clones the cursor path so node loads stay cached" — internal change.
- [Read plan] Q: "Shared node cache (8.3 item 5)?" → Selected: "not in this phase; out of scope" — can be added later.
- [Buffer handoff] Q: "How does a pooled buffer cross layers?" → Selected: "`FileReader::read_into` / `ChunkStore::read_many_into`, and `DataResult::Ok` holds a pooled guard that owns an `Arc` to its pool; `test_read` keeps a `Vec` API for tests" — internal types.
- [Proof] Q: "How to prove syscalls?" → Selected: "`strace -f -c` of the daemon in Docker over a 256 MiB cold read for the doc row in io-performance.md 8.2, plus a counting `SharedPacks` wrapper test in CI that asserts at most 2 preads per pack per READ" — tests and doc rows.
- [Proof] Q: "How to prove copies?" → Selected: "test counters in the read path (bytes moved into reply and extent buffers), checked by a test; kernel copies argued in the doc" — test-only counters.
- [Safety] Q: "Reused buffer never returns bytes of another read?" → Selected: "a poison decorator in tests fills returned buffers, and a test shows no stale byte reaches a reply; keep safe Rust (resize only up to bytes written)" — test approach.
- [Scope] Q: "PR slices?" → Selected: "(1) byte pool + `Buffers` in `App` + stats + stale-bytes test; (2) `check_into`/`decompress_into`, no `to_vec`, one-changed-byte test; (3) leaf cursor + batched read + counting test; (4) fuser `data_iov` + trace + doc row. Slice 3 and later land only after the Phase 52 fixture check is merged in develop" — order only.
- [Scope] Q: "FSKit and tar view?" → Selected: "FSKit/FUSE-T shares the daemon code and is in scope for correctness via the existing macOS tests and FUSE-T smoke; no macOS numbers here; the tar view read path is out of scope" — scope line.

### Claude's Discretion
None.

</decisions>

<code_context>
## Existing Code Insights

### Reusable Assets
- `crates/pools/src/lib.rs`: `Pool<T>`, `Pooled<'p, T>` (borrows its pool), `BoundedPool<T>` (item cap), `NoPool<T>`, `PoolStats`, `Shrink`, `take_or`.
- `crates/storage-engine/src/codecs.rs`: `Codecs::new/pooled/none`, `DEFAULT_CODECS`, static `BIG_OUT` (doc 9.7 says no static).
- `vendor/fuser/src/ll/reply.rs` `ResponseIoctl` (many slices); `ChannelSender::send(&[IoSlice])` in channel.rs.
- Counting `SharedPacks` wrappers in storage-engine tests: dedup.rs:40, snapshot_publish.rs:41, collect_snapshots.rs:182, index_reads.rs:18.
- Changed-byte helpers: slicefs-cli/tests/common/mod.rs `damage_object`; storage-engine/tests/mem_shared.rs `damaged_pack_reads_as_corrupt_never_wrong_data`.
- `research_notes/SliceFS IO performance/ab.sh`, `rtrace.sh`, `prof.sh`; scripts/docker-linux-test/run.sh, read-bench.sh.

### Established Patterns
- DI composition root: `AppBuilder::codecs()`, `App::codecs()`, `build()` picks `Codecs::none()` when `config.host.pools == Some(false)` (app.rs:282-332); opener.rs sets `store.codecs`. `Buffers` follows the same pattern.
- Unmount stats line `pools_line()` (filesystem.rs:1803) that `ab.sh` greps.

### Integration Points
- FUSE `read` callback fuse_callbacks.rs:452-478, `reply.data` at :470; handlers.rs `DataResult::Ok(Vec<u8>)`.
- filesystem.rs `test_read` (:4075), `read_root` (:3189) with per-inode readers and the cold private reader at :3200.
- chunk-store/src/file.rs `FileReader::read` (:436-490), node cache (:423), slot (:397).
- chunk-store/src/engine.rs `ChunkStore::read` (:587); storage-engine writer.rs `get_many` (:1118), `from_buffer` (:2385); reader.rs `get_many` (:316), `read_located` (:522), `read_pack` (:560).
- storage-engine/src/pack.rs `check` (:141) and its callers in collect.rs.
- storage/src/shared_dir.rs pack `read_at` (:395) and the pack LRU.

</code_context>

<specifics>
## Specific Ideas

- Targets: about 24-32 syscalls and 3-4 copies per MiB of cold read (about 160 and 5 before). Target CPU 0.5-1.0 ms/MiB (today 3.1-6.0) is measured in Phase 55.
- The reply buffer needs about request + one chunk, because a READ that starts or ends inside a chunk must decode that whole chunk to check its hash.

Standing owner rules for every planner and executor of this phase:
- No `cargo fmt`. No bare `git stash`. No `pkill -f`, `pgrep -f` or `killall`.
- Linux FUSE tests run only in Docker (OrbStack). FSKit/FUSE-T tests run on the host, with fresh mount names and short timeouts.
- Every commit ends with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`.
- Coverage floor is 95.00. Store format 11 is frozen: no change to the bytes on disk.
- Tests use virtual time (injected clock, tokio pause), not real sleeps.
- Per-file daemon memory stays bounded, never O(file size).
- Docs go through af:plain (ASD-STE100) and docs-check.
- Never name the first user of SliceFS or the owner's work-side projects; say "a program that embeds SliceFS". No license talk, no home paths, no e-mail addresses in public text.
- Foreground commands stay under 600 s; background waits are bounded.
- Cure causes: do not raise timeouts or add retries to make a test pass.
- Never name a branch `ci/...`. PRs go into `develop`. No tags or releases.

</specifics>

<deferred>
## Deferred Ideas

- Shared node cache keyed by content id (io-performance.md 8.3 item 5).
- Digest-to-root manifest cache per READ (R2).
- Tar view read path.
- Per-pool public switches.

</deferred>
