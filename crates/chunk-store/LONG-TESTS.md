# Long tests of chunk-store

Long tests use the explicitly scheduled `extended-tests` feature. The peak of memory counts on
Linux only, so run these in Docker (the host, macOS, keeps freed memory). Each
run needs its own process: the tests set the peak of the process before they
measure, and run one after the other.

The command form (the data volume is for the big stores; remove it after the
run with `docker volume rm sf41-limits-data`):

```text
docker run --rm --name sf41-limits -v "$PWD":/src:ro -v slicefs-target:/target \
  -v sf41-limits-data:/data -e CARGO_TARGET_DIR=/target -e SLICEFS_LIMITS_DIR=/data \
  slicefs-fusetest bash -c 'cd /src && cargo test -q --release -p chunk-store --features extended-tests \
  --test <file> -- --nocapture'
```

| Name | Command (the part after `--`) | Time guess | Status |
| ---- | ----------------------------- | ---------- | ------ |
| `front_streams_1gib_with_bounded_memory` | `--test front_bounded_memory -- --nocapture front_streams_1gib` | 10 s | RUN 2026-12-04: 1024 MiB in, 256 MiB read back; grew 0 MiB after the warm-up, peak RSS 113 MiB (bound 160 MiB) |
| `front_open_of_a_10gb_store` | `--test front_limits -- --nocapture` (env `SLICEFS_LIMITS_PROFILE=default` or `1M/4M/16M`, `SLICEFS_LIMITS_GIB=10`) | 45 s per profile | RUN 2026-12-04: see `41-LIMITS.md` |

## front_streams_1gib_with_bounded_memory

`tests/front_bounded_memory.rs`. It streams 1 GiB of distinct 8 KiB objects
through `EngineStore` on a directory (default tuning: 32 MiB packs, 2 seals in
flight), reads 256 MiB back in a random order, and checks that the peak memory
grows by less than `(1 + seals_in_flight) x 32 MiB + 64 MiB` (160 MiB). A first
stream of 256 MiB makes the buffers that stay, and the peak is set to the size
of the process after it. The gate form, `front_streams_64mib_with_bounded_memory`
(4 MiB packs, 64 MiB in, bound 28 MiB), runs with every `cargo test`. It prints
`FRONTMEM total_mib=<n> back_mib=<m> grew_mib=<g> peak_rss_mib=<p>`.

The gate also holds `front_16mib_chunks_8_writers_stay_below_512mib` (owner
order of 2026-12-04): 8 threads each cut a 64 MiB stream with the 1/4/16 MiB
profile (64 MiB packs) and put the chunks through one front. On Linux the peak
RSS must stay below 512 MiB. It prints `BIGCHUNK peak_rss_mib=<n> grew_mib=<g>`.
RUN 2026-12-04 on Linux in Docker (release): 459, 462 and 464 MiB in three runs
(529 MiB before big objects shared one compression buffer).

## front_open_of_a_10gb_store

`tests/front_limits.rs`. It writes a store of `SLICEFS_LIMITS_GIB` GiB (10 by
default) in four sessions of four threads each, through `EngineStore`, then
opens the store in a child process and reads one object. It prints one line:

```text
LIMITS store_gib=<g> profile=<p> open_s=<t> write_peak_rss_mib=<m> open_peak_rss_mib=<o>
```

With `SLICEFS_LIMITS_PROFILE=default` the objects are 8 KiB. With
`1M/4M/16M` the objects are the chunks of that profile (most of them several
MiB, the biggest 16 MiB). The open time is with a warm page cache: the store
was just written.
