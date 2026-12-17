# Phase 55: Decoded-chunk slot and cold-read measurement - Context

**Gathered:** 2026-12-15
**Status:** Ready for planning

<domain>
## Phase Boundary

A chunk larger than the request is decoded and checked once, not once for each READ (READ-04). The cold-read rows of docs/research/io-performance.md are measured again and show the full gain of R1 (READ-05). Depends on Phase 54 (batched read plan and `Buffers` pool); it starts after Phase 54 is merged. A one-chunk slot exists today in `FileReader` (chunk-store/src/file.rs:397) per inode, with no byte cap (64 entries, cleared all at once, worst case about 1 GiB with 16 MiB chunks), and a READ that finds the reader busy decodes again. This phase keeps the slot alive through the Phase 54 rewrite, bounds it and proves it.

</domain>

<decisions>
## Implementation Decisions

### Trust policy
- The slot holds only bytes that passed the hash check when they were decoded. A READ served from the slot does not hash the chunk again; memory is trusted. Each fetch from a pack is still always checked. — **Reversibility:** one-way — it sets the trust policy of the read path; the owner decided it.

### Measurement
- Measure on Linux Docker (OrbStack, `ab.sh`, same method as the existing rows: drop caches, `dd bs=1M`, CPU from /proc stat, VmHWM, 3 rounds, 256 MiB, random and text, pools on and off) AND on macOS: a first macOS FUSE-T/FSKit baseline on the host, with fresh mount names and short timeouts, with its method written next to the numbers (macOS has no /proc, so the CPU and peak-RSS method must be stated, for example `/usr/bin/time -l` or `ps`). The macOS rows are a new baseline and are not compared with the Linux rows.

### Decided autonomously
- [Slot] Q: "Where does the slot live after Phase 54?" → Selected: "per inode, carried into the Phase 54 read plan as a `Buffers` entry" — internal.
- [Slot] Q: "Memory bound?" → Selected: "a global byte cap on all slots (internal constant inside the pools budget) with eviction, replacing the 64-entry clear" — one constant, no public key. (Note of 55-07, review IN-01: the cap replaces the 64-entry clear as the bound of the slots only; the clear stays, because it bounds the node caches of the readers map, and it frees the slots of the entries too.)
- [Slot] Q: "Busy slot?" → Selected: "share the decoded chunk as `Arc<[u8]>` (or a shared pooled buffer), so a second READ in flight reuses the bytes without the reader lock (updates earlier decision D-07)" — internal.
- [Slot] Q: "When is the slot used?" → Selected: "only when the chunk is larger than the request; small chunks go through the plan directly" — internal.
- [Slot] Q: "Idle trim?" → Selected: "drop the slot when the file is released or the inode is evicted" — internal.
- [Switch] Q: "On/off switch?" → Selected: "the same single public `pools` key as Phase 54" — no new name.
- [Proof] Q: "How to show decoded once?" → Selected: "a decode counter test on a store with max chunk 16 MiB: N sequential 128 KiB READs in one chunk decode once; and 2 READs in flight on one inode (park one with `read_hook`) decode once; add slot hits/misses to the `pools:` line, keeping its existing parts so `ab.sh` still parses it" — tests and an additive stats part.
- [Rows] Q: "Which rows?" → Selected: "today's 4/8/32 KiB rows (random, text, pools on and off) plus a 16 MiB-chunk row (`--chunk-profile 1024/4096/16384`) that shows the slot gain" — doc rows.
- [RSS] Q: "Which RSS?" → Selected: "peak RSS of a fresh read-only mount that only reads, so write RSS does not hide it" — measurement method.
- [Script] Q: "Where to keep script and raw output?" → Selected: "under `research_notes/SliceFS IO performance/` next to `ab.sh` and `pools-codecs-ab-raw.txt`" — file location.

### Claude's Discretion
None.

</decisions>

<code_context>
## Existing Code Insights

### Reusable Assets
- `ChunkProfile` and `MAX_LIMIT` 16 MiB (object-core/src/lib.rs:58-147); `store create --chunk-profile MIN/AVG/MAX` (slicefs-cli/src/cli.rs:377); `Tuning::for_chunk_max` (storage-engine/src/store.rs:372).
- `PoolStats`, `Filesystem::pools_line()` (filesystem.rs:1803) printed at FUSE destroy (fuse_callbacks.rs:370).
- `read_hook` test hook (filesystem.rs:1338, 1615); `snap_file.rs:122` optional `reads: Arc<AtomicU64>` counter pattern.
- Tests: chunk-store/tests/file_tests.rs, profile_tests.rs, file_writers_memory.rs.
- Bench: `research_notes/SliceFS IO performance/ab.sh` (Linux only), `pools-codecs-ab-raw.txt`; scripts/macos-mount-test/ for host mounts.

### Established Patterns
- The `pools` key: `HostConfig.pools` (config.rs:30), wired in app.rs:327.
- Pool rules in io-performance.md 9.2 (byte cap inside one global budget, return by drop, no bytes of one file visible to another, trim when idle, counters).

### Integration Points
- `Filesystem.readers` per inode map (filesystem.rs:1298, `read_root` :3184-3212) and the cold private reader path; Phase 54 changes this path.
- `FileReader` slot (chunk-store/src/file.rs:391-485).

</code_context>

<specifics>
## Specific Ideas

- Run the measurements on a quiet machine, after Phase 54 is merged, so the ms/MiB numbers mean something. Record numbers as measured; say whether the target of about 1 ms/MiB is met.
- Each row records daemon CPU in ms/MiB and peak RSS, and compares with the earlier rows.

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

- A shared decoded-chunk LRU across files keyed by chunk id (would touch the rule that no bytes of one file are visible to another).
- Per-pool public switches.

</deferred>
