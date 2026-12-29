# S3 repeated-read diagnostic: writable vs immutable FUSE mounts

December 29, 2026. Follow-up to [same-S3 ZeroFS comparison](mounted-zerofs-s3-benchmark.md), [#800](https://github.com/o2alexanderfedin/slicefs/issues/800) and [#889](https://github.com/o2alexanderfedin/slicefs/issues/889). The question is whether closing and reopening the same file causes duplicated remote reads, and whether the already-merged scheduler can prevent them. This test isolates one SDK executable and a small header instead of measuring build or whole-tree validation together.

## Design

SliceFS v2.9.2, Go 1.23.5 Linux x86-64 SDK, same seeded store on a fresh isolated VersityGW 1.11.0 gateway. One immutable tag (sdk) and writable branch (bench) pointing to the same seeded revision. Actual Linux FUSE mounts on Mac Pro, each with fresh local state and two workers. 2×2: scheduler off (unset) or on (SLICEFS_IO_MIB=96), writable branch or fixed immutable tag (not a following read-only branch). Two reversed-order rounds. Hash exact executable bytes and a small SDK header on first read, repeat on same descriptor after seek, then close and reopen from a fresh process. No full-tree traversal before first use. Actual mounted permissions, branch/tag identities and all hashes checked. Count SliceFS FUSE read callback ENTRY from SLICEFS_FUSE_TRACE=1, gateway access log records per window, and loopback HTTP range observation from tcpdump/tshark. All eight arms passed, no kernel capture drops. Capture is private and contains only synthetic workload credentials; public output is normalized aggregates, no raw capture or paths.

## Executable results

Each cell is round 0 / round 1; AS-IS source and mounted file size ~13.4 MB. Elapsed means of two instrumented rounds shown as context, not an uninstrumented latency benchmark.

| Configuration | First read GET | Same-FD repeat GET | Fresh process reopen GET | Exact distinct key+range pairs seen previously on reopen |
|---|---:|---:|---:|---:|
| Writable, scheduler off | 250 / 250 | 0 / 0 | 238 / 237 | 117 / 109 |
| Writable, scheduler on | 252 / 252 | 0 / 0 | 236 / 239 | 113 / 119 |
| Fixed tag, scheduler off | 133 / 135 | 0 / 0 | 0 / 0 | 0 / 0 |
| Fixed tag, scheduler on | 133 / 132 | 0 / 0 | 0 / 0 | 0 / 0 |

All executable first reads have 103 FUSE callbacks. Same-descriptor rereads have zero in all arms. Writable fresh reopen again has 103; fixed tag fresh reopen has zero. Fresh reopen instrumented means 454/460 ms writable (off/on), 82/77 ms fixed tag (off/on). For writable reopen the gateway records 238–239 per arm, matching 236–239 HTTP GETs in capture; one to three differences can be window edges / connection decode. Observed matching key+Range pairs prove repeated ranges, not simply repeated object keys; they count distinct tuples, not number of duplicate operations or unique bytes. Each actual captured executable GET in these windows addresses a pack range. The small-header windows have fewer HTTP-decoded requests than gateway records; use gateway counts and callback counts instead, do not infer zero network traffic from capture absence. No physical transferred bytes claim, and the large whole-phase GET count in #888 cannot be attributed solely to this one measured behavior.

## Root cause and next step

Tagged [SliceFsFilesystem::open_flags()](https://github.com/o2alexanderfedin/slicefs/blob/v2.9.2/crates/slicefs/src/filesystem.rs#L2088-L2102) explicitly returns no KEEP_CACHE on writable mounts; fixed commits retain kernel pages across open, following mounts use direct I/O. The measured same-descriptor versus reopen contrast on an unchanged file and the fixed-tag result independently confirm kernel page cache reuse is the principal differentiator in this isolated reopen experiment. The scheduler alone does not fix writable reopen; fixed read-only mount is the existing practical configuration when a pinned revision is sufficient. #889 tracks an opt-in coherent writable-reopen policy; do **not** enable KEEP_CACHE unconditionally on mutable or following views. Must verify inode generation and all write/truncate/mmap/rename/unlink/branch refresh/held handle coherence, crash and durability. Consider a bounded daemon immutable-range cache separately if kernel policy is insufficient. Next measure matched entire SDK workflow, scheduler on/off and writable vs fixed mount, with cold/warm and payload/index/metadata metrics.

## Reproduce

Use the same pinned gateway image/version and isolated FUSE environment described in [the same-S3 benchmark](mounted-zerofs-s3-benchmark.md). The harness verifies SHA-256 for the SliceFS v2.9.2 Linux release archive and the Go 1.23.5 SDK before using either; the VersityGW 1.11.0 binary is supplied at `/usr/local/bin/versitygw`. It requires a fresh isolated Linux x86-64 container with a private mount namespace, actual `/dev/fuse`, permission to capture only its own loopback interface, and no host Docker socket. Never run packet capture against an external or production endpoint. Mount [harness directory](../../benchmarks/real-workloads/s3-read-windows) into child at /input, with real /dev/fuse, tcpdump and tshark installed and loopback-only gateway. Set WORKROOT to fresh isolated scratch, BENCH to shared fixture helper (the read-window harness downloads the single verified SDK directly), invoke read-windows.sh. On exit remove synthetic pcap/raw records from scratch; report only normalized output. This was the actual qualified harness, not a new default. See [raw normalized per-window measurements](data/s3-read-windows-2026-12-29.json).
