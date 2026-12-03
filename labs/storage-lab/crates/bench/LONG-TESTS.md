# Long runs of the bench driver

**Every run here is NOT RUN.** These runs wait for the freeze of PREREG.md and
for the owner. A run before that freeze is not allowed (BASE-03). No run here
counts as passed. A smoke run proves only the code path; its numbers are not
kept.

## Before a run

- `BOOST_TREE` is the directory of the unpacked Boost 1_85_0 tar.
- `OUT` is an empty directory for the CSV files.
- `REV` is the commit of the code.
- `--payload-on-disk` needs the full fault world (plan 02 of Phase 38). The
  first world stops with a panic. With no such option the whole store is in
  RAM, and `maxrss_bytes` then shows the world and not the candidate.
- Each cell needs one warm-up (`--cache warmup --seq 0`), 10 warm runs
  (`--cache warm --seq 1` to `10`) and 5 cold runs (`--cache cold --seq 1` to
  `5`). The table shows the first warm run. W5 is one run.
- A CSV file holds one candidate, one crash model and one set of sizes. W1 to
  W4 share a file. W5, N1 and D3 have more columns and a file of their own.
- For another candidate, change `stub` in `--candidate` and in the file name.
- The driver does not drop a cache. For a cold run on real storage, give
  `--after-setup` a command that drops it. It runs after the set-up. W1 and W3
  have no set-up, so drop the cache before the run.
- A latency holds only in the measured part. The place of the row is then
  `mem-20ms` or `mem-80ms`.
- The time is a guess for the stub and for one run. It includes the set-up.

The S3 backend is in plan 05 of Phase 38. Its commands are the same with
`lab-bench-s3`, `--backend s3` and the `--backend-opt` options of that plan.
They are NOT RUN too.

## The runs

Every command starts with this text:

```sh
cargo +1.100.0 run --release --manifest-path labs/storage-lab/Cargo.toml -p lab-bench -- run --candidate stub --backend mem --scale full --rev "$REV"
```

and goes on with the text of its row. The whole command is on one line.

| Run | Rest of the command | Time guess | Status |
|---|---|---|---|
| w1, ack | `--model ack --workload w1 --tree "$BOOST_TREE" --payload-on-disk --cache warm --seq 1 --csv "$OUT/stub-ack-w1-w4.csv"` | 1 min | NOT RUN |
| w2, ack | `--model ack --workload w2 --tree "$BOOST_TREE" --payload-on-disk --cache warm --seq 1 --csv "$OUT/stub-ack-w1-w4.csv"` | 2 min | NOT RUN |
| w3, ack | `--model ack --workload w3 --tree "$BOOST_TREE" --payload-on-disk --cache warm --seq 1 --csv "$OUT/stub-ack-w1-w4.csv"` | 10 s | NOT RUN |
| w4-full, ack | `--model ack --workload w4-full --tree "$BOOST_TREE" --payload-on-disk --cache warm --seq 1 --csv "$OUT/stub-ack-w1-w4.csv"` | 2 min | NOT RUN |
| w4-online, ack | `--model ack --workload w4-online --tree "$BOOST_TREE" --payload-on-disk --cache warm --seq 1 --csv "$OUT/stub-ack-w1-w4.csv"` | 2 min | NOT RUN |
| w5, ack | `--model ack --workload w5 --cache warm --seq 1 --csv "$OUT/stub-ack-w5.csv"` | 1 min | NOT RUN |
| n1, ack | `--model ack --workload n1 --tree "$BOOST_TREE" --payload-on-disk --cache warm --seq 1 --csv "$OUT/stub-ack-n1.csv"` | 5 min | NOT RUN |
| d3, ack | `--model ack --workload d3 --cache warm --seq 1 --csv "$OUT/stub-ack-d3.csv"` | 5 s | NOT RUN |
| w1, dirty | `--model dirty --workload w1 --tree "$BOOST_TREE" --payload-on-disk --cache warm --seq 1 --csv "$OUT/stub-dirty-w1-w4.csv"` | 1 min | NOT RUN |
| w2, dirty | `--model dirty --workload w2 --tree "$BOOST_TREE" --payload-on-disk --cache warm --seq 1 --csv "$OUT/stub-dirty-w1-w4.csv"` | 2 min | NOT RUN |
| w3, dirty | `--model dirty --workload w3 --tree "$BOOST_TREE" --payload-on-disk --cache warm --seq 1 --csv "$OUT/stub-dirty-w1-w4.csv"` | 10 s | NOT RUN |
| w4-full, dirty | `--model dirty --workload w4-full --tree "$BOOST_TREE" --payload-on-disk --cache warm --seq 1 --csv "$OUT/stub-dirty-w1-w4.csv"` | 2 min | NOT RUN |
| w4-online, dirty | `--model dirty --workload w4-online --tree "$BOOST_TREE" --payload-on-disk --cache warm --seq 1 --csv "$OUT/stub-dirty-w1-w4.csv"` | 2 min | NOT RUN |
| w5, dirty | `--model dirty --workload w5 --cache warm --seq 1 --csv "$OUT/stub-dirty-w5.csv"` | 1 min | NOT RUN |
| n1, dirty | `--model dirty --workload n1 --tree "$BOOST_TREE" --payload-on-disk --cache warm --seq 1 --csv "$OUT/stub-dirty-n1.csv"` | 5 min | NOT RUN |
| d3, dirty | `--model dirty --workload d3 --cache warm --seq 1 --csv "$OUT/stub-dirty-d3.csv"` | 5 s | NOT RUN |
| w1, ack, 20 ms | `--model ack --workload w1 --latency-ms 20 --tree "$BOOST_TREE" --payload-on-disk --cache warm --seq 1 --csv "$OUT/stub-ack-w1-w4.csv"` | 2 h | NOT RUN |
| w2, ack, 20 ms | `--model ack --workload w2 --latency-ms 20 --tree "$BOOST_TREE" --payload-on-disk --cache warm --seq 1 --csv "$OUT/stub-ack-w1-w4.csv"` | 30 min | NOT RUN |
| w3, ack, 20 ms | `--model ack --workload w3 --latency-ms 20 --tree "$BOOST_TREE" --payload-on-disk --cache warm --seq 1 --csv "$OUT/stub-ack-w1-w4.csv"` | 10 min | NOT RUN |
| w4-full, ack, 20 ms | `--model ack --workload w4-full --latency-ms 20 --tree "$BOOST_TREE" --payload-on-disk --cache warm --seq 1 --csv "$OUT/stub-ack-w1-w4.csv"` | 1 h | NOT RUN |
| w4-online, ack, 20 ms | `--model ack --workload w4-online --latency-ms 20 --tree "$BOOST_TREE" --payload-on-disk --cache warm --seq 1 --csv "$OUT/stub-ack-w1-w4.csv"` | 1 h | NOT RUN |
| w5, ack, 20 ms | `--model ack --workload w5 --latency-ms 20 --cache warm --seq 1 --csv "$OUT/stub-ack-w5.csv"` | 1 h | NOT RUN |
| n1, ack, 20 ms | `--model ack --workload n1 --latency-ms 20 --tree "$BOOST_TREE" --payload-on-disk --cache warm --seq 1 --csv "$OUT/stub-ack-n1.csv"` | 1 h | NOT RUN |
| d3, ack, 20 ms | `--model ack --workload d3 --latency-ms 20 --cache warm --seq 1 --csv "$OUT/stub-ack-d3.csv"` | 10 s | NOT RUN |
| w1, ack, 80 ms | `--model ack --workload w1 --latency-ms 80 --tree "$BOOST_TREE" --payload-on-disk --cache warm --seq 1 --csv "$OUT/stub-ack-w1-w4.csv"` | 8 h | NOT RUN |
| w2, ack, 80 ms | `--model ack --workload w2 --latency-ms 80 --tree "$BOOST_TREE" --payload-on-disk --cache warm --seq 1 --csv "$OUT/stub-ack-w1-w4.csv"` | 2 h | NOT RUN |
| w3, ack, 80 ms | `--model ack --workload w3 --latency-ms 80 --tree "$BOOST_TREE" --payload-on-disk --cache warm --seq 1 --csv "$OUT/stub-ack-w1-w4.csv"` | 30 min | NOT RUN |
| w4-full, ack, 80 ms | `--model ack --workload w4-full --latency-ms 80 --tree "$BOOST_TREE" --payload-on-disk --cache warm --seq 1 --csv "$OUT/stub-ack-w1-w4.csv"` | 4 h | NOT RUN |
| w4-online, ack, 80 ms | `--model ack --workload w4-online --latency-ms 80 --tree "$BOOST_TREE" --payload-on-disk --cache warm --seq 1 --csv "$OUT/stub-ack-w1-w4.csv"` | 4 h | NOT RUN |
| w5, ack, 80 ms | `--model ack --workload w5 --latency-ms 80 --cache warm --seq 1 --csv "$OUT/stub-ack-w5.csv"` | 3 h | NOT RUN |
| n1, ack, 80 ms | `--model ack --workload n1 --latency-ms 80 --tree "$BOOST_TREE" --payload-on-disk --cache warm --seq 1 --csv "$OUT/stub-ack-n1.csv"` | 4 h | NOT RUN |
| d3, ack, 80 ms | `--model ack --workload d3 --latency-ms 80 --cache warm --seq 1 --csv "$OUT/stub-ack-d3.csv"` | 30 s | NOT RUN |
