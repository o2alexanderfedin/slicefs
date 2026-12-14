# Phase 41 limits

The limits of the owner (CONTEXT, "Owner decisions after research / Limits"):

- Peak RSS below 512 MiB (the Linux cap `CRASH_CAP_MIB` of the crash runs).
- The open of a 10 GB store below 10 s.
- A fixed pack buffer of 32 MiB is allowed (64 MiB packs for the 16 MiB chunk profile).

If a limit fails on the real mount, a local index cache comes into this phase.
Plan 41-27 measured the real mount and made the decision (section "Real mount (plan 41-27)"); the numbers in this
file are the early ones.

## Engine front (plan 41-10)

Measured on the front (`EngineStore` on a directory), not on a mount. Test
`crates/chunk-store/tests/front_limits.rs`, run 2026-12-04, release build,
Linux in Docker (OrbStack VM: 32 CPUs, 16 GB RAM, the data volume on a virtual
block disk). The store is written in four sessions of four threads, so the
packs come from more than one writer. The open is in a new process, with a warm
page cache (the store was just written), and reads one object.

```text
LIMITS store_gib=10 profile=default open_s=2.58 write_peak_rss_mib=130 open_peak_rss_mib=27
LIMITS store_gib=10 profile=1M/4M/16M open_s=0.03 write_peak_rss_mib=342 open_peak_rss_mib=12
```

Profile `default` has 8 KiB objects (about 1.3 million of them). Profile
`1M/4M/16M` has objects that are chunks of that profile, with 64 MiB packs.

Verdicts:

```text
open of a 10 GB store, profile default: 2.58 s of 10 s. PASS
open of a 10 GB store, profile 1M/4M/16M: 0.03 s of 10 s. PASS
peak RSS of the write of a 10 GB store, profile default: 130 MiB of 512 MiB. PASS
peak RSS of the write of a 10 GB store, profile 1M/4M/16M: 342 MiB of 512 MiB. PASS
```

Other numbers of this plan (same host):

- `front_16mib_chunks_8_writers_stay_below_512mib`: 8 writers, each with a
  window of 2 x 16 MiB, 16 MiB chunks, 64 MiB packs: peak RSS 459, 462 and 464
  MiB in three runs. Before the engine compressed big objects into one shared
  buffer the peak was 529 MiB, so this check FAILED at first (the output
  buffers of 8 compressions at the same time added about 80 MiB).
  PASS (limit 512 MiB), with 48 MiB or more of room.
- `front_streams_1gib_with_bounded_memory`: 1 GiB in, 256 MiB read back: the
  peak RSS is 113 MiB and does not grow after the warm-up (bound 160 MiB).

What these numbers do not say:

- The open time is with a warm page cache. A cold open reads the table of each
  pack (a few KiB at the end of each of about 160 packs of 64 MiB, or 320 of
  32 MiB, for 10 GB), so on a slow or remote backend it takes longer. Plan
  41-27 measures it on the real mount.
- The 8 writers keep the windows of the test, not those of `FileWriter`.
  Plan 41-28 repeats the check with `FileWriter`.
- A FAIL in this section would be an early warning only. There is none.

## Real mount (plan 41-27)

Measured on the real FUSE mount, on Linux in Docker (OrbStack VM), with
`scripts/docker-linux-test/limits.sh` (`run.sh limits`). A mount writes the
files, the daemon unmounts, the page cache of every file of the store is
dropped, and then `slicefs mount` is timed from the start of the command to a
ready mount point and one read of a file. The peak is `VmHWM` of the daemon.
The data is distinct seeded data. The release build is used. The write
throughput of the 1,000-file runs is limited by the shell that makes each file,
not by the mount.

Host facts (`docker info`): 32 CPUs, 15.68 GiB memory. The data volumes are on
a virtual block disk.

### First result: a limit failed

The first run of the case that the owner order names (8 files at the same time,
16 MiB chunks, directory store, 10 GiB) gave this line:

```text
LIMITS backend=dir profile=1M/4M/16M writers=8 store_gib=10 open_s=0.19 write_peak_rss_mib=684 open_peak_rss_mib=15 files=8 open_warm_s=0.15 write_s=65 page_cache=dropped
```

A run of 5 GiB with a trace of the daemon gave 657 and 668 MiB. The trace shows
the cause. The mount clones the write buffer of a file at each write step
(`SliceFsFilesystem::stream_step`). The buffer of a `FileWriter` was up to
2 x max bytes (32 MiB at 16 MiB chunks), so each of the 8 files held two
buffers: 8 x 2 x 33 MiB, plus 3 packs of 64 MiB. The test of plan 41-25 wrote
through `FileWriter` only, so it did not see this.

The cure (commit `fix(41-27)`): the buffer is a list of 1 MiB blocks. A clone
shares the full blocks and copies the last one only. A chunk is cut as soon as
max bytes are held (the first chunk of FastCDC ends within max bytes). A chunk
above 1 MiB is copied into one scratch buffer of the process. The chunk keys do
not change: tests compare the key with the key of FastCDC on the whole data,
for 3 profiles, random write sizes and a clone at each step. The limit stays 512 MiB.

### Result lines after the cure (10 GiB each)

```text
LIMITS backend=dir profile=default writers=1 store_gib=10 open_s=1.15 write_peak_rss_mib=86 open_peak_rss_mib=18 files=1000 open_warm_s=1.13 write_s=183 page_cache=dropped hash=blake3-256
LIMITS backend=versitygw profile=default writers=1 store_gib=10 open_s=1.33 write_peak_rss_mib=98 open_peak_rss_mib=32 files=1000 open_warm_s=1.30 write_s=272 page_cache=dropped hash=blake3-256
LIMITS backend=dir profile=1M/4M/16M writers=8 store_gib=10 open_s=0.22 write_peak_rss_mib=246 open_peak_rss_mib=16 files=1000 open_warm_s=0.13 write_s=58 page_cache=dropped hash=blake3-256
LIMITS backend=dir profile=1M/4M/16M writers=8 store_gib=10 open_s=0.19 write_peak_rss_mib=319 open_peak_rss_mib=15 files=8 open_warm_s=0.15 write_s=54 page_cache=dropped hash=blake3-256
LIMITS backend=versitygw profile=1M/4M/16M writers=8 store_gib=10 open_s=0.45 write_peak_rss_mib=327 open_peak_rss_mib=28 files=8 open_warm_s=0.36 write_s=169 page_cache=dropped hash=sha256
```

Two-machine runs with the Boost 1.85.0 tree (plan 41-26), run again with the
new code:

```text
TWO ok server=versitygw tree=boost hash=518ecdfb8c38912acd9fadf160093312d6d10023aacc9affc3eb89c87a2c293d remount_s=1.03 follow_s=2.1 packs_before=2 packs_after=30 m1_peak_rss_mib=151 m2_peak_rss_mib=57
TWO ok server=rustfs tree=boost hash=518ecdfb8c38912acd9fadf160093312d6d10023aacc9affc3eb89c87a2c293d remount_s=0.81 follow_s=0.9 packs_before=2 packs_after=30 m1_peak_rss_mib=151 m2_peak_rss_mib=57
```

### Verdict (`limits.sh verdict`, copied from the output)

```text
open dir (default, 1 writers, 1000 files) 1.15 s < 10 s PASS
write_peak_rss dir (default, 1 writers, 1000 files) 86 MiB < 512 MiB PASS
open_peak_rss dir (default, 1 writers, 1000 files) 18 MiB < 512 MiB PASS
open versitygw (default, 1 writers, 1000 files) 1.33 s < 10 s PASS
write_peak_rss versitygw (default, 1 writers, 1000 files) 98 MiB < 512 MiB PASS
open_peak_rss versitygw (default, 1 writers, 1000 files) 32 MiB < 512 MiB PASS
open dir (1M/4M/16M, 8 writers, 1000 files) 0.22 s < 10 s PASS
write_peak_rss dir (1M/4M/16M, 8 writers, 1000 files) 246 MiB < 512 MiB PASS
open_peak_rss dir (1M/4M/16M, 8 writers, 1000 files) 16 MiB < 512 MiB PASS
open dir (1M/4M/16M, 8 writers, 8 files) 0.19 s < 10 s PASS
write_peak_rss dir (1M/4M/16M, 8 writers, 8 files) 319 MiB < 512 MiB PASS
open_peak_rss dir (1M/4M/16M, 8 writers, 8 files) 15 MiB < 512 MiB PASS
open versitygw (1M/4M/16M, 8 writers, 8 files, sha256) 0.45 s < 10 s PASS
write_peak_rss versitygw (1M/4M/16M, 8 writers, 8 files, sha256) 327 MiB < 512 MiB PASS
open_peak_rss versitygw (1M/4M/16M, 8 writers, 8 files, sha256) 28 MiB < 512 MiB PASS
peak RSS boost versitygw m1_peak_rss_mib 151 MiB < 512 MiB PASS
peak RSS boost versitygw m2_peak_rss_mib 57 MiB < 512 MiB PASS
peak RSS boost rustfs m1_peak_rss_mib 151 MiB < 512 MiB PASS
peak RSS boost rustfs m2_peak_rss_mib 57 MiB < 512 MiB PASS
LIMITS VERDICT PASS
```

Every limit holds. The local index cache stays deferred (CONTEXT, Deferred
Ideas), because every limit holds. The biggest peak is 327 MiB (8 files, 16 MiB
chunks, SHA-256, VersityGW), 185 MiB below the limit. The open of a 10 GiB
store takes 1.33 s at most, with the page cache dropped. The written data was
read back and compared for the first and the last file of each run.
