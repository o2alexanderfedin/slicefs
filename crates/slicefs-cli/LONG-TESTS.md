# Long tests of slicefs-cli

A long test is `#[ignore]`. You run it by hand. The peak of memory is valid on
Linux only, because the host (macOS) keeps freed memory. Run these tests in
Docker.

The tests need the cargo feature `s3` and an S3 emulator (VersityGW or RustFS).
`scripts/storage-s3/emulator.sh` starts a server and sets the variables that
the tests read. The script skips the long tests by name.

| Name | Command (the part after `--`) | Time guess | Status |
| ---- | ----------------------------- | ---------- | ------ |
| `front_streams_1gib_on_s3_with_bounded_memory` | `--ignored --nocapture --test-threads 1 front_streams_1gib` | 1 min | RUN 2026-12-06 on Linux in Docker (debug build), VersityGW and RustFS: 1024 MiB in, 256 MiB read back. The memory grew by 4 MiB after the warm-up. Peak RSS was 96 and 95 MiB (bound: 160 MiB). |

## front_streams_1gib_on_s3_with_bounded_memory

The test is in `tests/s3_front_tests.rs`. It sends 1 GiB of different 8 KiB
objects through a front (`ChunkStore`) on a new S3 store. The tuning is the
default: 32 MiB packs and 2 seals in flight. The test reads 256 MiB back in a
random order. It checks that the peak memory grows by less than
`(1 + seals_in_flight) x 32 MiB + 64 MiB` (160 MiB). A first stream of 256 MiB
makes the buffers that stay.

The gate form is `front_streams_64mib_on_s3_with_bounded_memory` (4 MiB packs,
64 MiB in, bound 28 MiB). It runs in the emulator lane. Both tests print
`FRONTMEM s3 total_mib=<n> back_mib=<m> grew_mib=<g> peak_rss_mib=<p>`.

For the Linux run in Docker, the server and the test container must be on one
Docker network. This is the command form. Remove the container and the network
after the run.

```text
docker network create sl-s3
docker run -d --name sl-s3-emu --network sl-s3 -e RUSTFS_ACCESS_KEY=storage-access-key \
  -e RUSTFS_SECRET_KEY=storage-secret-key -e RUSTFS_CONSOLE_ENABLE=false <image from emulator.sh> /data
docker run --rm --network sl-s3 -v "$PWD":/src:ro -v slicefs-target:/target -e CARGO_TARGET_DIR=/target \
  -e S3_LANE_ENDPOINT=http://sl-s3-emu:9000 -e S3_LANE_ACCESS_KEY=storage-access-key \
  -e S3_LANE_SECRET_KEY=storage-secret-key -e AWS_ACCESS_KEY_ID=storage-access-key \
  -e AWS_SECRET_ACCESS_KEY=storage-secret-key -e AWS_REGION=us-east-1 slicefs-fusetest \
  bash -c 'cd /src && cargo test -q -p slicefs-cli --features s3 --test s3_front_tests -- --ignored --nocapture --test-threads 1 front_streams_1gib'
docker rm -f -v sl-s3-emu; docker network rm sl-s3
```
