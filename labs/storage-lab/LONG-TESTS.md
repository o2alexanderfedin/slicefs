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
| race-versitygw | LAB-06 | `labs/storage-lab/scripts/emulator.sh race versitygw` (it starts and stops the server) | 10 min | PASSED: CI run `47226519602`, 2026-12-03, commit `252b4ade`, CI runner; accepted by the owner 2026-12-08 |
| race-rustfs | LAB-06 | `labs/storage-lab/scripts/emulator.sh race rustfs` (it starts and stops the server) | 10 min | PASSED: CI run `47226519602`, 2026-12-03, commit `252b4ade`, CI runner; accepted by the owner 2026-12-08 |
| smoke-versitygw | LAB-06 | `labs/storage-lab/scripts/emulator.sh smoke versitygw` (it starts and stops the server) | 1 min | NOT RUN |
| smoke-rustfs | LAB-06 | `labs/storage-lab/scripts/emulator.sh smoke rustfs` (it starts and stops the server) | 1 min | NOT RUN |
| world-versitygw | LAB-06 | The three commands of "The S3 world" below, with `SERVER=versitygw` | 1 min | NOT RUN |
| world-rustfs | LAB-06 | The three commands of "The S3 world" below, with `SERVER=rustfs` | 1 min | NOT RUN |
| payload-1gib | LAB-02 | `cargo +1.100.0 test --release --manifest-path labs/storage-lab/Cargo.toml -p lab-world --features extended-tests --test payload_rss -- --exact payload_on_disk_1gib --nocapture` | 1 min; 2 GiB of temporary disk | NOT RUN |
| memory-1gib | LAB-04 | `cargo +1.100.0 test --release --manifest-path labs/storage-lab/Cargo.toml -p lab-conformance --features extended-tests --test bounded_memory -- --exact bounded_memory_1gib` (plan 03 adds this test) | 5 min | NOT RUN |
| bench-mem | LAB-05 | The 32 rows of `labs/storage-lab/crates/bench/LONG-TESTS.md` | see there | NOT RUN |
| bench-s3-20ms | LAB-05, LAB-06 | The command of "The bench on S3" below, with `MS=20`, one time for each workload | 1 day | NOT RUN |
| bench-s3-80ms | LAB-05, LAB-06 | The command of "The bench on S3" below, with `MS=80`, one time for each workload | 2 days | NOT RUN |
| bench-local | LAB-05 | The command of "The bench on a real directory" below, one time for each workload and each cache class | not known | NOT RUN |

LAB-06 and criterion 4 of Phase 38 are closed. CI run `47226519602` of
`storage-lab.yml` (manual start, 2026-12-03, on commit `252b4ade`, the merge of
PR #294) has the jobs `S3 emulator (versitygw)` and `S3 emulator (rustfs)`. Both
jobs passed, and the log shows `test create_race ... ok` on each server: exactly
one winner on each server. The owner accepted this run as the LAB-06 result on
2026-12-08. The host is a GitHub runner, not a host by hand, so the load of the
host is not known. Both servers stay in use (VersityGW is the main server,
RustFS is the second one). The other rows of the table are not run.

The two world rows are NOT RUN as kept runs. A short smoke of the same tests is
in the summary of plan 38-05; it is not a result.

## The S3 world

```sh
eval "$(labs/storage-lab/scripts/emulator.sh start "$SERVER")"
cargo +1.100.0 test --manifest-path labs/storage-lab/Cargo.toml -p lab-s3-world --features live-s3-tests --test emulator --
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

## The bench on a real directory

The backend `local` is `LocalWorld` on a directory. This run also waits for the
freeze of PREREG.md (BASE-03). The rules and the variables `OUT`, `REV` and
`BOOST_TREE` are in the list of the bench. `RUN` is a new name for each run and
`W` is the workload: w1, w2, w3, w4-full, w4-online or w5. PREREG.md scores
only these on the local backend. The workloads n1 and d3 run on the stub with
the backend mem; they are not local rows.

```sh
cargo +1.100.0 run --release --manifest-path labs/storage-lab/Cargo.toml -p lab-local-world --bin lab-bench-local -- run --candidate stub --backend local --backend-opt "dir=$OUT/store-$RUN" --model dirty --scale full --rev "$REV" --workload "$W" --tree "$BOOST_TREE" --cache warm --seq 1 --csv "$OUT/stub-local-w1-w4.csv"
```

- Leave out `--tree` for w5. Give w5 the file `"$OUT/stub-local-w5.csv"`.
- The directory of `dir` must be new for each run, on the disk that the
  measurement is for. A used directory is not empty, and the run stops.
- The backend takes no `--payload-on-disk` and no `--model ack`. The world has
  its own crash model, which is `dirty`. Its only option is `dir`.
- Every sync is real. The backend cannot open the directory without syncs.
- The place of the CSV rows is `local`. The CSV has one more metric than the
  runs on mem: `fs_syncs_info`, the number of the syncs that went to the file
  system. `syncs_count` is the number of sync calls of the spaces, and it is
  as before. `tolerance.py` shows `fs_syncs_info` and does not judge it.
- For the cold runs of w2, give `--after-setup` a command that drops the cache
  of the system, and use `--cache cold`. Run it as a user that may do that.
- The time of a run is not known. The first run gives it.
