# Long tests of the engine

Long tests use the explicitly scheduled `extended-tests` feature. The peak of memory counts on
Linux only, so run these in Docker (the host, macOS, keeps freed memory).

## big_objects_memory_1gib

`tests/big_objects.rs`. It streams 1 GiB of distinct 16 MiB objects through one
writer (`Tuning::for_chunk_max(16 << 20)`: 64 MiB packs, 2 seals in flight,
2 large seals in flight) and reads 256 MiB back in a random order. The growth
of the peak resident memory must stay below `(1 + seals_in_flight) x 64 MiB +
large_slots() x (16 MiB + 102) + 64 MiB` (about 288 MiB), and below the
owner's 512 MiB. `big_objects_memory_256mib_of_4mib_chunks` runs the same
check with 4 MiB chunks (no 16 MiB chunks). The large slots come from a budget
of 32 MiB (`Tuning::large_slots`): 2 slots for 16 MiB chunks, 8 for 4 MiB
chunks. These tests use the default of
`Tuning::background_uploads` (on since plan 57-07);
`big_objects_memory_256mib_of_4mib_chunks_background` and
`big_objects_memory_256mib_of_4mib_chunks_upload_on_put` set it on and off. The test runs itself again in a process of its own,
so the peak of other tests does not count. The gate form,
`big_objects_memory_256mib`, runs with every `cargo test`.

```text
docker run --rm -v "$PWD":/src:ro -v slicefs-target:/target -e CARGO_TARGET_DIR=/target \
  slicefs-fusetest bash -c 'cd /src && cargo test -q --release -p storage-engine --features extended-tests \
  --test big_objects -- --nocapture big_objects_memory_1gib'
```

The test prints `BIGMEM total_mib=<n> grew_mib=<m>`.

| Date | Result |
| ---- | ------ |
| 2026-12-04 | RUN 2026-12-04: grew 160 MiB (1024 MiB streamed, release build, Linux in Docker). The 256 MiB gate form grew 160 MiB. |
