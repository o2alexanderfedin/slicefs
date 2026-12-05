# Phase 41 limits

The limits of the owner (CONTEXT, "Owner decisions after research / Limits"):

- Peak RSS below 512 MiB (the Linux cap `CRASH_CAP_MIB` of the crash runs).
- The open of a 10 GB store below 10 s.
- A fixed pack buffer of 32 MiB is allowed (64 MiB packs for the 16 MiB chunk profile).

If a limit fails on the real mount, a local index cache comes into this phase.
Plan 41-27 measures the real mount and makes the decision; the numbers in this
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
