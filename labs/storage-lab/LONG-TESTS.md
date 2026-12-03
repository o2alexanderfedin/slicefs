# Long tests of the storage lab

This is the one list of the runs by hand.

- The owner permits a long run first.
- A result is written here with the date, the commit and the host load.
- Nothing here counts as passed before that.

Run every command from the root of the repository. The race, the smoke and the
S3 tests need Docker. Each server is one container with a fixed name
(`slicefs-lab-versitygw` or `slicefs-lab-rustfs`) and is stopped by that name.
The script has the image of each server (VersityGW 1.11.0 is the main server,
RustFS 1.0.7 is the second one).

| Id | Requirement | Command | Time guess | Status |
|---|---|---|---|---|
| race-versitygw | LAB-06 | `labs/storage-lab/scripts/emulator.sh race versitygw` (it starts and stops the server) | 10 min | NOT RUN |
| race-rustfs | LAB-06 | `labs/storage-lab/scripts/emulator.sh race rustfs` (it starts and stops the server) | 10 min | NOT RUN |
| smoke-versitygw | LAB-06 | `labs/storage-lab/scripts/emulator.sh smoke versitygw` (it starts and stops the server) | 1 min | NOT RUN |
| smoke-rustfs | LAB-06 | `labs/storage-lab/scripts/emulator.sh smoke rustfs` (it starts and stops the server) | 1 min | NOT RUN |
| world-versitygw | LAB-06 | The three commands of "The S3 world" below, with `SERVER=versitygw` | 1 min | Passed one time in the smoke of plan 05: 2026-12-03, the code of `d5a5595`. The host load was not written down, so this is not a kept result |
| world-rustfs | LAB-06 | The three commands of "The S3 world" below, with `SERVER=rustfs` | 1 min | As the row above |
| payload-1gib | LAB-02 | `cargo +1.100.0 test --release --manifest-path labs/storage-lab/Cargo.toml -p lab-world --test payload_rss -- --ignored --exact payload_on_disk_1gib --nocapture` | 1 min; 2 GiB of temporary disk | NOT RUN |
| memory-1gib | LAB-04 | `cargo +1.100.0 test --release --manifest-path labs/storage-lab/Cargo.toml -p lab-conformance --test bounded_memory -- --ignored --exact bounded_memory_1gib` (plan 03 adds this test) | 5 min | NOT RUN |
| bench-mem | LAB-05 | The 32 rows of `labs/storage-lab/crates/bench/LONG-TESTS.md` | see there | NOT RUN |
| bench-s3-20ms | LAB-05, LAB-06 | The command of "The bench on S3" below, with `MS=20`, one time for each workload | 1 day | NOT RUN |
| bench-s3-80ms | LAB-05, LAB-06 | The command of "The bench on S3" below, with `MS=80`, one time for each workload | 2 days | NOT RUN |

LAB-06 and criterion 4 of Phase 38 stay open until both race rows have a result; the result chooses the emulator (exactly one winner on each server).

## The S3 world

```sh
eval "$(labs/storage-lab/scripts/emulator.sh start "$SERVER")"
cargo +1.100.0 test --manifest-path labs/storage-lab/Cargo.toml -p lab-s3-world --test emulator -- --ignored
labs/storage-lab/scripts/emulator.sh stop "$SERVER"
```

The tests are `s3_world_smoke` and `stub_root_after_objects_on_s3`. Their small
twins in the gate are `the_whole_world_on_a_tiny_server` and
`the_stub_on_a_tiny_server`.

## The bench on S3

Start and stop the server as above. These runs also wait for the freeze of
PREREG.md (BASE-03). The rules and the variables `OUT`, `REV` and `BOOST_TREE`
are in the list of the bench. `RUN` is a new name for each run and `W` is the
workload: w1, w2, w3, w4-full, w4-online, w5, n1 or d3.

```sh
cargo +1.100.0 run --release --manifest-path labs/storage-lab/Cargo.toml -p lab-s3-world --bin lab-bench-s3 -- run --candidate stub --backend s3 --backend-opt "prefix=$RUN" --backend-opt "local=$OUT/log-$RUN" --model ack --scale full --rev "$REV" --workload "$W" --latency-ms "$MS" --tree "$BOOST_TREE" --cache warm --seq 1 --csv "$OUT/stub-s3-$W.csv"
```

- Leave out `--tree` for w5 and d3.
- The backend s3 takes no `--payload-on-disk` and no `--model dirty`. Its
  options are `prefix`, `local`, `endpoint` and `bucket`.
- A store with an old `prefix` or an old `local` is not empty, and the run
  stops.
