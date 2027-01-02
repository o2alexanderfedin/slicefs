This is the result of the S7 stress test (`s7_budget_baseline`, 4 writers) on commit 02543a3bb278da39a2dbb8805be90eaee2e76dba. The commit includes the fixes of Phases 67 to 72. Both runs pass.

Fast run. This run is a regression check. The Phase 67 run also had no EIO before the fixes.

`STRESS_SEED=1795492903707110156 S7_THREADS=4 S7_FILE_MIB=2048 S7_FLUSHER=1 scripts/docker-linux-test/run.sh harness s7_budget_baseline`

- Exit code 0. EIO 0. `flusher_errors` 0. `flusher_busy` 0.
- All busy counters are 0: `busy_slot_wait`, `busy_step_wait`, `busy_step_tries`, `busy_request_deadline`, `busy_gate_deadline`, `busy_parked_queue_space`, `busy_limit`, `write_busy_retries`, `busy_steps_dropped` and `busy_step_fallbacks`.
- Slowest write: 11182 ms. Slowest commit: 18467 ms.
- Peak RSS (peak memory use): 239 MiB. The cap is 320 MiB.

Slow-disk run. This run checks the fixes. The disk write rate is limited to 40 MiB/s. The run uses 4 x 512 MiB.

`HARNESS_WRITE_BPS=40mb HARNESS_THROTTLE_DEV=/dev/vdb HARNESS_TMPDIR_VOL=s7-slow-vol STRESS_SEED=1795492903707110156 S7_THREADS=4 S7_FILE_MIB=512 S7_FLUSHER=1 scripts/docker-linux-test/run.sh harness s7_budget_baseline`

- Exit code 0. EIO 0. `flusher_errors` 0. `flusher_busy` 0. All busy counters are 0.
- Slowest write: 8724 ms. Slowest commit: 13967 ms.
- Peak RSS: 247 MiB. The cap is 320 MiB.
- A `dd` probe checked the limit. The limited rate was 35.5 MB/s. The control rate was 148 MB/s before the limited run and 250 MB/s after it.

Dirty bytes (data in memory that is not yet on disk) peaked at 66 MiB in both runs. The ceiling is 152 MiB. A credit gate is not necessary (COND-01).

S7 has no FUSE mount, no park (a request that waits for store space) and no request deadline. The virtual-time tests and the end-to-end tests of Phases 69 to 72 cover the waits on those paths. S7 does not cover them.

This issue stays open. The owner can close it after the merge.
